//! Draws quote images.
//!
//! The result must be identical to the one of the original Python renderer, so the code
//! here follows Pillow closely, including its rounding. Only emoji are different. See docs/adr/0001.

mod emoji;
mod resample;
mod text;
mod wrap;

use image::{GrayImage, RgbImage};

use text::{Align, Font, TextBlock};

const QUOTE_FONT_SIZE: u32 = 109;
const SMALL_FONT_SIZE: u32 = 54;

const BORDER: u32 = 25;
const PHOTO_GAP: u32 = 45;
const EXTRA_WIDTH: u32 = 80;

/// Telegram rejects photos whose width and height add up to more than this, or whose
/// sides differ by more than this ratio.
const MAX_WIDTH_PLUS_HEIGHT: u32 = 10_000;
const MAX_SIDE_RATIO: u32 = 20;

/// What goes into a quote image.
pub struct Quote<'a> {
    pub text: &'a str,
    /// The author name, already formatted.
    pub author: &'a str,
    pub context: Option<&'a str>,
    pub photo: Option<&'a RgbImage>,
}

#[derive(Debug)]
pub struct RenderError(freetype::Error);

impl From<freetype::Error> for RenderError {
    fn from(error: freetype::Error) -> Self {
        RenderError(error)
    }
}

impl std::fmt::Display for RenderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "could not draw the text: {}", self.0)
    }
}

impl std::error::Error for RenderError {}

/// Draw a quote image. It is always in shades of gray.
pub fn render(quote: &Quote) -> Result<GrayImage, RenderError> {
    let block = text_block(quote)?;
    Ok(match quote.photo {
        Some(photo) => beside_photo(&block, photo),
        None => text_only(&block),
    })
}

fn text_block(quote: &Quote) -> Result<TextBlock, RenderError> {
    let mut small_font = Font::new(SMALL_FONT_SIZE)?;
    let text = TextBlock::new(
        &format!("“{}”", quote.text),
        &mut Font::new(QUOTE_FONT_SIZE)?,
    )?;
    let author = TextBlock::new(quote.author, &mut small_font)?;
    let block = text.above(author, Align::Right);
    Ok(match quote.context {
        Some(context) => block.above(TextBlock::new(context, &mut small_font)?, Align::Left),
        None => block,
    })
}

fn beside_photo(block: &TextBlock, photo: &RgbImage) -> GrayImage {
    let text = if block.height > photo.height() {
        draw_to_height(block, photo.height())
    } else {
        draw(block)
    };

    let content_height = text.height().max(photo.height());
    let mut image = GrayImage::new(
        text.width() + photo.width() + EXTRA_WIDTH,
        content_height + 2 * BORDER,
    );
    let centered = |height: u32| i64::from((content_height - height) / 2 + BORDER);
    image::imageops::replace(
        &mut image,
        &text,
        i64::from(BORDER),
        centered(text.height()),
    );
    image::imageops::replace(
        &mut image,
        &grayscale(photo),
        i64::from(text.width() + PHOTO_GAP),
        centered(photo.height()),
    );
    image
}

/// The text block alone, made to fit in what Telegram accepts.
fn text_only(block: &TextBlock) -> GrayImage {
    // This leaves room for the black sides added below.
    let max_height = MAX_WIDTH_PLUS_HEIGHT * MAX_SIDE_RATIO / (MAX_SIDE_RATIO + 1);
    let max_height = max_height.min(
        (u64::from(MAX_WIDTH_PLUS_HEIGHT) * u64::from(block.height)
            / u64::from(block.width + block.height)) as u32,
    );
    if block.height <= max_height {
        return draw(block);
    }

    let text = draw_to_height(block, max_height);
    let min_width = text.height().div_ceil(MAX_SIDE_RATIO);
    if text.width() >= min_width {
        return text;
    }
    let mut image = GrayImage::new(min_width, text.height());
    let left = (min_width - text.width()) / 2;
    image::imageops::replace(&mut image, &text, i64::from(left), 0);
    image
}

fn draw(block: &TextBlock) -> GrayImage {
    let mut image = GrayImage::new(block.width, block.height);
    block.draw(0..block.height, &mut image);
    image
}

fn draw_to_height(block: &TextBlock, height: u32) -> GrayImage {
    let width = f64::from(block.width) * f64::from(height) / f64::from(block.height);
    resample::draw_scaled(block, (width as u32).max(1), height)
}

/// Pillow's conversion from RGB to grayscale.
fn grayscale(photo: &RgbImage) -> GrayImage {
    GrayImage::from_fn(photo.width(), photo.height(), |x, y| {
        let [r, g, b] = photo.get_pixel(x, y).0.map(u32::from);
        image::Luma([((r * 19595 + g * 38470 + b * 7471 + 0x8000) >> 16) as u8])
    })
}
