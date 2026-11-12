//! Sessions on another machine, reached by running `peri proxy` there over ssh.
//!
//! The remote is trusted less than this machine: what it sends is size-limited by the
//! frame format, and its text is stripped and capped before anyone shows it.

mod error;
mod heartbeat;
mod link;
mod outbox;
mod process;
mod ssh;
mod ssh_config;

use perilune_proto::{
    HostAlias, PROTOCOL_VERSION, PROXY_VERSION, ProxyHello, ProxyReply, ProxyRequest,
    ProxyVersions, REFRESHABLE_ENV, decode, decode_proxy_reply, read_payload, write_frame,
};

pub use error::RemoteError;
pub use heartbeat::Timings;
pub(crate) use heartbeat::watch;
pub(crate) use link::{SshLink, SshReader};
pub(crate) use outbox::Outbox;
pub use ssh::SshSettings;
pub use ssh_config::ssh_hosts;

use crate::{ClientError, Connection, Link, Result, welcome};

/// Characters of remote text kept for a message.
const MAX_SHOWN: usize = 300;
/// Characters kept of each name in the proxy's greeting.
const MAX_NAME: usize = 64;
const MAX_ENV_VALUE: usize = 4096;

impl Connection {
    /// Runs `peri proxy` on `host` over ssh and connects it to a session there, which
    /// `request` names or starts. ssh is killed if the connection is not attached within
    /// 20 seconds of starting, and once nothing holds the connection or its halves.
    pub fn remote(
        settings: &SshSettings,
        host: &HostAlias,
        request: ProxyRequest,
    ) -> Result<(Connection, ProxyHello)> {
        let mut link = SshLink::start(settings, host)?;
        let hello = greeting(&mut link)?;
        // Only a session asked for by id alone must be the one that answers.
        let wanted = match &request {
            ProxyRequest::Attach { id, or_spawn: None } => Some(*id),
            ProxyRequest::Attach {
                or_spawn: Some(_), ..
            }
            | ProxyRequest::Spawn(_)
            | ProxyRequest::Open { .. } => None,
        };
        let reply = write_frame(&mut link, &request)
            .map_err(ClientError::from)
            .and_then(|()| read_payload(&mut link)?.ok_or(ClientError::Closed))
            .and_then(|payload| Ok(decode_proxy_reply(&payload)?))
            .map_err(|err| link.explain(err))?;
        let ready = match reply {
            ProxyReply::Ready {
                id,
                mark_key,
                local_names,
            } if wanted.is_none_or(|wanted| wanted == id) => {
                link.set_mark_key(mark_key);
                link.set_local_names(crate::local_names::tidy(&local_names));
                id
            }
            ProxyReply::Ready { .. } => return Err(ClientError::UnexpectedReply),
            ProxyReply::NoSession => {
                return Err(match wanted {
                    Some(id) => RemoteError::NoSession {
                        host: host.clone(),
                        id,
                    }
                    .into(),
                    None => ClientError::UnexpectedReply,
                });
            }
            ProxyReply::Error(reason) => {
                return Err(RemoteError::Refused {
                    host: host.clone(),
                    reason,
                }
                .into());
            }
        };
        let mut link = Link::Ssh(Box::new(link));
        let info = welcome(&mut link).map_err(|err| link.explain(err))?;
        // The host behind the proxy must be the session the proxy named.
        if info.id != ready {
            return Err(ClientError::UnexpectedReply);
        }
        Ok((Connection { link, info }, hello))
    }
}

/// Reads the proxy's greeting, refusing a proxy of another version before reading more.
fn greeting(link: &mut SshLink) -> Result<ProxyHello> {
    link.skip_to_greeting()?;
    let payload = read_payload(link)
        .map_err(ClientError::from)
        .and_then(|payload| payload.ok_or(ClientError::Closed))
        .map_err(|err| link.explain(err))?;
    let versions: ProxyVersions = decode(&payload)?;
    if versions.protocol != PROTOCOL_VERSION || versions.proxy_version != PROXY_VERSION {
        return Err(RemoteError::Incompatible {
            host: link.host().clone(),
            remote: versions,
        }
        .into());
    }
    let hello: ProxyHello = decode(&payload)?;
    if !hello.host_found {
        return Err(RemoteError::HostMissing {
            host: link.host().clone(),
        }
        .into());
    }
    Ok(tidy(hello))
}

