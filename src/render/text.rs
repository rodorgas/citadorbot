//! Text drawing that matches Pillow 8.3.2 with its basic layout.
//!
//! The names `getsize` and `getmask` in the comments refer to Pillow's `FreeTypeFont`.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use freetype::face::LoadFlag;
use freetype::{Face, Library, RenderMode};

use super::emoji::{self, EmojiShaper, placeholder_glyph};
use super::wrap::wrap;

const FONT: &[u8] = include_bytes!("../../assets/Roboto-Regular.ttf");

const WRAP_WIDTH: usize = 30;
const LINE_GAP: i32 = 10;
const TEXT_PADDING: i32 = 25;
const MARGIN: i32 = 15;
const PADDING: i32 = 10;

/// Round a 26.6 fixed-point number to whole pixels.
fn to_pixels(value: i32) -> i32 {
    (value + 32) >> 6
}

struct Glyph {
    advance: i32,
    left: i32,
    top: i32,
    width: i32,
    rows: i32,
    pitch: i32,
    bitmap: Vec<u8>,
    bounds: freetype::BBox,
}

/// A font file at one size, with the glyphs drawn so far.
struct SizedFace<Bytes> {
    face: Face<Bytes>,
    flags: LoadFlag,
    glyphs: HashMap<u32, Rc<Glyph>>,
}

impl<Bytes> SizedFace<Bytes> {
    fn new(face: Face<Bytes>, flags: LoadFlag) -> Self {
        SizedFace {
            face,
            flags,
            glyphs: HashMap::new(),
        }
    }

    fn glyph(&mut self, index: u32) -> Result<Rc<Glyph>, freetype::Error> {
        if let Some(glyph) = self.glyphs.get(&index) {
            return Ok(glyph.clone());
        }
        self.face.load_glyph(index, self.flags)?;
        let slot = self.face.glyph();
        let advance = slot.metrics().horiAdvance as i32;
        let bounds = slot
            .get_glyph()?
            .get_cbox(freetype::ffi::FT_GLYPH_BBOX_PIXELS);
        slot.render_glyph(RenderMode::Normal)?;
        let bitmap = slot.bitmap();
        let glyph = Rc::new(Glyph {
            advance,
            left: slot.bitmap_left(),
            top: slot.bitmap_top(),
            width: bitmap.width(),
            rows: bitmap.rows(),
            pitch: bitmap.pitch(),
            bitmap: bitmap.buffer().to_vec(),
            bounds,
        });
        self.glyphs.insert(index, glyph.clone());
        Ok(glyph)
    }
}

/// The fonts of text and emoji at one size.
pub struct Font {
    text: SizedFace<Rc<Vec<u8>>>,
    emoji: EmojiShaper,
    emoji_face: SizedFace<&'static [u8]>,
    ascender: i32,
    line_height: i32,
}

impl Font {
    pub fn new(size: u32) -> Result<Self, freetype::Error> {
        let face = Library::init()?.new_memory_face(FONT.to_vec(), 0)?;
        face.set_pixel_sizes(0, size)?;
        let ascender = face
            .size_metrics()
            .map_or(0, |metrics| to_pixels(metrics.ascender as i32));
        let mut font = Font {
            text: SizedFace::new(face, LoadFlag::DEFAULT),
            emoji: EmojiShaper::new(),
            // The emoji font has no hints, and FreeType would make them up.
            emoji_face: SizedFace::new(emoji::face(size)?, LoadFlag::NO_HINTING),
            ascender,
            line_height: 0,
        };
        // Pillow takes the line height from the letter A, measured from the ascender.
        let reference = font.layout("A")?;
        font.line_height = reference.y + reference.height + LINE_GAP;
        Ok(font)
    }

    fn replace_emoji(&mut self, text: &str) -> String {
        let face = &self.text.face;
        self.emoji
            .replace(text, |c| face.get_char_index(c as usize).is_some())
    }

    /// Place the glyphs of one line, relative to the top left corner of its text.
    fn layout(&mut self, line: &str) -> Result<Line, freetype::Error> {
        if line.is_empty() {
            return Ok(Line::default());
        }

        // The font has no kern table, and its GPOS kerning needs HarfBuzz, so basic layout
        // places every glyph by its advance alone.
        let mut glyphs = Vec::new();
        for c in line.chars() {
            glyphs.push(match placeholder_glyph(c) {
                Some(index) => self.emoji_face.glyph(index)?,
                None => {
                    let index = self.text.face.get_char_index(c as usize).unwrap_or(0);
                    self.text.glyph(index)?
                }
            });
        }

        // The size of the text, as in getsize.
        let (mut left, mut right, mut bottom, mut top) = (0, 0, 0, 0);
        // The origin of the drawing, which getmask derives from the bitmaps instead.
        let (mut bitmap_left, mut bitmap_top) = (0, 0);
        let mut pen = 0;
        let mut pens = Vec::with_capacity(glyphs.len());
        for glyph in &glyphs {
            let x = to_pixels(pen);
            pens.push(pen);
            pen += glyph.advance;
            left = left.min(x + glyph.bounds.xMin as i32);
            right = right.max(to_pixels(pen)).max(x + glyph.bounds.xMax as i32);
            bottom = bottom.min(glyph.bounds.yMin as i32);
            top = top.max(glyph.bounds.yMax as i32);
            bitmap_left = bitmap_left.min(x + glyph.left);
            bitmap_top = bitmap_top.max(glyph.top);
        }

        Ok(Line {
            x: left,
            y: self.ascender - top,
            width: right - left,
            height: top - bottom,
            clip: Rect::default(),
            glyphs: glyphs
                .into_iter()
                .zip(pens)
                .map(|(glyph, pen)| PlacedGlyph {
                    x: to_pixels(pen) - bitmap_left + glyph.left,
                    y: bitmap_top - glyph.top,
                    glyph,
                })
                .collect(),
        })
    }
}

