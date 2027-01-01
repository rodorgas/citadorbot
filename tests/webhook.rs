//! Sends HTTP requests to the webhook and checks what a fake Telegram server receives.

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use citadorbot::bot::encode_jpeg;
use citadorbot::render::{Quote, render};
use citadorbot::telegram::{Destination, Telegram};
use citadorbot::webhook::Webhook;
use http::{Request, StatusCode};
use image::{DynamicImage, ImageFormat, RgbImage};
use serde_json::{Value, json};
use tiny_http::{Header, Response, Server};

const TOKEN: &str = "123456:test-token";
const SECRET: &str = "test-webhook-secret";
const QUOTE_HINT: &str = "Use /quote em resposta a uma mensagem.";
const NO_TEXT: &str = "Essa mensagem não tem texto para citar.";

const GROUP: i64 = -1001;
const PRIVATE_CHAT: i64 = 77;

/// Everything personal in the test messages. None of it may appear in the log.
const PERSONAL_DATA: [&str; 9] = [
    "Batatinha",
    "churrasco",
    "Ana",
    "Silva",
    "SILVA",
    "Bruno",
    "fulano",
    "Turma",
    "Canal",
];

// The fake Telegram server.

#[derive(Debug, Clone)]
struct Call {
    method: String,
    parameters: Value,
    /// The uploaded photo, in sendPhoto.
    photo: Option<Vec<u8>>,
}

/// What the server answers to a method, instead of its usual answer.
#[derive(Clone)]
struct Override {
    status: u16,
    body: Vec<u8>,
    location: Option<String>,
}

#[derive(Default)]
struct State {
    calls: Vec<Call>,
    photos: HashMap<i64, Vec<u8>>,
    overrides: HashMap<&'static str, Override>,
}

struct FakeTelegram {
    url: String,
    state: Arc<Mutex<State>>,
}

impl FakeTelegram {
    fn start() -> Self {
        let server = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}", server.server_addr());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut body = Vec::new();
                request.as_reader().read_to_end(&mut body).unwrap();
                let content_type = request
                    .headers()
                    .iter()
                    .find(|header| header.field.equiv("content-type"))
                    .map(|header| header.value.as_str().to_owned())
                    .unwrap_or_default();
                let answer = shared
                    .lock()
                    .unwrap()
                    .receive(request.url(), &content_type, &body);
                let mut response = Response::from_data(answer.body).with_status_code(answer.status);
                if let Some(location) = answer.location {
                    response.add_header(Header::from_bytes("Location", location).unwrap());
                }
                let _ = request.respond(response);
            }
        });
        FakeTelegram { url, state }
    }
}

impl State {
    fn receive(&mut self, url: &str, content_type: &str, body: &[u8]) -> Override {
        let ok = |body: Vec<u8>| Override {
            status: 200,
            body,
            location: None,
        };

        if let Some(file) = url.strip_prefix(&format!("/file/bot{TOKEN}/photos/")) {
            self.calls.push(Call {
                method: "download".to_owned(),
                parameters: json!(file),
                photo: None,
            });
            if let Some(answer) = self.overrides.get("download") {
                return answer.clone();
            }
            return ok(self.photos[&file.parse().unwrap()].clone());
        }

        let method = url
            .strip_prefix(&format!("/bot{TOKEN}/"))
            .unwrap_or_else(|| panic!("unexpected request to {url}"));
        let (parameters, photo) = match content_type.split_once("boundary=") {
            Some((_, boundary)) => parse_form(body, boundary),
            None => (serde_json::from_slice(body).unwrap(), None),
        };
        self.calls.push(Call {
            method: method.to_owned(),
            parameters: parameters.clone(),
            photo,
        });
        if let Some(answer) = self.overrides.get(method) {
            return answer.clone();
        }

        let result = match method {
            "sendMessage" | "sendPhoto" => json!({"message_id": 1}),
            "getUserProfilePhotos" => {
                let user = parameters["user_id"].as_i64().unwrap();
                let size = |kind: &str, side: u32| json!({"file_id": format!("{kind}-{user}"), "width": side, "height": side});
                let photos = match self.photos.get(&user) {
                    Some(_) => vec![vec![
                        size("small", 160),
                        size("large", 640),
                        size("medium", 320),
                    ]],
                    None => vec![],
                };
                json!({"total_count": photos.len(), "photos": photos})
            }
            "getFile" => {
                let file = parameters["file_id"].as_str().unwrap();
                let user = file
                    .strip_prefix("large-")
                    .expect("the bot must use the largest size");
                json!({"file_id": file, "file_path": format!("photos/{user}")})
            }
            _ => panic!("unexpected method {method}"),
        };
        ok(json!({"ok": true, "result": result})
            .to_string()
            .into_bytes())
    }
}

