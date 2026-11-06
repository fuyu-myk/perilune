//! Known credential formats and the ways people pass secrets on a command line.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::SecretKind;
use super::names::{is_secret_name, set_takes_names};

/// The first character of a literal value: not a quote, variable, substitution or redirect.
macro_rules! literal_start {
    () => {
        r#"[^\s"'$`<>|;&()]"#
    };
}

/// Like `literal_start!`, but also not a dash, for values that follow a flag or name.
macro_rules! argument_start {
    () => {
        r#"[^\s"'$`<>|;&()-]"#
    };
}

/// A flag argument that is a literal value rather than another flag.
macro_rules! flag_value {
    () => {
        concat!(r#"\s+["']?(?<value>"#, argument_start!(), r#"[^\s"']*)"#)
    };
}

/// Tools whose short flag takes a password: `mysql -pSECRET` (attached, since a bare `-p`
/// prompts), `sshpass -p`, `redis-cli -a`, `docker login -p` and `ldapsearch -w`.
const SHORT_PASSWORD_FLAGS: &str = concat!(
    r#"\b(?:(?:mysql|mysqldump|mysqladmin|mariadb)\b[^|;&\n]*\s-p"#,
    r#"|sshpass\s+-p\s*"#,
    r#"|redis-cli\b[^|;&\n]*\s-a\s*"#,
    r#"|(?:docker|podman|nerdctl|helm\s+registry)\s+login\b[^|;&\n]*\s-p\s*"#,
    r#"|ldap[a-z]*\b[^|;&\n]*\s-w\s*"#,
    r#")["']?"#,
    argument_start!()
);

type Accept = fn(&Captures<'_>) -> bool;

const SPECS: &[(SecretKind, &str, Accept)] = &[
    (
        SecretKind::AwsAccessKey,
        r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
        always,
    ),
    (
        SecretKind::AwsSecretKey,
        r#"(?i)aws_secret_access_key["']?\s*(?:[=:]\s*|\s+)["']?[A-Za-z0-9/+=]{16,}"#,
        always,
    ),
    (
        SecretKind::GitHubToken,
        r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,})",
        always,
    ),
    (
        SecretKind::GitLabToken,
        r"\bglpat-[A-Za-z0-9_-]{20,}",
        always,
    ),
    (
        SecretKind::SlackToken,
        r"\bxox[abprs]-[A-Za-z0-9-]{10,}",
        always,
    ),
    (
        SecretKind::WebhookUrl,
        r"hooks\.slack\.com/services/T[A-Z0-9]+/B[A-Z0-9]+/[A-Za-z0-9]+|discord(?:app)?\.com/api/webhooks/[0-9]+/[A-Za-z0-9_-]{20,}",
        always,
    ),
    (
        SecretKind::StripeKey,
        r"\b[rs]k_live_[A-Za-z0-9]{16,}",
        always,
    ),
    (
        SecretKind::AnthropicKey,
        r"\bsk-ant-[A-Za-z0-9_-]{20,}",
        always,
    ),
    (
        SecretKind::OpenAiKey,
        r"\bsk-(?:proj-|svcacct-|admin-)?(?<body>[A-Za-z0-9_-]{20,})",
        random_body,
    ),
    (SecretKind::GoogleApiKey, r"\bAIza[0-9A-Za-z_-]{35}", always),
    (
        SecretKind::Jwt,
        r"\beyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*",
        always,
    ),
    (
        SecretKind::PrivateKey,
        r"-----BEGIN[A-Z0-9 ]*PRIVATE KEY",
        always,
    ),
    (
        SecretKind::AuthorizationHeader,
        concat!(
            r#"(?i)authorization\s*:\s*["']?\s*(?:bearer|basic|token)\s+[A-Za-z0-9._~+/-]{8,}"#,
            r#"|\bbearer\s+[A-Za-z0-9._~+/-]{20,}"#,
            r#"|\b(?:x-)?(?:api[-_]?key|auth[-_]?token|access[-_]?token)\s*:\s*["']?[A-Za-z0-9._~+/=-]{8,}"#
        ),
        always,
    ),
    (
        SecretKind::UrlCredentials,
        r#"[A-Za-z][A-Za-z0-9+.-]*://[^\s/?#@:'"]*:[^\s/?#@'"$][^\s/?#@'"]*@"#,
        always,
    ),
    (
        SecretKind::Password,
        concat!(r#"(?i)(?:password|passwd)=["']?"#, literal_start!()),
        always,
    ),
    (
        SecretKind::Password,
        concat!(
            r"(?i)--(?:[a-z0-9]+-)*(?:password|passwd|passphrase|pass)",
            flag_value!()
        ),
        literal_value,
    ),
    (
        SecretKind::Password,
        concat!(
            r#"(?:^|\s)-(?:(?:src|dest)?(?:store|key)pass\s+["']?|pass(?:in|out)?\s+["']?pass:)"#,
            argument_start!()
        ),
        always,
    ),
    (
        SecretKind::Password,
        concat!(
            r#"\bcurl\b[^|;&\n]*\s(?:-u\s*|--user[=\s]\s*)["']?[^\s"'$:]*:"#,
            literal_start!()
        ),
        always,
    ),
    (SecretKind::Password, SHORT_PASSWORD_FLAGS, always),
    (
        SecretKind::SecretAssignment,
        concat!(
            r#"(?:^|[\s;&|("'=])(?<name>[A-Za-z_][A-Za-z0-9_]*)=["']?"#,
            literal_start!()
        ),
        secret_assignment,
    ),
    (
        SecretKind::SecretAssignment,
        concat!(
            r#"\bset(?:env)?(?<flags>(?:\s+-{1,2}[A-Za-z-]*)*)\s+(?<name>[A-Za-z_][A-Za-z0-9_]*)\s+["']?"#,
            argument_start!()
        ),
        fish_secret_set,
    ),
    (
        SecretKind::TokenArgument,
        concat!(
            r#"(?i)(?:token|secret|api[_-]?key)=["']?(?<value>"#,
            literal_start!(),
            r#"[^\s"'&;]*)"#
        ),
        not_a_number,
    ),
    (
        SecretKind::TokenArgument,
        concat!(
            r"(?i)--(?:[a-z0-9]+-)*(?:token|secret|api-?key)",
            flag_value!()
        ),
        literal_value,
    ),
];

struct Rule {
    kind: SecretKind,
    regex: Regex,
    accept: Accept,
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    SPECS
        .iter()
        .map(|&(kind, pattern, accept)| Rule {
            kind,
            regex: Regex::new(pattern).expect("built-in secret patterns are valid"),
            accept,
        })
        .collect()
});

