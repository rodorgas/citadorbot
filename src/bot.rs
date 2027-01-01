//! Decides how to answer a message.

use std::fmt;
use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::{GrayImage, ImageFormat, ImageReader, Limits, RgbImage};
use serde::Deserialize;

use crate::render::{Quote, RenderError, render};
use crate::telegram::{self, Destination, Session};

const USAGE: &str = "Olá! Responda a uma mensagem com /quote para transformá-la em uma imagem. \
    Se quiser, escreva um contexto depois do comando: /quote no churrasco de domingo";
const QUOTE_HINT: &str = "Use /quote em resposta a uma mensagem.";
const NO_TEXT: &str = "Essa mensagem não tem texto para citar.";

/// The longest text of a Telegram message.
const MAX_TEXT_LENGTH: usize = 4096;
const MAX_PHOTO_SIDE: u32 = 2560;
const MAX_PHOTO_MEMORY: u64 = 32 * 1024 * 1024;
const JPEG_QUALITY: u8 = 75;

#[derive(Deserialize)]
pub struct Message {
    message_id: i64,
    chat: Chat,
    from: Option<User>,
    /// The group or channel in whose name the message was sent. `from` is then a
    /// placeholder.
    sender_chat: Option<Chat>,
    text: Option<String>,
    #[serde(default)]
    entities: Vec<Entity>,
    reply_to_message: Option<Box<Message>>,
    forward_origin: Option<ForwardOrigin>,
    /// What older versions of the Bot API send instead of `forward_origin`.
    forward_from: Option<User>,
    forward_sender_name: Option<String>,
    forward_from_chat: Option<Chat>,
    forward_date: Option<i64>,
    /// Set on the message that opens a forum topic.
    forum_topic_created: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
struct Chat {
    id: i64,
    #[serde(rename = "type")]
    kind: String,
    /// Absent in private chats.
    title: Option<String>,
}

#[derive(Deserialize)]
struct User {
    id: i64,
    first_name: String,
    last_name: Option<String>,
}

#[derive(Deserialize)]
struct Entity {
    #[serde(rename = "type")]
    kind: String,
    offset: usize,
    length: usize,
}

#[derive(Deserialize)]
struct ForwardOrigin {
    sender_user: Option<User>,
    /// The full name of an author who hides their account.
    sender_user_name: Option<String>,
    /// The group that an anonymous administrator wrote as.
    sender_chat: Option<Chat>,
    /// The channel where the message was posted.
    chat: Option<Chat>,
}

/// The author of a message, as far as Telegram shows it.
enum Author<'a> {
    User(&'a User),
    HiddenUser(&'a str),
    Chat(&'a str),
}

impl Message {
    fn is_forwarded(&self) -> bool {
        self.forward_origin.is_some() || self.forward_from.is_some() || self.forward_date.is_some()
    }

    /// Who wrote the message. For a forwarded message, this is never who forwarded it.
    fn author(&self) -> Option<Author<'_>> {
        if let Some(origin) = &self.forward_origin {
            let chat = origin.sender_chat.as_ref().or(origin.chat.as_ref());
            Author::new(
                origin.sender_user.as_ref(),
                origin.sender_user_name.as_deref(),
                chat,
            )
        } else if self.is_forwarded() {
            Author::new(
                self.forward_from.as_ref(),
                self.forward_sender_name.as_deref(),
                self.forward_from_chat.as_ref(),
            )
        } else if self.sender_chat.is_some() {
            Author::new(None, None, self.sender_chat.as_ref())
        } else {
            Author::new(self.from.as_ref(), None, None)
        }
    }

    fn text(&self) -> Option<&str> {
        self.text.as_deref().filter(|text| !text.is_empty())
    }

    /// The command at the start of the message, in lowercase, if it is meant for this bot.
    fn command(&self, username: &str) -> Option<String> {
        let entity = self.entities.first()?;
        if entity.kind != "bot_command" || entity.offset != 0 {
            return None;
        }
        // Commands are ASCII, so the length in UTF-16 is also the length in bytes.
        let command = self.text()?.get(1..entity.length)?;
        let name = match command.split_once('@') {
            Some((name, addressee)) if addressee.eq_ignore_ascii_case(username) => name,
            Some(_) => return None,
            None => command,
        };
        Some(name.to_ascii_lowercase())
    }

    /// The message that this one replies to.
    fn replied_message(&self) -> Option<&Message> {
        // In a forum, messages that are not replies point to the start of their topic.
        self.reply_to_message
            .as_deref()
            .filter(|message| message.forum_topic_created.is_none())
    }

    /// Everything after the first space.
    fn context(&self) -> Option<&str> {
        let (_, context) = self.text()?.split_once(' ')?;
        (!context.trim().is_empty()).then_some(context)
    }

    /// In groups the bot answers as a reply, so that people see what it answers.
    fn answer_to(&self) -> Destination {
        Destination {
            chat_id: self.chat.id,
            reply_to: (self.chat.kind != "private").then_some(self.message_id),
        }
    }
}

impl User {
    fn full_name(&self) -> String {
        match self.last_name.as_deref() {
            Some(last_name) if !last_name.is_empty() => format!("{} {last_name}", self.first_name),
            _ => self.first_name.clone(),
        }
    }
}

impl<'a> Author<'a> {
    /// The author from the one of these that Telegram gives.
    fn new(
        user: Option<&'a User>,
        hidden_user: Option<&'a str>,
        chat: Option<&'a Chat>,
    ) -> Option<Self> {
        let title = chat.and_then(|chat| chat.title.as_deref());
        user.map(Author::User)
            .or(hidden_user.map(Author::HiddenUser))
            .or(title.map(Author::Chat))
    }

    /// The author name, as described in GLOSSARY.md.
    fn name(&self) -> String {
        match self {
            Author::User(user) => format_name(&user.full_name()),
            Author::HiddenUser(full_name) => format_name(full_name),
            Author::Chat(title) => (*title).to_owned(),
        }
    }
}

/// Put the surname of a person first, as described in GLOSSARY.md.
fn format_name(full_name: &str) -> String {
    // People decorate their names with emoji and symbols, which are not surnames.
    let words: Vec<&str> = full_name
        .split_whitespace()
        .filter(|word| word.chars().any(char::is_alphabetic))
        .collect();
    let surname_length = match words.as_slice() {
        [] => return full_name.to_owned(),
        [name] => return (*name).to_owned(),
        [_, .., _, last] if is_generational_suffix(last) => 2,
        _ => 1,
    };
    let (given_names, surname) = words.split_at(words.len() - surname_length);
    format!(
        "{}, {}",
        surname.join(" ").to_uppercase(),
        given_names.join(" ")
    )
}

/// Whether a word such as "Júnior" belongs to the surname before it.
fn is_generational_suffix(word: &str) -> bool {
    // Leave out dots, emoji next to the word, and accents that are separate characters.
    let letters: String = word.chars().filter(|c| c.is_alphabetic()).collect();
    matches!(
        letters.to_lowercase().as_str(),
        "júnior" | "junior" | "jr" | "filho" | "neto" | "sobrinho"
    )
}

/// What the bot did with a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ignored,
    UsageSent,
    HintSent,
    NoTextNoticeSent,
    QuoteSent,
}

impl Outcome {
    pub fn name(self) -> &'static str {
        match self {
            Outcome::Ignored => "ignored",
            Outcome::UsageSent => "usage_sent",
            Outcome::HintSent => "hint_sent",
            Outcome::NoTextNoticeSent => "no_text_notice_sent",
            Outcome::QuoteSent => "quote_sent",
        }
    }
}