/// Parse a multipart form with text fields and a photo.
fn parse_form(body: &[u8], boundary: &str) -> (Value, Option<Vec<u8>>) {
    let find = |bytes: &[u8], pattern: &[u8]| {
        bytes
            .windows(pattern.len())
            .position(|window| window == pattern)
    };
    let delimiter = format!("\r\n--{}", boundary.trim_matches('"'));
    let mut rest = [b"\r\n", body].concat();
    let mut fields = json!({});
    let mut photo = None;
    while let Some(start) = find(&rest, delimiter.as_bytes()) {
        rest.drain(..start + delimiter.len());
        let Some(end) = find(&rest, delimiter.as_bytes()) else {
            break;
        };
        let part = &rest[..end];
        let headers_end = find(part, b"\r\n\r\n").unwrap();
        let headers = String::from_utf8_lossy(&part[..headers_end]);
        let content = &part[headers_end + 4..];
        let name = headers.split("name=\"").nth(1).unwrap();
        let name = name.split('"').next().unwrap();
        if name == "photo" {
            assert!(headers.contains("filename="), "{headers}");
            photo = Some(content.to_vec());
        } else {
            fields[name] = json!(String::from_utf8(content.to_vec()).unwrap());
        }
    }
    (fields, photo)
}

// The bot under test.

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Bot {
    telegram: FakeTelegram,
    webhook: Webhook,
    log: Log,
}

impl Bot {
    fn start() -> Self {
        let telegram = FakeTelegram::start();
        let log = Log::default();
        let webhook = webhook(&telegram.url, log.clone());
        Bot {
            telegram,
            webhook,
            log,
        }
    }

    fn with_photo_of(self, user: &Value, jpeg: Vec<u8>) -> Self {
        let id = user["id"].as_i64().unwrap();
        self.telegram.state.lock().unwrap().photos.insert(id, jpeg);
        self
    }

    fn answering(self, method: &'static str, status: u16, body: impl Into<Vec<u8>>) -> Self {
        let answer = Override {
            status,
            body: body.into(),
            location: None,
        };
        self.telegram
            .state
            .lock()
            .unwrap()
            .overrides
            .insert(method, answer);
        self
    }

    fn request(&self, secret: Option<&str>, body: impl Into<Vec<u8>>) -> StatusCode {
        let status = self.webhook.handle(&request(secret, body));
        assert_log_is_safe(&self.log);
        status
    }

    /// Send an authentic update and return the calls it causes.
    fn update(&self, update: Value) -> Vec<Call> {
        self.telegram.state.lock().unwrap().calls.clear();
        assert_eq!(
            self.request(Some(SECRET), update.to_string()),
            StatusCode::OK
        );
        self.telegram.state.lock().unwrap().calls.clone()
    }

    fn message(&self, message: Value) -> Vec<Call> {
        self.update(json!({"update_id": 1, "message": message}))
    }

    fn last_log_entry(&self) -> Value {
        let log = self.log.0.lock().unwrap();
        let log = std::str::from_utf8(&log).unwrap();
        serde_json::from_str(log.lines().last().expect("the log is empty")).unwrap()
    }

