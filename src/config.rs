//! Reads the configuration from the environment, and the secrets from AWS.

use std::env;
use std::error::Error;
use std::time::Duration;

use aws_config::BehaviorVersion;
use aws_config::timeout::TimeoutConfig;
use aws_sdk_ssm::error::ProvideErrorMetadata;

use crate::telegram::Telegram;

const DEFAULT_API_URL: &str = "https://api.telegram.org";
const DEFAULT_USERNAME: &str = "citadorbot";
const PARAMETERS_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Config {
    pub telegram: Telegram,
    pub username: String,
    pub webhook_secret: String,
}

impl Config {
    /// The secrets come from the SSM parameters named in `CITADOR_TOKEN_PARAMETER` and
    /// `CITADOR_WEBHOOK_SECRET_PARAMETER`. To run the bot without AWS, set `CITADOR_TOKEN`
    /// and `CITADOR_WEBHOOK_SECRET` instead.
    pub async fn load() -> Result<Self, Box<dyn Error + Send + Sync>> {
        let (token, webhook_secret) = match (
            variable("CITADOR_TOKEN"),
            variable("CITADOR_WEBHOOK_SECRET"),
        ) {
            (Some(token), Some(webhook_secret)) => (token, webhook_secret),
            _ => stored_secrets().await?,
        };
        let api_url = variable("CITADOR_API_URL").unwrap_or_else(|| DEFAULT_API_URL.to_owned());
        Ok(Config {
            telegram: Telegram::new(&api_url, &token),
            username: variable("CITADOR_USERNAME").unwrap_or_else(|| DEFAULT_USERNAME.to_owned()),
            webhook_secret,
        })
    }
}

fn variable(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.is_empty())
}

fn required_variable(name: &str) -> Result<String, String> {
    variable(name).ok_or_else(|| format!("{name} is not set"))
}

async fn stored_secrets() -> Result<(String, String), Box<dyn Error + Send + Sync>> {
    let token = required_variable("CITADOR_TOKEN_PARAMETER")?;
    let webhook_secret = required_variable("CITADOR_WEBHOOK_SECRET_PARAMETER")?;

    let aws = aws_config::defaults(BehaviorVersion::latest())
        .timeout_config(
            TimeoutConfig::builder()
                .operation_timeout(PARAMETERS_TIMEOUT)
                .build(),
        )
        .load()
        .await;
    let parameters = aws_sdk_ssm::Client::new(&aws)
        .get_parameters()
        .names(&token)
        .names(&webhook_secret)
        .with_decryption(true)
        .send()
        .await
        // The whole error may contain the response, and with it the secrets.
        .map_err(|error| {
            let code = error.code().unwrap_or("no error code");
            format!("could not read the secrets: {error} ({code})")
        })?
        .parameters
        .unwrap_or_default();
    let value = |name: &str| {
        parameters
            .iter()
            .find(|parameter| parameter.name() == Some(name))
            .and_then(|parameter| parameter.value())
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("the parameter {name} is missing or empty"))
    };
    Ok((value(&token)?, value(&webhook_secret)?))
}
