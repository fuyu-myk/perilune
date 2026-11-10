use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

use perilune_proto::HostAlias;
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Remote tabs: sessions on other machines, reached with the system ssh.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct RemoteConfig {
    /// The ssh program to run, such as Homebrew's.
    pub ssh: PathBuf,
    /// Settings for each host, by the name you connect to.
    pub hosts: BTreeMap<String, RemoteHost>,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            ssh: PathBuf::from("/usr/bin/ssh"),
            hosts: BTreeMap::new(),
        }
    }
}

impl RemoteConfig {
    pub fn check(&self) -> Result<(), String> {
        for name in self.hosts.keys() {
            if let Err(err) = name.parse::<HostAlias>() {
                return Err(format!("remote.hosts.{name:?}: {err}"));
            }
        }
        Ok(())
    }

    /// The settings for `host`, by its full name or else the name after its user.
    pub fn host(&self, host: &HostAlias) -> Option<&RemoteHost> {
        self.hosts
            .get(host.as_str())
            .or_else(|| self.hosts.get(host.host()))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct RemoteHost {
    /// Where peri is on that host, when Perilune does not find it there.
    pub peri: Option<PeriPath>,
}

/// Where peri is on a remote host: a path from `/` or `~/`. It goes on the ssh command
/// line, so it holds only letters, digits and `._/+-`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeriPath(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "{0:?} is not a path to peri; start it with / or ~/ and use only letters, digits and ._/+-"
)]
pub struct InvalidPeriPath(String);

impl PeriPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for PeriPath {
    type Err = InvalidPeriPath;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let rest = text
            .strip_prefix("~/")
            .or_else(|| text.strip_prefix('/'))
            .unwrap_or_default();
        let safe = |byte: u8| byte.is_ascii_alphanumeric() || b"._/+-".contains(&byte);
        if rest.is_empty() || !rest.bytes().all(safe) {
            return Err(InvalidPeriPath(text.to_owned()));
        }
        Ok(Self(text.to_owned()))
    }
}

impl fmt::Display for PeriPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for PeriPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PeriPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for PeriPath {
    fn schema_name() -> Cow<'static, str> {
        "PeriPath".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "string",
            "pattern": "^(~/|/)[A-Za-z0-9._/+-]+$",
            "description": "Where peri is on the host, from / or ~/"
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::Config;

    use super::*;

    fn parse(text: &str) -> Result<Config, crate::ConfigError> {
        Config::parse(text, Path::new("config.toml"))
    }

    #[test]
    fn remote_tabs_use_the_system_ssh_by_default() {
        let remote = RemoteConfig::default();
        assert_eq!(remote.ssh, Path::new("/usr/bin/ssh"));
        assert!(remote.hosts.is_empty());
        assert_eq!(parse("").unwrap().remote, remote);
    }

    #[test]
    fn ssh_and_a_host_s_peri_can_be_set() {
        let config = parse(
            "[remote]\nssh = \"/opt/homebrew/bin/ssh\"\n\
             [remote.hosts.devbox]\nperi = \"~/apps/peri\"\n\
             [remote.hosts.\"me@build\"]\nperi = \"/opt/perilune/bin/peri\"\n",
        )
        .unwrap();
        assert_eq!(config.remote.ssh, Path::new("/opt/homebrew/bin/ssh"));
        let peri = |host: &str| {
            config.remote.hosts[host]
                .peri
                .as_ref()
                .map(PeriPath::as_str)
        };
        assert_eq!(peri("devbox"), Some("~/apps/peri"));
        assert_eq!(peri("me@build"), Some("/opt/perilune/bin/peri"));

        let found = |host: &str| {
            let host = host.parse().unwrap();
            config.remote.host(&host).and_then(|host| host.peri.clone())
        };
        assert_eq!(found("you@devbox").unwrap().as_str(), "~/apps/peri");
        assert_eq!(
            found("me@build").unwrap().as_str(),
            "/opt/perilune/bin/peri"
        );
        assert_eq!(found("build"), None);
    }

    #[test]
    fn a_peri_path_holds_nothing_a_shell_would_act_on() {
        for good in [
            "/usr/local/bin/peri",
            "~/.local/bin/peri",
            "/opt/peri-0.1+x/peri",
        ] {
            assert_eq!(good.parse::<PeriPath>().unwrap().as_str(), good);
        }
        for bad in [
            "",
            "peri",
            "~peri",
            "~",
            "/",
            "/bin/peri; rm -rf ~",
            "/bin/$(id)",
            "/bin/pe ri",
            "/bin/pe'ri",
            "/bin/pe\"ri",
            "/bin/pe\\ri",
            "/bin/peri\n",
            "~/`id`",
        ] {
            assert!(bad.parse::<PeriPath>().is_err(), "{bad:?}");
        }
        let err = parse("[remote.hosts.devbox]\nperi = \"/bin/$(id)\"\n").unwrap_err();
        assert!(err.message.contains("peri"), "{err}");
    }

    #[test]
    fn host_names_are_checked_like_the_ones_you_type() {
        for bad in ["-x", "a;b", "a b"] {
            let text = format!("[remote.hosts.\"{bad}\"]\n");
            let err = parse(&text).unwrap_err();
            assert!(err.message.starts_with("remote.hosts"), "{bad}: {err}");
        }
    }
}
