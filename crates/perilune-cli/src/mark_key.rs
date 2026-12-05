//! The session's mark key, for a shell plugin loaded without it, as one is after
//! `exec fish`, `exec zsh` or `exec bash`. It goes only to a pipe or a file, never to a terminal, where it would show.

use std::io::{IsTerminal, Write};
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use perilune_client::Connection;
use perilune_config::Paths;
use perilune_proto::SessionId;

pub fn run(paths: &Paths) -> Result<ExitCode> {
    let stdout = std::io::stdout();
    refuse_a_terminal(stdout.is_terminal())?;
    let id: SessionId = std::env::var("PERILUNE_SESSION")
        .context("not in a Perilune session")?
        .parse()
        .context("PERILUNE_SESSION is not a session id")?;
    let key = Connection::open(paths, id)
        .and_then(|mut connection| connection.mark_key())
        .with_context(|| format!("asking session {id} for its mark key"))?;
    // A host older than mark keys ends the connection on the question, failing above; a
    // session started without a key has none to give.
    let Some(key) = key else {
        return Ok(ExitCode::FAILURE);
    };
    writeln!(stdout.lock(), "{}", key.as_str()).context("writing the mark key")?;
    Ok(ExitCode::SUCCESS)
}

fn refuse_a_terminal(terminal: bool) -> Result<()> {
    if terminal {
        bail!("mark-key prints only to a pipe or a file, never to a terminal where it would show");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::refuse_a_terminal;

    #[test]
    fn the_key_never_goes_to_a_terminal() {
        assert!(refuse_a_terminal(true).is_err());
        assert!(refuse_a_terminal(false).is_ok());
    }
}