    fn assert_failed(&self, error: &str) {
        let entry = self.last_log_entry();
        assert_eq!(entry["outcome"], "failed");
        assert_eq!(entry["error"], error);
    }
}

fn webhook(api_url: &str, log: Log) -> Webhook {
    Webhook::new(
        Telegram::new(api_url, TOKEN),
        "citadorbot".to_owned(),
        SECRET.to_owned(),
        Box::new(log),
    )
}

fn request(secret: Option<&str>, body: impl Into<Vec<u8>>) -> Request<Vec<u8>> {
    let mut request = Request::post("/");
    if let Some(secret) = secret {
        request = request.header("X-Telegram-Bot-Api-Secret-Token", secret);
    }
    request.body(body.into()).unwrap()
}

fn assert_log_is_safe(log: &Log) {
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    for private in PERSONAL_DATA.iter().chain(&[TOKEN, "test-token", SECRET]) {
        assert!(
            !log.contains(private),
            "the log contains {private:?}: {log}"
        );
    }
}

// Messages.

fn ana() -> Value {
    json!({"id": 1, "is_bot": false, "first_name": "Ana", "last_name": "Silva", "username": "fulano"})
}

fn bruno() -> Value {
    json!({"id": 2, "is_bot": false, "first_name": "Bruno"})
}

fn chat(id: i64, kind: &str) -> Value {
    json!({"id": id, "type": kind})
}

fn group() -> Value {
    chat(GROUP, "supergroup")
}

fn text_message(chat: Value, from: Value, text: &str) -> Value {
    let mut message =
        json!({"message_id": 10, "date": 1, "chat": chat, "from": from, "text": text});
    if text.starts_with('/') {
        let length = text.split(char::is_whitespace).next().unwrap().len();
        message["entities"] = json!([{"type": "bot_command", "offset": 0, "length": length}]);
    }
    message
}

fn with(mut message: Value, field: &str, value: Value) -> Value {
    message[field] = value;
    message
}

/// Bruno replies to Ana's message in a group.
fn reply(command: &str) -> Value {
    with(
        text_message(group(), bruno(), command),
        "reply_to_message",
        text_message(group(), ana(), "Batatinha quando nasce"),
    )
}

fn visible_origin(user: Value) -> Value {
    json!({"type": "user", "date": 1, "sender_user": user})
}

fn hidden_origin() -> Value {
    json!({"type": "hidden_user", "date": 1, "sender_user_name": "Ana Silva"})
}

fn group_origin() -> Value {
    json!({
        "type": "chat", "date": 1,
        "sender_chat": {"id": -200, "type": "supergroup", "title": "Turma do Bairro"},
    })
}

fn channel_origin() -> Value {
    json!({
        "type": "channel", "date": 1, "message_id": 5,
        "chat": {"id": -100, "type": "channel", "title": "Canal de Receitas"},
    })
}

/// The origins whose author has no visible account, with the author name for each.
fn origins_without_account() -> [(Value, &'static str); 3] {
    [
        (hidden_origin(), "SILVA, Ana"),
        (group_origin(), "Turma do Bairro"),
        (channel_origin(), "Canal de Receitas"),
    ]
}

/// Bruno forwards a message that someone else wrote.
fn forwarded(chat: Value, origin: Value) -> Value {
    with(
        text_message(chat, bruno(), "Batatinha quando nasce"),
        "forward_origin",
        origin,
    )
}

// Expectations.

fn photo_jpeg() -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference/photos/square-160.png");
    to_jpeg(image::open(path).unwrap())
}

fn to_jpeg(image: DynamicImage) -> Vec<u8> {
    let mut jpeg = Cursor::new(Vec::new());
    image.write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
    jpeg.into_inner()
}