/// The greeting with its text made fit to show and only refreshable variables kept.
fn tidy(hello: ProxyHello) -> ProxyHello {
    let env = hello
        .env
        .into_iter()
        .filter(|(name, value)| {
            REFRESHABLE_ENV.contains(&name.as_str())
                && value.len() <= MAX_ENV_VALUE
                && !value.contains('\0')
        })
        .collect();
    ProxyHello {
        peri_version: shown(&hello.peri_version, MAX_NAME),
        os: shown(&hello.os, MAX_NAME),
        arch: shown(&hello.arch, MAX_NAME),
        hostname: shown(&hello.hostname, MAX_NAME),
        env,
        ..hello
    }
}

/// Remote text on one line, without escapes or hidden characters.
fn one_line(text: &str) -> String {
    let flat = text.replace(['\r', '\n', '\t'], " ");
    perilune_safety::text::strip(&flat)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The start of remote text, made fit to show, at most `max` characters.
pub(crate) fn shown(text: &str, max: usize) -> String {
    let line = one_line(text);
    match line.char_indices().nth(max) {
        Some((cut, _)) => format!("{}…", &line[..cut]),
        None => line,
    }
}

/// The end of remote text, made fit to show, at most `max` characters.
fn shown_tail(text: &str, max: usize) -> String {
    let line = one_line(text);
    let count = line.chars().count();
    if count <= max {
        return line;
    }
    let cut = line
        .char_indices()
        .nth(count - max)
        .map_or(0, |(index, _)| index);
    format!("…{}", &line[cut..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_text_loses_escapes_and_hidden_characters_and_is_capped() {
        assert_eq!(
            shown("evil\u{1b}]0;title\u{7}\nhost\u{202e}name\t ok", 64),
            "evil hostname ok"
        );
        assert_eq!(shown(&"x".repeat(70), 64), format!("{}…", "x".repeat(64)));
        assert_eq!(
            shown_tail("one\ntwo\nPermission denied", 17),
            "…Permission denied"
        );
        assert_eq!(
            shown_tail("one\ntwo\nPermission denied", 25),
            "one two Permission denied"
        );
        assert_eq!(shown_tail("one two three", 5), "…three");
    }

    #[test]
    fn a_greeting_keeps_only_refreshable_variables() {
        let hello = ProxyHello {
            peri_version: "0.1.1\u{1b}[2J".into(),
            protocol: PROTOCOL_VERSION,
            proxy_version: PROXY_VERSION,
            os: "linux".into(),
            arch: "x86_64".into(),
            hostname: "dev\nbox".into(),
            host_found: true,
            linger_warning: false,
            env: vec![
                ("SSH_AUTH_SOCK".into(), "/tmp/agent".into()),
                ("LD_PRELOAD".into(), "/tmp/evil.so".into()),
                ("DISPLAY".into(), "x".repeat(MAX_ENV_VALUE + 1)),
            ],
        };
        let tidied = tidy(hello);
        assert_eq!(tidied.peri_version, "0.1.1");
        assert_eq!(tidied.hostname, "dev box");
        assert_eq!(
            tidied.env,
            vec![("SSH_AUTH_SOCK".to_owned(), "/tmp/agent".to_owned())]
        );
    }

    #[test]
    fn an_ended_link_says_what_ssh_said_last() {
        let host: HostAlias = "devbox".parse().unwrap();
        let err = RemoteError::Ended {
            host: host.clone(),
            code: Some(255),
            stderr: "banner\nme@devbox: Permission denied (publickey).\n".into(),
        };
        assert_eq!(
            err.to_string(),
            "the connection to devbox ended (exit 255); ssh said \u{201c}banner me@devbox: Permission denied (publickey).\u{201d}"
        );
        let silent = RemoteError::Ended {
            host,
            code: None,
            stderr: String::new(),
        };
        assert_eq!(
            silent.to_string(),
            "the connection to devbox ended before Perilune answered"
        );
    }
}