pub fn answer(message: &Message, username: &str, telegram: &Session) -> Result<Outcome, Error> {
    let to = message.answer_to();

    if message.is_forwarded() {
        // In groups people forward messages to each other, not to the bot.
        if message.chat.kind != "private" {
            return Ok(Outcome::Ignored);
        }
        return match message.text() {
            Some(text) => send_quote(telegram, to, text, message.author(), None),
            None => Ok(Outcome::Ignored),
        };
    }

    match message.command(username).as_deref() {
        Some("start") => {
            telegram.send_message(to, USAGE)?;
            Ok(Outcome::UsageSent)
        }
        Some("quote") => {
            let Some(quoted) = message.replied_message() else {
                telegram.send_message(to, QUOTE_HINT)?;
                return Ok(Outcome::HintSent);
            };
            let Some(text) = quoted.text() else {
                telegram.send_message(to, NO_TEXT)?;
                return Ok(Outcome::NoTextNoticeSent);
            };
            send_quote(telegram, to, text, quoted.author(), message.context())
        }
        _ => Ok(Outcome::Ignored),
    }
}

fn send_quote(
    telegram: &Session,
    to: Destination,
    text: &str,
    author: Option<Author>,
    context: Option<&str>,
) -> Result<Outcome, Error> {
    let author = author.ok_or(Error::NoAuthor)?;
    let author_name = author.name();
    for text in [text, &author_name, context.unwrap_or_default()] {
        if text.chars().count() > MAX_TEXT_LENGTH {
            return Err(Error::TextTooLong);
        }
    }

    let photo = match author {
        Author::User(user) => profile_photo(telegram, user)?,
        Author::HiddenUser(_) | Author::Chat(_) => None,
    };
    let image = render(&Quote {
        text,
        author: &author_name,
        context,
        photo: photo.as_ref(),
    })?;
    drop(photo);
    telegram.send_photo(to, &encode_jpeg(&image)?)?;
    Ok(Outcome::QuoteSent)
}