/// Check that the last call sent this quote image, and nothing else was sent.
fn assert_quote_sent(
    calls: &[Call],
    chat: i64,
    text: &str,
    author: &str,
    context: Option<&str>,
    photo: Option<&[u8]>,
) {
    let (last, others) = calls.split_last().expect("there were no calls");
    assert_eq!(last.method, "sendPhoto");
    assert!(others.iter().all(|call| !call.method.starts_with("send")));
    assert_eq!(last.parameters["chat_id"], chat.to_string());

    // The pixels are checked in tests/renderer.rs. Here it only matters that it is the
    // image of this quote, and not of another.
    let photo = photo.map(|jpeg| image::load_from_memory(jpeg).unwrap().into_rgb8());
    let expected = render(&Quote {
        text,
        author,
        context,
        photo: photo.as_ref(),
    })
    .unwrap();
    assert!(
        last.photo == Some(encode_jpeg(&expected).unwrap()),
        "the bot sent the image of another quote"
    );
}

fn assert_message_sent(calls: &[Call], chat: i64, text: &str) {
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].method, "sendMessage");
    assert_eq!(calls[0].parameters["chat_id"], chat);
    assert_eq!(calls[0].parameters["text"], text);
}

// Commands.

#[test]
fn replying_with_quote_sends_the_quote_image_to_the_same_chat() {
    let bot = Bot::start().with_photo_of(&ana(), photo_jpeg());
    let calls = bot.message(reply("/quote"));
    assert_quote_sent(
        &calls,
        GROUP,
        "Batatinha quando nasce",
        "SILVA, Ana",
        None,
        Some(&photo_jpeg()),
    );
    assert_eq!(bot.last_log_entry()["outcome"], "quote_sent");
}

#[test]
fn text_after_quote_appears_as_context() {
    let bot = Bot::start().with_photo_of(&ana(), photo_jpeg());
    for (command, context) in [
        ("/quote no churrasco de domingo", "no churrasco de domingo"),
        ("/quote@citadorbot no churrasco", "no churrasco"),
        ("/quote  no\nchurrasco", " no\nchurrasco"),
    ] {
        assert_quote_sent(
            &bot.message(reply(command)),
            GROUP,
            "Batatinha quando nasce",
            "SILVA, Ana",
            Some(context),
            Some(&photo_jpeg()),
        );
    }
}

#[test]
fn commands_may_be_addressed_to_the_bot_by_name() {
    let bot = Bot::start();
    for command in ["/quote@citadorbot", "/quote@CitadorBot", "/QUOTE"] {
        let calls = bot.message(reply(command));
        assert_eq!(calls.last().unwrap().method, "sendPhoto", "{command}");
    }
    for command in [
        "/quote@otherbot",
        "/quote@",
        "/quotes",
        "/fake_quote a b c d",
        "/start@otherbot",
        "quote",
    ] {
        assert!(bot.message(reply(command)).is_empty(), "{command}");
        assert_eq!(bot.last_log_entry()["outcome"], "ignored");
    }
}

#[test]
fn start_explains_how_to_use_the_bot() {
    let bot = Bot::start();
    let calls = bot.message(text_message(
        chat(PRIVATE_CHAT, "private"),
        bruno(),
        "/start",
    ));
    let text = calls[0].parameters["text"].as_str().unwrap();
    assert_message_sent(&calls, PRIVATE_CHAT, text);
    assert!(text.contains("Responda a uma mensagem"));
    let commands = text.split_whitespace().filter(|word| word.starts_with('/'));
    for command in commands {
        assert_eq!(command, "/quote");
    }
}

#[test]
fn quote_without_a_reply_gets_a_hint() {
    let bot = Bot::start();
    for command in ["/quote", "/quote no churrasco"] {
        let calls = bot.message(text_message(group(), bruno(), command));
        assert_message_sent(&calls, GROUP, QUOTE_HINT);
    }
}

#[test]
fn quote_without_a_reply_in_a_forum_topic_gets_a_hint() {
    // Telegram presents such messages as replies to the one that created the topic.
    let topic = json!({
        "message_id": 3, "date": 1, "chat": group(), "from": ana(),
        "forum_topic_created": {"name": "Receitas", "icon_color": 1},
    });
    let message = with(
        text_message(group(), bruno(), "/quote"),
        "reply_to_message",
        topic,
    );
    assert_message_sent(&Bot::start().message(message), GROUP, QUOTE_HINT);
}

