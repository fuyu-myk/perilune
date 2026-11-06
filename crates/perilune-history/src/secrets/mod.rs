//! Recognises credentials typed on the command line, so they never reach history.

mod entropy;
mod names;
mod rules;

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretKind {
    AwsAccessKey,
    AwsSecretKey,
    GitHubToken,
    GitLabToken,
    SlackToken,
    WebhookUrl,
    StripeKey,
    OpenAiKey,
    AnthropicKey,
    GoogleApiKey,
    Jwt,
    PrivateKey,
    AuthorizationHeader,
    UrlCredentials,
    Password,
    TokenArgument,
    SecretAssignment,
    HighEntropy,
}

impl SecretKind {
    /// A short name for one-line notices.
    pub fn label(self) -> &'static str {
        match self {
            Self::AwsAccessKey => "AWS access key",
            Self::AwsSecretKey => "AWS secret key",
            Self::GitHubToken => "GitHub token",
            Self::GitLabToken => "GitLab token",
            Self::SlackToken => "Slack token",
            Self::WebhookUrl => "webhook URL",
            Self::StripeKey => "Stripe key",
            Self::OpenAiKey => "OpenAI key",
            Self::AnthropicKey => "Anthropic key",
            Self::GoogleApiKey => "Google API key",
            Self::Jwt => "JSON web token",
            Self::PrivateKey => "private key",
            Self::AuthorizationHeader => "authorization header",
            Self::UrlCredentials => "password in a URL",
            Self::Password => "password",
            Self::TokenArgument => "token or API key",
            Self::SecretAssignment => "secret assignment",
            Self::HighEntropy => "random-looking token",
        }
    }
}

impl fmt::Display for SecretKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// The first kind of secret found in `command`, if any.
pub fn detect(command: &str) -> Option<SecretKind> {
    rules::detect(command)
        .or_else(|| entropy::has_random_token(command).then_some(SecretKind::HighEntropy))
}
