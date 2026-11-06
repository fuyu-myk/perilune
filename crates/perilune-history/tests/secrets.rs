//! Fake credentials in real formats, and harmless commands that resemble them.
//!
//! Each fake is split with `concat!` so this file never holds a contiguous token that
//! secret scanners would flag.

use perilune_history::SecretKind::{self, *};
use perilune_history::secrets::detect;

const CAUGHT: &[(&str, SecretKind)] = &[
    (
        concat!("export AWS_ACCESS_KEY_ID=AKIA", "IOSFODNN7EXAMPLE"),
        AwsAccessKey,
    ),
    (
        concat!("aws sts get-caller-identity # ASIA", "Y34FZKBOKMUTVV7A"),
        AwsAccessKey,
    ),
    (
        concat!(
            "aws configure set aws_secret_access_key ",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY"
        ),
        AwsSecretKey,
    ),
    (
        concat!(
            "echo 'aws_secret_access_key = ",
            "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY' >> creds"
        ),
        AwsSecretKey,
    ),
    (
        concat!(
            "git clone https://gh",
            "p_a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8@github.com/o/r"
        ),
        GitHubToken,
    ),
    (
        concat!(
            "gh auth login --with-token <<< gh",
            "o_Zz9Yy8Xx7Ww6Vv5Uu4Tt3Ss2Rr1Qq0Pp9Oo8"
        ),
        GitHubToken,
    ),
    (
        concat!(
            "echo gh",
            "s_Ab1Cd2Ef3Gh4Ij5Kl6Mn7Op8Qr9St0Uv1Wx2Yz | pbcopy"
        ),
        GitHubToken,
    ),
    (
        concat!(
            "curl -H 'X-Token: github_",
            "pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOP'"
        ),
        GitHubToken,
    ),
    (
        concat!(
            "git push https://oauth2:glpat",
            "-Xy7Zq2Wv9Rt5Lm3Np8Kd@gitlab.com/o/r"
        ),
        GitLabToken,
    ),
    (
        concat!(
            "slack-cli --auth xoxb",
            "-2048163259-1147882961-AbCdEfGhIjKlMnOpQrStUvWx"
        ),
        SlackToken,
    ),
    (
        concat!(
            "curl -X POST https://hooks.slack.com/services/T0",
            "1ABCDEF/B02GHIJKL/aBcDeFgHiJkLmNoPqRsTuVwX"
        ),
        WebhookUrl,
    ),
    (
        concat!(
            "curl -d '{}' https://discord.com/api/webhooks/1234567890/",
            "aBcDeFgHiJkLmNoPqRsTuVwXyZ_0123456789"
        ),
        WebhookUrl,
    ),
    (
        concat!(
            "stripe listen --api-key sk_",
            "live_51HxYzAbCdEfGhIjKlMnOpQr"
        ),
        StripeKey,
    ),
    (
        concat!("echo rk_", "live_51HxYzAbCdEfGhIjKlMnOpQr"),
        StripeKey,
    ),
    (
        concat!(
            "llm -k sk-",
            "proj-Ab3dEf6hIj9lMn2pQr5tUv8xYz1BcD4fGh7jKl0nOp"
        ),
        OpenAiKey,
    ),
    (
        concat!("echo sk-", "Ab3dEf6hIj9lMn2pQr5tUv8xYz1BcD4fGh7jKl0nOpQr"),
        OpenAiKey,
    ),
    (
        concat!(
            "claude --key sk-ant",
            "-api03-Ab3dEf6hIj9lMn2pQr5tUv8xYz1BcD4fGh7j-AA"
        ),
        AnthropicKey,
    ),
    (
        concat!("gcloud x --key AIza", "SyA1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q"),
        GoogleApiKey,
    ),
    (
        concat!(
            "http :8000/me 'Cookie: session=eyJ",
            "hbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJ",
            "zdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U'"
        ),
        Jwt,
    ),
    (
        concat!("printf '-----BEGIN OPENSSH ", "PRIVATE KEY-----\\n' > key"),
        PrivateKey,
    ),
    (
        concat!("echo '-----BEGIN ", "PRIVATE KEY-----'"),
        PrivateKey,
    ),
    (
        concat!(
            "curl -H 'Authorization: Bearer ",
            "abc123def456ghi789' https://api"
        ),
        AuthorizationHeader,
    ),
    (
        concat!(
            "http GET api.test Authorization:\"Basic ",
            "dXNlcjpodW50ZXIy\""
        ),
        AuthorizationHeader,
    ),
    (
        concat!("psql postgres://admin:", "hunter2@db.internal/app"),
        UrlCredentials,
    ),
    (
        concat!("pip install -i https://me:", "s3cr3t@pypi.corp/simple pkg"),
        UrlCredentials,
    ),
    (
        concat!("curl -d user=me -d password", "=hunter2 https://x"),
        Password,
    ),
    (concat!("login --password ", "hunter2"), Password),
    (concat!("login --db-password=", "hunter2"), Password),
    (concat!("mysql -u root -p", "hunter2 app"), Password),
    (concat!("sshpass -p ", "hunter2 ssh host"), Password),
    (
        concat!("openssl pkcs12 -in a.p12 -passin pass:", "hunter2"),
        Password,
    ),
    (concat!("export GH_TOKEN=", "abc"), SecretAssignment),
    (concat!("DB_PASSWORD=", "hunter2 ./run"), Password),
    (concat!("env API_KEY='", "abc' make"), SecretAssignment),
    (concat!("set -x API_KEY ", "abc"), SecretAssignment),
    (concat!("set -gx OPENAI_API_KEY ", "abc"), SecretAssignment),
    (
        concat!("set --export --global GITHUB_TOKEN ", "abc"),
        SecretAssignment,
    ),
    (
        concat!("curl 'https://api.example.com/v1?api_key=", "abc123'"),
        TokenArgument,
    ),
    (concat!("vault login token=", "s.abcdef"), SecretAssignment),
    (
        concat!("cargo publish --token ", "cio1234abcd"),
        TokenArgument,
    ),
    (concat!("tool --client-secret ", "hunter2"), TokenArgument),
    (
        concat!("deploy --key Zx9Qm2Lp8", "Rt4Vw6Yb1Nc3Kd5"),
        HighEntropy,
    ),
    (
        concat!("echo 'q8Wz3Rk1Lm9Xv4Bn7", "Tc2Hy6Jd5Fg0Ps' | x"),
        HighEntropy,
    ),
    (
        concat!("curl 'https://x.test/a?sig=Zx9Qm2Lp8", "Rt4Vw6Yb1Nc3Kd5'"),
        HighEntropy,
    ),
    (
        concat!("curl -H 'X-Api-Key: ", "0123456789abcdef' https://api"),
        AuthorizationHeader,
    ),
    (
        concat!("redis-cli -h db redis://:", "hunter2@db:6379"),
        UrlCredentials,
    ),
    (concat!("curl -u admin:", "hunter2 https://x"), Password),
    (concat!("curl --user admin:", "hunter2 https://x"), Password),
    (concat!("redis-cli -h db -a ", "hunter2 ping"), Password),
    (
        concat!("docker login -u me -p ", "hunter2 ghcr.io"),
        Password,
    ),
    (
        concat!("ldapsearch -x -D cn=admin -w ", "hunter2"),
        Password,
    ),
    (concat!("keytool -list -storepass ", "hunter2"), Password),
    (
        concat!("gpg --batch --passphrase ", "hunter2 -d x.gpg"),
        Password,
    ),
    (concat!("MYSQL_PWD=", "hunter2 mysql"), SecretAssignment),
    (
        concat!("docker run -e \"SSH_PRIVATE_KEY=", "abc\" image"),
        SecretAssignment,
    ),
    (
        concat!("podman run --env=API_KEY=", "abc image"),
        SecretAssignment,
    ),
];