fn profile_photo(telegram: &Session, user: &User) -> Result<Option<RgbImage>, Error> {
    let sizes = telegram.profile_photo(user.id)?;
    let largest = sizes
        .iter()
        .max_by_key(|size| u64::from(size.width) * u64::from(size.height));
    let Some(largest) = largest else {
        return Ok(None);
    };
    let file = telegram.download(&largest.file_id)?;

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PHOTO_SIDE);
    limits.max_image_height = Some(MAX_PHOTO_SIDE);
    limits.max_alloc = Some(MAX_PHOTO_MEMORY);
    let mut reader = ImageReader::with_format(Cursor::new(file), ImageFormat::Jpeg);
    reader.limits(limits);
    let photo = reader.decode().map_err(|_| Error::InvalidPhoto)?;
    Ok(Some(photo.into_rgb8()))
}

pub fn encode_jpeg(image: &GrayImage) -> Result<Vec<u8>, Error> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode_image(image)
        .map_err(|_| Error::Encoding)?;
    Ok(jpeg)
}

/// Why a message could not be answered. It is safe to log.
#[derive(Debug)]
pub enum Error {
    Telegram(telegram::Error),
    Render(RenderError),
    InvalidPhoto,
    Encoding,
    NoAuthor,
    TextTooLong,
}

impl From<telegram::Error> for Error {
    fn from(error: telegram::Error) -> Self {
        Error::Telegram(error)
    }
}

impl From<RenderError> for Error {
    fn from(error: RenderError) -> Self {
        Error::Render(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Telegram(error) => write!(f, "{error}"),
            Error::Render(error) => write!(f, "{error}"),
            Error::InvalidPhoto => write!(f, "the profile photo is invalid or too large"),
            Error::Encoding => write!(f, "could not encode the image"),
            Error::NoAuthor => write!(f, "the quoted message has no author"),
            Error::TextTooLong => write!(f, "the text is too long"),
        }
    }
}

impl std::error::Error for Error {}