#[test]
fn quoting_a_message_without_text_gets_a_notice() {
    let sticker =
        json!({"message_id": 9, "date": 1, "chat": group(), "from": ana(), "sticker": {}});
    let message = with(
        text_message(group(), bruno(), "/quote"),
        "reply_to_message",
        sticker,
    );
    assert_message_sent(&Bot::start().message(message), GROUP, NO_TEXT);
}

#[test]
fn answers_are_replies_in_groups_but_not_in_private_chats() {
    let bot = Bot::start();
    let in_chat = |chat: Value, command: &str| {
        with(
            text_message(chat.clone(), bruno(), command),
            "reply_to_message",
            text_message(chat, ana(), "Batatinha"),
        )
    };

    let calls = bot.message(in_chat(group(), "/quote"));
    let reply = calls.last().unwrap().parameters["reply_parameters"].clone();
    let reply: Value = serde_json::from_str(reply.as_str().unwrap()).unwrap();
    assert_eq!(reply["message_id"], 10);
    let calls = bot.message(text_message(group(), bruno(), "/quote"));
    assert_eq!(calls[0].parameters["reply_parameters"]["message_id"], 10);

    let private = || chat(PRIVATE_CHAT, "private");
    let calls = bot.message(in_chat(private(), "/quote"));
    assert!(calls.last().unwrap().parameters["reply_parameters"].is_null());
    let calls = bot.message(text_message(private(), bruno(), "/quote"));
    assert!(calls[0].parameters["reply_parameters"].is_null());
}

// Authors.

#[test]
fn the_author_name_follows_the_glossary() {
    let bot = Bot::start();
    for (first_name, last_name, expected) in [
        ("Ana", None, "Ana"),
        ("Ana", Some(""), "Ana"),
        ("Ana", Some("Silva"), "SILVA, Ana"),
        ("Ana Maria", Some("Silva"), "SILVA, Ana Maria"),
        ("Ana", Some("Conceição"), "CONCEIÇÃO, Ana"),
        ("João", Some("da Silva"), "SILVA, João da"),
        ("João", Some("Silva Júnior"), "SILVA JÚNIOR, João"),
        ("João Carlos", Some("Silva jr."), "SILVA JR., João Carlos"),
        ("João", Some("Silva Júnior🌻"), "SILVA JÚNIOR🌻, João"),
        (
            "João",
            Some("Silva Ju\u{301}nior"),
            "SILVA JU\u{301}NIOR, João",
        ),
        ("João", Some("Neto"), "NETO, João"),
        ("Ana  Maria ", Some(" Silva"), "SILVA, Ana Maria"),
        ("🌻 Ana", Some("Silva 🌻 (2)"), "SILVA, Ana"),
        ("Ana", Some("🌻"), "Ana"),
        ("🌻", Some("✨"), "🌻 ✨"),
    ] {
        let author = json!({"id": 1, "first_name": first_name, "last_name": last_name});
        let message = with(
            reply("/quote"),
            "reply_to_message",
            text_message(group(), author, "Batatinha"),
        );
        let calls = bot.message(message);
        assert_quote_sent(&calls, GROUP, "Batatinha", expected, None, None);
    }
}

#[test]
fn an_author_without_a_visible_photo_gets_a_text_only_image() {
    let calls = Bot::start().message(reply("/quote no churrasco"));
    assert_quote_sent(
        &calls,
        GROUP,
        "Batatinha quando nasce",
        "SILVA, Ana",
        Some("no churrasco"),
        None,
    );
}

