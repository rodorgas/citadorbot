//! The AWS Lambda function: an HTTP endpoint that receives updates from Telegram.

use std::sync::Arc;

use citadorbot::config::Config;
use citadorbot::webhook::Webhook;
use lambda_http::{Error, Request, run, service_fn};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    // The message of a panic may contain the text of a message, so log only the place.
    std::panic::set_hook(Box::new(|panic| {
        if let Some(location) = panic.location() {
            eprintln!("panic at {location}");
        }
    }));

    let config = Config::load().await?;
    let webhook = Arc::new(Webhook::new(
        config.telegram,
        config.username,
        config.webhook_secret,
        Box::new(std::io::stdout()),
    ));
    run(service_fn(move |request: Request| {
        let webhook = webhook.clone();
        async move {
            let status = tokio::task::spawn_blocking(move || webhook.handle(&request)).await?;
            Ok::<_, Error>((status, ""))
        }
    }))
    .await
}