struct PlacedGlyph {
    x: i32,
    y: i32,
    glyph: Rc<Glyph>,
}

#[derive(Default, Clone, Copy)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// One line of text. `x`, `y`, `width` and `height` describe the mask that Pillow draws
/// for it, and `clip` the image it draws the mask on.
#[derive(Default)]
struct Line {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    clip: Rect,
    glyphs: Vec<PlacedGlyph>,
}

impl Line {
    fn mask(&self) -> Vec<u8> {
        let mut mask = vec![0u8; (self.width * self.height) as usize];
        for placed in &self.glyphs {
            let glyph = &placed.glyph;
            let first = (-placed.x).max(0);
            let last = glyph.width.min(self.width - placed.x);
            if first >= last {
                continue;
            }
            for row in 0..glyph.rows {
                let y = placed.y + row;
                if y < 0 || y >= self.height {
                    continue;
                }
                let source = (row * glyph.pitch) as usize;
                let target = (y * self.width + placed.x) as isize;
                let source = &glyph.bitmap[source + first as usize..source + last as usize];
                let target = &mut mask
                    [(target + first as isize) as usize..(target + last as isize) as usize];
                for (target, &value) in target.iter_mut().zip(source) {
                    *target = (*target).max(value);
                }
            }
        }
        mask
    }
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Right,
}

/// Text laid out on a black background. It is drawn a few rows at a time, because a quote
/// of many short lines would be far larger than the image that comes out in the end.
pub struct TextBlock {
    pub width: u32,
    pub height: u32,
    lines: Vec<Line>,
}

impl TextBlock {
    /// Wrap the text and lay it out with padding around it.
    pub fn new(text: &str, font: &mut Font) -> Result<Self, freetype::Error> {
        let wrapped = wrap(&font.replace_emoji(text), WRAP_WIDTH).join("\n");

        let mut lines = Vec::new();
        let mut text_width = 0;
        for (i, text) in wrapped.split('\n').enumerate() {
            let mut line = font.layout(text)?;
            text_width = text_width.max(line.width);
            line.x += TEXT_PADDING;
            line.y += TEXT_PADDING + i as i32 * font.line_height;
            lines.push(line);
        }

        let text_height = lines.len() as i32 * font.line_height - LINE_GAP;
        let width = text_width + 2 * TEXT_PADDING;
        let height = text_height + 2 * TEXT_PADDING;
        for line in &mut lines {
            line.clip = Rect {
                left: 0,
                top: 0,
                right: width,
                bottom: height,
            };
        }
        Ok(TextBlock {
            width: width as u32,
            height: height as u32,
            lines,
        })
    }

    /// Put another block below this one.
    pub fn above(self, below: TextBlock, align: Align) -> TextBlock {
        let border = MARGIN + PADDING;
        let (top_height, below_height) = (self.height as i32, below.height as i32);
        let width = self.width.max(below.width) as i32 + 2 * border;
        let height = top_height + below_height + 2 * PADDING + 4 * MARGIN;

        let x = |block: &TextBlock| match align {
            Align::Left => border,
            Align::Right => width - block.width as i32 - border,
        };
        let (top_x, below_x) = (x(&self), x(&below));
        let mut lines = self.moved(top_x, border);
        lines.extend(below.moved(below_x, top_height + 3 * MARGIN));
        TextBlock {
            width: width as u32,
            height: height as u32,
            lines,
        }
    }

    fn moved(self, x: i32, y: i32) -> Vec<Line> {
        let mut lines = self.lines;
        for line in &mut lines {
            line.x += x;
            line.y += y;
            line.clip.left += x;
            line.clip.right += x;
            line.clip.top += y;
            line.clip.bottom += y;
        }
        lines
    }

    /// Draw some rows of the block. `pixels` must be black and hold exactly those rows.
    pub fn draw(&self, rows: Range<u32>, pixels: &mut [u8]) {
        let (first_row, last_row) = (rows.start as i32, rows.end as i32);
        for line in &self.lines {
            let top = line.y.max(line.clip.top).max(first_row);
            let bottom = (line.y + line.height).min(line.clip.bottom).min(last_row);
            let left = line.x.max(line.clip.left);
            let right = (line.x + line.width).min(line.clip.right);
            if top >= bottom || left >= right {
                continue;
            }
            let mask = line.mask();
            for y in top..bottom {
                let source = ((y - line.y) * line.width - line.x) as isize;
                let target = (y - first_row) as usize * self.width as usize;
                let source =
                    &mask[(source + left as isize) as usize..(source + right as isize) as usize];
                let target = &mut pixels[target + left as usize..target + right as usize];
                for (target, &mask) in target.iter_mut().zip(source) {
                    *target = blend_white(*target, mask);
                }
            }
        }
    }
}

/// Draw white over a pixel, with Pillow's integer approximation of a division by 255.
fn blend_white(pixel: u8, mask: u8) -> u8 {
    let (pixel, mask) = (u32::from(pixel), u32::from(mask));
    let value = pixel * (255 - mask) + 255 * mask + 128;
    (((value >> 8) + value) >> 8) as u8
}
