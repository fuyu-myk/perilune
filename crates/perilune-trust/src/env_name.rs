use crate::{Error, Result};

const NOT_A_NAME: &str =
    "is not a variable name (letters, digits and _, not starting with a digit)";
const RESERVED: &str = "is reserved for Perilune";
const HIJACKS: &str = "would let the project take over programs you run";

/// Variables that choose which program runs, what it loads, or a command it executes.
const HIJACKING_NAMES: &[&str] = &[
    // Shells and their prompts, which run command substitutions at every prompt.
    "PATH",
    "HOME",
    "SHELL",
    "USER",
    "LOGNAME",
    "IFS",
    "ENV",
    "BASH_ENV",
    "SHELLOPTS",
    "BASHOPTS",
    "ZDOTDIR",
    "CDPATH",
    "FPATH",
    "MODULE_PATH",
    "NULLCMD",
    "READNULLCMD",
    "PS0",
    "PS1",
    "PS2",
    "PS3",
    "PS4",
    "RPROMPT",
    "RPS1",
    "RPS2",
    "HISTFILE",
    "INPUTRC",
    "TMPDIR",
    // Programs other tools launch on your behalf.
    "EDITOR",
    "VISUAL",
    "SUDO_EDITOR",
    "FCEDIT",
    "PAGER",
    "MANPAGER",
    "BROWSER",
    "EXINIT",
    "VIMINIT",
    "MYVIMRC",
    "VIMRUNTIME",
    "SSH_AUTH_SOCK",
    "SSH_ASKPASS",
    "SUDO_ASKPASS",
    "GNUPGHOME",
    // Config files that can name commands to run.
    "KUBECONFIG",
    "AWS_CONFIG_FILE",
    "AWS_SHARED_CREDENTIALS_FILE",
    // Compilers and build tools.
    "CC",
    "CXX",
    "CPP",
    "LD",
    "AR",
    "AS",
    "MAKE",
    "MAKEFLAGS",
    "RUSTFLAGS",
    "RUSTDOCFLAGS",
    "GOFLAGS",
    "GOTOOLCHAIN",
    "GOROOT",
    "GOPATH",
    "GOBIN",
    "GOENV",
    "GOPROXY",
    // Runtime options and module search paths.
    "NODE_OPTIONS",
    "NODE_PATH",
    // Certificate checks, which decide whom TLS connections trust.
    "NODE_EXTRA_CA_CERTS",
    "NODE_TLS_REJECT_UNAUTHORIZED",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "REQUESTS_CA_BUNDLE",
];

/// The dynamic loader, config lookup, the shell's own variables, exported bash functions,
/// git, pagers and language runtimes.
const HIJACKING_PREFIXES: &[&str] = &[
    "LD_",
    "DYLD_",
    "XDG_",
    "FISH_",
    "BASH_FUNC_",
    "PROMPT",
    "GIT_",
    "LESS",
    "PYTHON",
    "PERL",
    "RUBY",
    "NPM_CONFIG_",
    "LUA_",
    "CARGO_",
    "RUSTC",
    "RUSTUP_",
    "JAVA",
    "_JAVA",
    "JDK_JAVA",
    "DOCKER_",
];

/// Proxies, which see every request.
const HIJACKING_SUFFIXES: &[&str] = &["_PROXY"];

/// Exceptions to the prefixes above that only label work or tune output.
const HARMLESS_PREFIXES: &[&str] = &[
    "GIT_AUTHOR_",
    "GIT_COMMITTER_",
    "PYTHONUNBUFFERED",
    "PYTHONDONTWRITEBYTECODE",
    "PYTHONIOENCODING",
];

/// Accepts a name a local config may set: a valid variable name that cannot redirect which
/// programs run or what they load. Comparison ignores case, since `path` and `fish_*`
/// matter to fish too, and `http_proxy` as much as `HTTP_PROXY`.
pub fn validate_env_name(name: &str) -> Result<()> {
    let forbidden = |reason| {
        Err(Error::ForbiddenEnvName {
            name: name.to_owned(),
            reason,
        })
    };
    if !is_variable_name(name) {
        return forbidden(NOT_A_NAME);
    }
    let upper = name.to_ascii_uppercase();
    if upper.starts_with("PERILUNE_") {
        return forbidden(RESERVED);
    }
    if is_hijacking(&upper) {
        return forbidden(HIJACKS);
    }
    Ok(())
}

fn is_hijacking(upper: &str) -> bool {
    let starts_with_any = |prefixes: &[&str]| prefixes.iter().any(|p| upper.starts_with(p));
    if starts_with_any(HARMLESS_PREFIXES) {
        return false;
    }
    HIJACKING_NAMES.contains(&upper)
        || starts_with_any(HIJACKING_PREFIXES)
        || HIJACKING_SUFFIXES.iter().any(|s| upper.ends_with(s))
}

fn is_variable_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(name: &str) -> Option<&'static str> {
        match validate_env_name(name) {
            Ok(()) => None,
            Err(Error::ForbiddenEnvName { reason, .. }) => Some(reason),
            Err(other) => panic!("unexpected error {other}"),
        }
    }

    #[test]
    fn ordinary_project_variables_are_allowed() {
        for name in [
            "RUST_LOG",
            "RUST_BACKTRACE",
            "DATABASE_URL",
            "AWS_PROFILE",
            "AWS_REGION",
            "_PRIVATE",
            "node_env",
            "PYTHONUNBUFFERED",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GOOGLE_CLOUD_PROJECT",
        ] {
            assert_eq!(reason(name), None, "{name}");
        }
    }

    #[test]
    fn malformed_names_are_refused() {
        for name in ["", "1ABC", "A-B", "A B", "A=B", "É"] {
            assert_eq!(reason(name), Some(NOT_A_NAME), "{name:?}");
        }
    }

    #[test]
    fn hijacking_names_are_refused_in_any_case() {
        for name in [
            "PATH",
            "path",
            "PS1",
            "PROMPT_COMMAND",
            "LD_PRELOAD",
            "DYLD_INSERT_LIBRARIES",
            "XDG_CONFIG_HOME",
            "GIT_CONFIG_GLOBAL",
            "GIT_SSH_COMMAND",
            "GIT_TEMPLATE_DIR",
            "fish_function_path",
            "BASH_FUNC_ls",
            "LESSOPEN",
            "PYTHONPATH",
            "PERL5LIB",
            "NODE_OPTIONS",
            "npm_config_script_shell",
            "RUSTC_WRAPPER",
            "CARGO_HOME",
            "_JAVA_OPTIONS",
            "KUBECONFIG",
            "https_proxy",
            "CC",
        ] {
            assert_eq!(reason(name), Some(HIJACKS), "{name}");
        }
        assert_eq!(reason("PERILUNE_DATA_DIR"), Some(RESERVED));
    }
}
