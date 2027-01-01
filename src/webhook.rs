//! Receives updates from Telegram as HTTP requests.

use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use http::{Request, StatusCode};
use serde_json::{Map, Value, json};
use subtle::ConstantTimeEq;

use crate::bot::{Outcome, answer};
use crate::telegram::Telegram;

const SECRET_HEADER: &str = "x-telegram-bot-api-secret-token";
const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The time to process one update. It must be shorter than the timeout of the Lambda
/// function (see template.yaml), so that a slow update fails here and is logged.
const UPDATE_BUDGET: Duration = Duration::from_secs(25);

/// The kinds of update that may appear in the log. They are field names in the update, so
/// anything unknown is not logged as it is.
const UPDATE_KINDS: [&str; 7] = [
    "message",
    "edited_message",
    "channel_post",
    "edited_channel_post",
    "callback_query",
    "inline_query",
    "my_chat_member",
];

pub struct Webhook {
    telegram: Telegram,
    username: String,
    secret: String,
    log: Mutex<Box<dyn Write + Send>>,
}

impl Webhook {
    /// `username` is the bot's own, and `secret` the one given to Telegram with setWebhook.
    /// One line of JSON is written to `log` for each request.
    pub fn new(
        telegram: Telegram,
        username: String,
        secret: String,
        log: Box<dyn Write + Send>,
    ) -> Self {
        assert!(!secret.is_empty(), "the webhook secret is empty");
        Webhook {
            telegram,
            username,
            secret,
            log: Mutex::new(log),
        }
    }

    /// Process an update. Every authenticated request succeeds, even when the update could
    /// not be processed, because otherwise Telegram would send it again and again.
    pub fn handle<B: AsRef<[u8]>>(&self, request: &Request<B>) -> StatusCode {
        let start = Instant::now();
        if !self.is_authentic(request) {
            self.log(start, None, Err("wrong or missing secret".to_owned()));
            return StatusCode::UNAUTHORIZED;
        }

        let body = request.body().as_ref();
        let mut kind = None;
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.process(body, start + UPDATE_BUDGET, &mut kind)
        }))
        .unwrap_or_else(|_| Err("panic".to_owned()));
        self.log(start, kind, result);
        StatusCode::OK
    }

    fn is_authentic<B>(&self, request: &Request<B>) -> bool {
        request
            .headers()
            .get(SECRET_HEADER)
            .is_some_and(|value| value.as_bytes().ct_eq(self.secret.as_bytes()).into())
    }

    fn process(
        &self,
        body: &[u8],
        deadline: Instant,
        kind: &mut Option<&'static str>,
    ) -> Result<Outcome, String> {
        if body.len() > MAX_BODY_BYTES {
            return Err("the request is too large".to_owned());
        }
        // The text of a parsing error may quote the message, so leave it out.
        let invalid = |_| "invalid update".to_owned();
        let mut update: Map<String, Value> = serde_json::from_slice(body).map_err(invalid)?;
        *kind = UPDATE_KINDS
            .into_iter()
            .find(|&kind| update.contains_key(kind));
        let Some(message) = update.remove("message") else {
            return Ok(Outcome::Ignored);
        };
        let message = serde_json::from_value(message).map_err(invalid)?;
        answer(&message, &self.username, &self.telegram.session(deadline))
            .map_err(|error| error.to_string())
    }

    fn log(&self, start: Instant, kind: Option<&str>, result: Result<Outcome, String>) {
        let entry = json!({
            "update": kind.unwrap_or("unknown"),
            "outcome": result.as_ref().map_or("failed", |outcome| outcome.name()),
            "error": result.as_ref().err(),
            "duration_ms": start.elapsed().as_millis() as u64,
        });
        let mut log = self.log.lock().unwrap_or_else(|error| error.into_inner());
        // There is nowhere to report a failure to write the log.
        let _ = writeln!(log, "{entry}").and_then(|()| log.flush());
    }
}