pub(super) fn detect(command: &str) -> Option<SecretKind> {
    RULES
        .iter()
        .find(|rule| {
            rule.regex
                .captures_iter(command)
                .any(|caps| (rule.accept)(&caps))
        })
        .map(|rule| rule.kind)
}

fn always(_: &Captures<'_>) -> bool {
    true
}

fn random_body(caps: &Captures<'_>) -> bool {
    caps.name("body")
        .is_some_and(|body| mixes_cases_and_digits(body.as_str()))
}

pub(super) fn mixes_cases_and_digits(text: &str) -> bool {
    text.bytes().any(|b| b.is_ascii_uppercase())
        && text.bytes().any(|b| b.is_ascii_lowercase())
        && text.bytes().any(|b| b.is_ascii_digit())
}

/// Rejects values that name a file or carry `key=value` options, like `--secret id=x,src=f`.
fn literal_value(caps: &Captures<'_>) -> bool {
    caps.name("value").is_some_and(|value| {
        let value = value.as_str();
        !value.contains('=') && !value.starts_with(['/', '~', '.', '@'])
    })
}

/// Rejects counts like `max_token=512`.
fn not_a_number(caps: &Captures<'_>) -> bool {
    caps.name("value")
        .is_some_and(|value| !value.as_str().bytes().all(|b| b.is_ascii_digit()))
}

fn secret_assignment(caps: &Captures<'_>) -> bool {
    caps.name("name")
        .is_some_and(|name| is_secret_name(name.as_str()))
}

fn fish_secret_set(caps: &Captures<'_>) -> bool {
    let takes_names = caps
        .name("flags")
        .is_some_and(|flags| set_takes_names(flags.as_str()));
    !takes_names && secret_assignment(caps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pattern_compiles() {
        assert_eq!(RULES.len(), SPECS.len());
    }
}