#[test]
fn quoting_a_forwarded_message_credits_its_original_author() {
    let bot = Bot::start().with_photo_of(&ana(), photo_jpeg());
    let message = with(
        text_message(group(), bruno(), "/quote"),
        "reply_to_message",
        forwarded(group(), visible_origin(ana())),
    );
    assert_quote_sent(
        &bot.message(message),
        GROUP,
        "Batatinha quando nasce",
        "SILVA, Ana",
        None,
        Some(&photo_jpeg()),
    );
}

#[test]
fn quoting_a_forwarded_message_never_credits_who_forwarded_it() {
    // The photo of who forwarded it must not appear either.
    let bot = Bot::start().with_photo_of(&bruno(), photo_jpeg());
    for (origin, author) in origins_without_account() {
        let message = with(
            text_message(group(), ana(), "/quote"),
            "reply_to_message",
            forwarded(group(), origin),
        );
        let calls = bot.message(message);
        assert_quote_sent(&calls, GROUP, "Batatinha quando nasce", author, None, None);
    }
}

#[test]
fn a_message_sent_in_the_name_of_a_chat_credits_the_chat() {
    let placeholder = json!({"id": 1087968824, "is_bot": true, "first_name": "Group"});
    let bot = Bot::start().with_photo_of(&placeholder, photo_jpeg());
    let sender = group_origin()["sender_chat"].clone();
    let quoted = text_message(group(), placeholder, "Batatinha");
    let message = with(
        text_message(group(), ana(), "/quote"),
        "reply_to_message",
        with(quoted, "sender_chat", sender),
    );
    let calls = bot.message(message);
    assert_quote_sent(&calls, GROUP, "Batatinha", "Turma do Bairro", None, None);
}

#[test]
fn a_forwarded_message_without_any_author_is_not_quoted() {
    let bot = Bot::start();
    let message = with(
        text_message(group(), ana(), "/quote"),
        "reply_to_message",
        forwarded(group(), json!({"type": "something_new", "date": 1})),
    );
    assert!(bot.message(message).is_empty());
    bot.assert_failed("the quoted message has no author");
}

// Forwarded messages.

#[test]
fn forwarding_a_message_sends_the_quote_image() {
    let bot = Bot::start().with_photo_of(&ana(), photo_jpeg());
    assert_quote_sent(
        &bot.message(forwarded(
            chat(PRIVATE_CHAT, "private"),
            visible_origin(ana()),
        )),
        PRIVATE_CHAT,
        "Batatinha quando nasce",
        "SILVA, Ana",
        None,
        Some(&photo_jpeg()),
    );
}

#[test]
fn forwarding_works_with_the_fields_of_older_api_versions() {
    let message = text_message(chat(PRIVATE_CHAT, "private"), bruno(), "Batatinha");
    let message = with(message, "forward_date", json!(1));
    let bot = Bot::start();
    let calls = bot.message(with(message.clone(), "forward_from", ana()));
    assert_quote_sent(&calls, PRIVATE_CHAT, "Batatinha", "SILVA, Ana", None, None);

    let hidden = with(message.clone(), "forward_sender_name", json!("Ana Silva"));
    let calls = bot.message(hidden);
    assert_quote_sent(&calls, PRIVATE_CHAT, "Batatinha", "SILVA, Ana", None, None);

    let channel = channel_origin()["chat"].clone();
    let calls = bot.message(with(message, "forward_from_chat", channel));
    assert_quote_sent(
        &calls,
        PRIVATE_CHAT,
        "Batatinha",
        "Canal de Receitas",
        None,
        None,
    );
}

#[test]
fn a_forwarded_command_is_quoted_like_any_other_text() {
    let message = text_message(
        chat(PRIVATE_CHAT, "private"),
        bruno(),
        "/quote no churrasco",
    );
    let message = with(message, "forward_origin", visible_origin(ana()));
    let calls = Bot::start().message(message);
    assert_quote_sent(
        &calls,
        PRIVATE_CHAT,
        "/quote no churrasco",
        "SILVA, Ana",
        None,
        None,
    );
}