const KEPT: &[&str] = &[
    "git checkout 3f786850e387550fdab836ed7e6dc881de23001b",
    "echo e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 | shasum -c",
    "docker pull alpine@sha256:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    "kubectl delete pod 550e8400-e29b-41d4-a716-446655440000",
    "echo 550E8400-E29B-41D4-A716-446655440000",
    "cd /home/user1/Projects/MyApp2/src/components/Button2Group",
    "ls ~/Library/Application\\ Support/Perilune/history.sqlite",
    "vim crates/perilune-history/src/secrets/rules.rs",
    "open https://github.com/fuyu-myk/perilune/pull/42?tab=files",
    "open 'https://docs.google.com/document/d/1aBcD3fGhIjKlMnOpQrStUvWxYz0123456789/edit'",
    "curl https://example.com:8443/path",
    "ssh git@github.com",
    "git remote add origin git@github.com:fuyu-myk/perilune.git",
    "echo $GITHUB_TOKEN",
    "curl -H \"Authorization: Bearer $TOKEN\" https://api.example.com",
    "docker login -u me --password-stdin",
    "echo \"$PW\" | docker login --password-stdin ghcr.io",
    "export GH_TOKEN=$(gh auth token)",
    "export API_KEY=\"$OPENAI_API_KEY\"",
    "export GH_TOKEN",
    "set -e GH_TOKEN",
    "set -q GH_TOKEN; and echo set",
    "TOKENIZERS_PARALLELISM=false python train.py",
    "export PASSWORD_FILE=/run/secrets/db",
    "export SSH_PRIVATE_KEY_PATH=~/.ssh/id_ed25519",
    "mysql -u root -p app",
    "mysql --port 3306 -P 3306",
    "echo SGVsbG8gd29ybGQ=",
    "echo aGVsbG8gd29ybGQgdGhp",
    "npm install @typescript-eslint/eslint-plugin",
    "npm i -D @babel/plugin-transform-runtime",
    "pip install scikit-learn",
    "cargo build --release --target aarch64-apple-darwin",
    "cargo test -p perilune-history --all-targets",
    "git log --pretty=format:%H --since=yesterday",
    "git rebase -i HEAD~3",
    "mvn -Dtest=UserServiceIntegrationTest2 test",
    "ThisIsAVeryLongClassName2",
    "docker build --secret id=npmrc,src=.npmrc .",
    "gh secret set DEPLOY_KEY < key.pem",
    "rsync --password-file=/etc/rsync.pass src/ host::dst",
    "kubectl logs deploy/my-service-7d9f8b6c5d-x2v4n",
    "ffmpeg -i input.mp4 -c:v libx264 -preset veryslow out.mp4",
    "git commit -m 'Add history store'",
    "python -m http.server 8000",
    "gh secret set API_KEY --body \"$X\"",
    "llm --max_token=512 prompt",
    "curl -u admin https://x",
    "curl -u \":$TOKEN\" https://x",
    "redis-cli -h db ping",
    "docker login -u me --password-stdin",
    "ldapsearch -x -W -D cn=admin",
    "keytool -list -storepass:env STOREPASS",
    "gpg --passphrase-file pass.txt -d x.gpg",
    "cd $OLDPWD",
    "PWD=/tmp make",
    "docker build --build-arg NPM_TOKEN=$NPM_TOKEN .",
];

#[test]
fn real_looking_secrets_are_caught() {
    let wrong: Vec<String> = CAUGHT
        .iter()
        .filter(|(command, kind)| detect(command) != Some(*kind))
        .map(|(command, kind)| format!("{command:?}: want {kind:?}, got {:?}", detect(command)))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn lookalikes_are_kept() {
    let flagged: Vec<String> = KEPT
        .iter()
        .filter_map(|command| detect(command).map(|kind| format!("{command:?}: {kind:?}")))
        .collect();
    assert!(flagged.is_empty(), "{flagged:#?}");
}

#[test]
fn every_kind_has_a_label() {
    for (_, kind) in CAUGHT {
        assert!(!kind.label().is_empty());
        assert_eq!(kind.to_string(), kind.label());
    }
}
