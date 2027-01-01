//! Finds emoji in a text and the glyphs that draw them.
//!
//! What people see as one emoji may be several characters, such as a flag or a family. They
//! are replaced by a placeholder character for each glyph, which is nearly always a single
//! one, so that an emoji is not split between two lines. People can join any number of emoji
//! in a sequence that has no glyph of its own, and then each part has to count.

use std::collections::HashMap;

use freetype::{Face, Library};
use harfrust::{Buffer, BufferFlags, ShapeOptions, ShaperFont};
use unicode_segmentation::UnicodeSegmentation;

/// Noto Emoji. See CONTRIBUTING.md for how it was made.
const FONT: &[u8] = include_bytes!("../../assets/NotoEmoji-Regular.ttf");

/// The size of emoji relative to the text, so that they fit between the lines.
const SCALE: f64 = 0.85;

/// The placeholder of glyph 0. The others follow it, in the last plane of Unicode, which has
/// only private characters.
const FIRST_PLACEHOLDER: char = '\u{100000}';
/// Another private character, for those that could be mistaken for placeholders.
const OTHER_PRIVATE: char = '\u{e000}';

const TEXT_STYLE: char = '\u{fe0e}';
const EMOJI_STYLE: char = '\u{fe0f}';
const KEYCAP: char = '\u{20e3}';

/// The glyph that a character stands for, if it is a placeholder.
pub fn placeholder_glyph(c: char) -> Option<u32> {
    (c as u32).checked_sub(FIRST_PLACEHOLDER as u32)
}

/// The font to draw the glyphs with. `text_size` is the size of the text around the emoji.
pub fn face(text_size: u32) -> Result<Face<&'static [u8]>, freetype::Error> {
    let face = Library::init()?.new_memory_face2(FONT, 0)?;
    face.set_pixel_sizes(0, (f64::from(text_size) * SCALE).round() as u32)?;
    Ok(face)
}

pub struct EmojiShaper {
    font: harfrust::Font,
    /// The placeholders of each cluster of characters, or nothing if it is not an emoji.
    shaped: HashMap<String, Option<String>>,
}

impl EmojiShaper {
    pub fn new() -> Self {
        EmojiShaper {
            font: harfrust::Font::new(FONT, 0).expect("the emoji font is valid"),
            shaped: HashMap::new(),
        }
    }

    /// Replace every emoji with its placeholders. `in_text_font` tells whether the font of
    /// the text has a character.
    pub fn replace(&mut self, text: &str, in_text_font: impl Fn(char) -> bool) -> String {
        let mut replaced = String::with_capacity(text.len());
        for cluster in text.graphemes(true) {
            let first = cluster.chars().next().unwrap_or_default();
            // Characters such as © and digits are emoji only when the text asks for it.
            let may_be_emoji = !first.is_control()
                && !first.is_whitespace()
                && (!in_text_font(first) || cluster.contains([EMOJI_STYLE, KEYCAP]));
            if may_be_emoji && let Some(placeholders) = self.placeholders(cluster) {
                replaced.push_str(placeholders);
                continue;
            }
            replaced.extend(cluster.chars().map(|c| match placeholder_glyph(c) {
                Some(_) => OTHER_PRIVATE,
                None => c,
            }));
        }
        replaced
    }

    fn placeholders(&mut self, cluster: &str) -> Option<&str> {
        if !self.shaped.contains_key(cluster) {
            let placeholders = self.shape(cluster);
            self.shaped.insert(cluster.to_owned(), placeholders);
        }
        self.shaped[cluster].as_deref()
    }

    /// The placeholders of the glyphs that draw a cluster, if the font has them all.
    fn shape(&self, cluster: &str) -> Option<String> {
        let mut buffer = Buffer::new();
        // The font has a single style, so it does not know the characters that choose one.
        buffer.push_str(&cluster.replace([TEXT_STYLE, EMOJI_STYLE], ""));
        buffer.guess_segment_properties();
        buffer.set_flags(BufferFlags::REMOVE_DEFAULT_IGNORABLES);
        harfrust::shape(
            &ShaperFont::new(&self.font),
            &mut buffer,
            ShapeOptions::new(),
        )
        .ok()?;
        let placeholders: String = buffer
            .glyph_infos()
            .iter()
            .map(|info| match info.glyph_id {
                0 => None,
                glyph => char::from_u32(FIRST_PLACEHOLDER as u32 + glyph),
            })
            .collect::<Option<_>>()?;
        (!placeholders.is_empty()).then_some(placeholders)
    }
}