#[test]
fn forwarding_in_groups_is_ignored() {
    let bot = Bot::start();
    for (id, kind) in [(GROUP, "supergroup"), (-5, "group")] {
        for origin in [visible_origin(ana()), hidden_origin()] {
            let message = forwarded(chat(id, kind), origin.clone());
            assert!(bot.message(message).is_empty());

            let command = text_message(chat(id, kind), bruno(), "/quote");
            let command = with(command, "forward_origin", origin);
            assert!(bot.message(command).is_empty());
        }
    }
}

#[test]
fn forwarding_a_message_without_a_visible_account_sends_the_quote_image() {
    let bot = Bot::start().with_photo_of(&bruno(), photo_jpeg());
    for (origin, author) in origins_without_account() {
        let calls = bot.message(forwarded(chat(PRIVATE_CHAT, "private"), origin));
        assert_quote_sent(
            &calls,
            PRIVATE_CHAT,
            "Batatinha quando nasce",
            author,
            None,
            None,
        );
    }
}

#[test]
fn forwarded_messages_without_text_are_ignored() {
    let bot = Bot::start();
    for origin in [visible_origin(ana()), hidden_origin()] {
        let mut message = forwarded(chat(PRIVATE_CHAT, "private"), origin);
        message.as_object_mut().unwrap().remove("text");
        message["photo"] = json!([]);
        message["caption"] = json!("Batatinha");
        assert!(bot.message(message).is_empty());
        assert_eq!(bot.last_log_entry()["outcome"], "ignored");
    }
}

#[test]
fn other_updates_are_ignored() {
    let bot = Bot::start();
    assert!(
        bot.message(text_message(group(), ana(), "Batatinha"))
            .is_empty()
    );
    for (kind, logged) in [
        ("edited_message", "edited_message"),
        ("channel_post", "channel_post"),
        ("something_new", "unknown"),
    ] {
        let mut update = json!({"update_id": 1});
        update[kind] = reply("/quote");
        assert!(bot.update(update).is_empty(), "{kind}");
        assert_eq!(bot.last_log_entry()["outcome"], "ignored");
        assert_eq!(bot.last_log_entry()["update"], logged);
    }
}

// Security and failures.

#[test]
fn requests_without_the_right_secret_are_rejected_before_parsing() {
    let bot = Bot::start();
    let update = json!({"update_id": 1, "message": reply("/quote")}).to_string();
    let longer = format!("{SECRET}x");
    for secret in [
        None,
        Some(""),
        Some("wrong"),
        Some(&SECRET[1..]),
        Some(&longer),
    ] {
        for body in [update.as_str(), "not json"] {
            assert_eq!(bot.request(secret, body), StatusCode::UNAUTHORIZED);
            bot.assert_failed("wrong or missing secret");
        }
    }
    assert!(bot.telegram.state.lock().unwrap().calls.is_empty());
}

#[test]
fn malformed_requests_succeed_and_are_logged() {
    let bot = Bot::start();
    for body in [
        b"".as_slice(),
        b"Batatinha",
        b"[]",
        b"{\"message\": \"Batatinha\"}",
        b"{\"message\": {\"chat\": {\"id\": \"Ana\"}}}",
        b"\xff\xfe",
        "[".repeat(100_000).as_bytes(),
    ] {
        assert_eq!(bot.request(Some(SECRET), body), StatusCode::OK);
        bot.assert_failed("invalid update");
    }

    // The entity does not end where a character does.
    let mut message = text_message(group(), ana(), "/é");
    message["entities"][0]["length"] = json!(2);
    assert!(bot.message(message.clone()).is_empty());
    message["entities"][0]["length"] = json!(0);
    assert!(bot.message(message).is_empty());
}

#[test]
fn large_requests_are_not_processed() {
    let bot = Bot::start();
    let text = "Batatinha ".repeat(200_000);
    let message = text_message(group(), ana(), &text);
    assert!(bot.message(message).is_empty());
    bot.assert_failed("the request is too large");

    let message = with(
        reply("/quote"),
        "reply_to_message",
        text_message(group(), ana(), &"k".repeat(4097)),
    );
    assert!(bot.message(message).is_empty());
    bot.assert_failed("the text is too long");
}

