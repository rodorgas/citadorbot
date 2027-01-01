//! The few methods of the Telegram Bot API that the bot uses.
//!
//! Errors from this module never contain the request URL, because the URL contains the
//! bot token, nor anything from the response.

use std::fmt;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use ureq::http::Response;
use ureq::unversioned::multipart::{Form, Part};
use ureq::{Agent, Body};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE_BYTES: u64 = 1024 * 1024;
const MAX_PHOTO_BYTES: u64 = 5 * 1024 * 1024;

pub struct Telegram {
    base_url: String,
    token: String,
}

impl Telegram {
    /// `base_url` is the address of the API, without a trailing slash.
    pub fn new(base_url: &str, token: &str) -> Self {
        Telegram {
            base_url: base_url.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
        }
    }

    /// Start a group of requests that must all finish before the deadline.
    ///
    /// Connections are reused only within a session. Between two updates, Lambda may
    /// freeze the process for long enough that the other side closes them.
    pub fn session(&self, deadline: Instant) -> Session<'_> {
        let config = Agent::config_builder()
            .https_only(self.base_url.starts_with("https://"))
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build();
        Session {
            telegram: self,
            agent: config.into(),
            deadline,
        }
    }
}

pub struct Session<'a> {
    telegram: &'a Telegram,
    agent: Agent,
    deadline: Instant,
}

/// Where to send a message, and which message it answers, if any.
#[derive(Clone, Copy)]
pub struct Destination {
    pub chat_id: i64,
    pub reply_to: Option<i64>,
}

impl Destination {
    fn reply_parameters(&self) -> Option<Value> {
        self.reply_to
            .map(|id| json!({"message_id": id, "allow_sending_without_reply": true}))
    }
}

#[derive(Deserialize)]
pub struct PhotoSize {
    pub file_id: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Deserialize)]
struct UserProfilePhotos {
    photos: Vec<Vec<PhotoSize>>,
}

#[derive(Deserialize)]
struct File {
    file_path: Option<String>,
}

#[derive(Deserialize)]
struct ApiResponse<T> {
    result: Option<T>,
}

impl Session<'_> {
    pub fn send_message(&self, to: Destination, text: &str) -> Result<(), Error> {
        let mut parameters = json!({"chat_id": to.chat_id, "text": text});
        if let Some(reply) = to.reply_parameters() {
            parameters["reply_parameters"] = reply;
        }
        self.call::<Value>("sendMessage", &parameters)?;
        Ok(())
    }

    pub fn send_photo(&self, to: Destination, jpeg: &[u8]) -> Result<(), Error> {
        let method = "sendPhoto";
        let chat_id = to.chat_id.to_string();
        let reply = to.reply_parameters().map(|reply| reply.to_string());
        let photo = Part::bytes(jpeg)
            .file_name("quote.jpg")
            .mime_str("image/jpeg")
            .map_err(|error| Error::from_ureq(method, &error))?;
        let mut form = Form::new().text("chat_id", &chat_id).part("photo", photo);
        if let Some(reply) = &reply {
            form = form.text("reply_parameters", reply);
        }
        let response = self
            .agent
            .post(self.method_url(method))
            .config()
            .timeout_global(Some(self.timeout(method)?))
            .build()
            .send(form);
        parse::<Value>(method, response)?;
        Ok(())
    }

    /// The sizes of the user's current profile photo, or nothing if the bot cannot see one.
    pub fn profile_photo(&self, user_id: i64) -> Result<Vec<PhotoSize>, Error> {
        let parameters = json!({"user_id": user_id, "limit": 1});
        let photos: UserProfilePhotos = self.call("getUserProfilePhotos", &parameters)?;
        Ok(photos.photos.into_iter().next().unwrap_or_default())
    }

    pub fn download(&self, file_id: &str) -> Result<Vec<u8>, Error> {
        let file: File = self.call("getFile", &json!({"file_id": file_id}))?;

        let method = "download";
        let path = file
            .file_path
            .ok_or(Error::new(method, ErrorKind::UnexpectedResponse))?;
        let Telegram { base_url, token } = self.telegram;
        let response = self
            .agent
            .get(format!("{base_url}/file/bot{token}/{path}"))
            .config()
            .timeout_global(Some(self.timeout(method)?))
            .build()
            .call();
        read(method, response, MAX_PHOTO_BYTES)
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: &'static str,
        parameters: &Value,
    ) -> Result<T, Error> {
        let response = self
            .agent
            .post(self.method_url(method))
            .config()
            .timeout_global(Some(self.timeout(method)?))
            .build()
            .send_json(parameters);
        parse(method, response)
    }

    fn method_url(&self, method: &str) -> String {
        let Telegram { base_url, token } = self.telegram;
        format!("{base_url}/bot{token}/{method}")
    }

    fn timeout(&self, method: &'static str) -> Result<Duration, Error> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(Error::new(method, ErrorKind::Timeout));
        }
        Ok(remaining.min(REQUEST_TIMEOUT))
    }
}

type UreqResult = Result<Response<Body>, ureq::Error>;

fn parse<T: DeserializeOwned>(method: &'static str, response: UreqResult) -> Result<T, Error> {
    let body = read(method, response, MAX_RESPONSE_BYTES)?;
    serde_json::from_slice::<ApiResponse<T>>(&body)
        .ok()
        .and_then(|response| response.result)
        .ok_or(Error::new(method, ErrorKind::UnexpectedResponse))
}

fn read(method: &'static str, response: UreqResult, limit: u64) -> Result<Vec<u8>, Error> {
    let mut response = response.map_err(|error| Error::from_ureq(method, &error))?;
    let status = response.status();
    if !status.is_success() {
        return Err(Error::new(method, ErrorKind::Status(status.as_u16())));
    }
    response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|error| Error::from_ureq(method, &error))
}

/// A failed request. It is safe to log.
#[derive(Debug)]
pub struct Error {
    method: &'static str,
    kind: ErrorKind,
}

#[derive(Debug)]
enum ErrorKind {
    Connection,
    Status(u16),
    Timeout,
    TooLarge,
    UnexpectedResponse,
}

impl Error {
    fn new(method: &'static str, kind: ErrorKind) -> Self {
        Error { method, kind }
    }

    /// Keep only the category of the error, because its text may contain the URL.
    fn from_ureq(method: &'static str, error: &ureq::Error) -> Self {
        let kind = match error {
            ureq::Error::Timeout(_) => ErrorKind::Timeout,
            ureq::Error::BodyExceedsLimit(_) => ErrorKind::TooLarge,
            _ => ErrorKind::Connection,
        };
        Error::new(method, kind)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: ", self.method)?;
        match self.kind {
            ErrorKind::Connection => write!(f, "connection failed"),
            ErrorKind::Status(status) => write!(f, "status {status}"),
            ErrorKind::Timeout => write!(f, "timeout"),
            ErrorKind::TooLarge => write!(f, "response too large"),
            ErrorKind::UnexpectedResponse => write!(f, "unexpected response"),
        }
    }
}

impl std::error::Error for Error {}
