//! Finds emoji in a text and the glyphs that draw them.
//!
//! What people see as one emoji may be several characters, such as a flag or a family. Each
//! emoji is replaced by a single placeholder character, so that it is never split between
//! two lines.

use std::collections::HashMap;

use freetype::{Face, Library};
use harfrust::{Buffer, BufferFlags, ShapeOptions, ShaperFont};
use unicode_segmentation::UnicodeSegmentation;

/// Noto Emoji. See CONTRIBUTING.md for how it was made.
const FONT: &[u8] = include_bytes!("../../assets/NotoEmoji-Regular.ttf");

/// The size of emoji relative to the text, so that they fit between the lines.
const SCALE: f64 = 0.85;

/// Placeholders start here, at the last plane of Unicode, which has only private characters.
const FIRST_PLACEHOLDER: char = '\u{100000}';
/// Another private character, for those that could be mistaken for placeholders.
const OTHER_PRIVATE: char = '\u{e000}';

const TEXT_STYLE: char = '\u{fe0e}';
const EMOJI_STYLE: char = '\u{fe0f}';
const KEYCAP: char = '\u{20e3}';

pub fn is_placeholder(c: char) -> bool {
    c >= FIRST_PLACEHOLDER
}

pub struct EmojiFont {
    pub face: Face<&'static [u8]>,
    shaper: harfrust::Font,
    /// The glyphs of each emoji, in the order of their placeholders.
    emoji: Vec<Vec<u32>>,
    /// What is drawn for each cluster of characters, or nothing if it is not an emoji.
    placeholders: HashMap<String, Option<char>>,
}

impl EmojiFont {
    /// `text_size` is the size of the text around the emoji.
    pub fn new(text_size: u32) -> Result<Self, freetype::Error> {
        let face = Library::init()?.new_memory_face2(FONT, 0)?;
        face.set_pixel_sizes(0, (f64::from(text_size) * SCALE).round() as u32)?;
        Ok(EmojiFont {
            face,
            shaper: harfrust::Font::new(FONT, 0).expect("the emoji font is valid"),
            emoji: Vec::new(),
            placeholders: HashMap::new(),
        })
    }

    /// Replace every emoji with a placeholder. `in_text_font` tells whether the font of the
    /// text has a character.
    pub fn replace(&mut self, text: &str, in_text_font: impl Fn(char) -> bool) -> String {
        let mut replaced = String::with_capacity(text.len());
        for cluster in text.graphemes(true) {
            let first = cluster.chars().next().unwrap_or_default();
            // Characters such as © and digits are emoji only when the text asks for it.
            let may_be_emoji = !first.is_control()
                && (!in_text_font(first) || cluster.contains([EMOJI_STYLE, KEYCAP]));
            match may_be_emoji.then(|| self.placeholder(cluster)).flatten() {
                Some(placeholder) => replaced.push(placeholder),
                None => replaced.extend(
                    cluster
                        .chars()
                        .map(|c| if is_placeholder(c) { OTHER_PRIVATE } else { c }),
                ),
            }
        }
        replaced
    }

    /// The glyphs of the emoji that a placeholder stands for.
    pub fn glyphs(&self, placeholder: char) -> &[u32] {
        &self.emoji[(placeholder as u32 - FIRST_PLACEHOLDER as u32) as usize]
    }

    fn placeholder(&mut self, cluster: &str) -> Option<char> {
        if let Some(&placeholder) = self.placeholders.get(cluster) {
            return placeholder;
        }
        let placeholder = self.shape(cluster).and_then(|glyphs| {
            let placeholder = char::from_u32(FIRST_PLACEHOLDER as u32 + self.emoji.len() as u32)?;
            self.emoji.push(glyphs);
            Some(placeholder)
        });
        self.placeholders.insert(cluster.to_owned(), placeholder);
        placeholder
    }

    /// The glyphs that draw a cluster, if the font has them all.
    fn shape(&self, cluster: &str) -> Option<Vec<u32>> {
        let mut buffer = Buffer::new();
        // The font has a single style, so it does not know the characters that choose one.
        buffer.push_str(&cluster.replace([TEXT_STYLE, EMOJI_STYLE], ""));
        buffer.guess_segment_properties();
        buffer.set_flags(BufferFlags::REMOVE_DEFAULT_IGNORABLES);
        harfrust::shape(
            &ShaperFont::new(&self.shaper),
            &mut buffer,
            ShapeOptions::new(),
        )
        .ok()?;
        let glyphs: Vec<u32> = buffer
            .glyph_infos()
            .iter()
            .map(|info| info.glyph_id)
            .collect();
        (!glyphs.is_empty() && !glyphs.contains(&0)).then_some(glyphs)
    }
}