#[test]
fn the_longest_message_is_quoted() {
    let text = "é".repeat(4096);
    let message = with(
        reply("/quote"),
        "reply_to_message",
        text_message(group(), ana(), &text),
    );
    let calls = Bot::start().message(message);
    assert_quote_sent(&calls, GROUP, &text, "SILVA, Ana", None, None);
}

#[test]
fn invalid_or_large_photos_are_refused() {
    let invalid = "the profile photo is invalid or too large";
    let too_wide = to_jpeg(RgbImage::new(2561, 8).into());
    for (photo, error) in [
        (b"Batatinha".to_vec(), invalid),
        (photo_jpeg()[..50].to_vec(), invalid),
        (too_wide, invalid),
        (vec![0; 5 * 1024 * 1024 + 1], "download: response too large"),
    ] {
        let bot = Bot::start().with_photo_of(&ana(), photo);
        let calls = bot.message(reply("/quote"));
        assert_eq!(calls.last().unwrap().method, "download");
        bot.assert_failed(error);
    }
}

#[test]
fn a_failed_telegram_request_is_logged_without_private_data() {
    // Each failure leaves the bot able to process the next update.
    for (method, body, error) in [
        ("sendPhoto", "Batatinha", "sendPhoto: status 400"),
        (
            "getUserProfilePhotos",
            TOKEN,
            "getUserProfilePhotos: status 400",
        ),
        ("getFile", "Ana", "getFile: status 400"),
        ("download", "Ana", "download: status 400"),
    ] {
        let bot = Bot::start()
            .with_photo_of(&ana(), photo_jpeg())
            .answering(method, 400, body);
        bot.message(reply("/quote no churrasco"));
        bot.assert_failed(error);
        assert_eq!(bot.last_log_entry()["update"], "message");

        bot.telegram.state.lock().unwrap().overrides.clear();
        bot.message(reply("/quote"));
        assert_eq!(bot.last_log_entry()["outcome"], "quote_sent");
    }

    let bot = Bot::start().answering("sendMessage", 200, "Batatinha");
    bot.message(text_message(group(), bruno(), "/quote"));
    bot.assert_failed("sendMessage: unexpected response");
}

#[test]
fn a_failed_connection_is_logged_without_private_data() {
    // Reserve a port and close it, so that nothing answers there.
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let log = Log::default();
    let webhook = webhook(&format!("http://{address}"), log.clone());
    let update = json!({"update_id": 1, "message": reply("/quote no churrasco")});
    let status = webhook.handle(&request(Some(SECRET), update.to_string()));
    assert_eq!(status, StatusCode::OK);
    assert_log_is_safe(&log);
    let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("getUserProfilePhotos: connection failed"),
        "{log}"
    );
}

#[test]
fn redirects_are_not_followed() {
    let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let bot = Bot::start().with_photo_of(&ana(), photo_jpeg());
    bot.telegram.state.lock().unwrap().overrides.insert(
        "download",
        Override {
            status: 302,
            body: vec![],
            location: Some(format!("http://{}/", elsewhere.local_addr().unwrap())),
        },
    );
    bot.message(reply("/quote"));
    bot.assert_failed("download: status 302");
    assert!(elsewhere.accept().is_err(), "the bot followed a redirect");
}

#[test]
fn requests_time_out() {
    // This server accepts connections and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let telegram = Telegram::new(&format!("http://{}", silent.local_addr().unwrap()), TOKEN);
    let to = Destination {
        chat_id: GROUP,
        reply_to: None,
    };
    let start = Instant::now();
    let session = telegram.session(start + Duration::from_millis(200));
    for _ in 0..2 {
        let error = session.send_message(to, "Olá").unwrap_err();
        assert_eq!(error.to_string(), "sendMessage: timeout");
    }
    assert!(start.elapsed() < Duration::from_secs(5));
}
