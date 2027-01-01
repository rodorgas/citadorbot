//! Pillow's bicubic resampling for 8-bit images: a horizontal pass and then a vertical
//! pass, with coefficients rounded to 22 fractional bits.

use image::GrayImage;

use super::text::TextBlock;

const PRECISION_BITS: u32 = 22;
const SUPPORT: f64 = 2.0;

/// How many rows of the block to draw at a time.
const BAND: u32 = 128;

/// Draw the block scaled to the given size.
pub fn draw_scaled(block: &TextBlock, width: u32, height: u32) -> GrayImage {
    // After the horizontal pass, every source row is only as wide as the result, so the
    // whole intermediate image fits in memory even if the block itself would not.
    let columns = windows(block.width, width);
    let mut narrow = GrayImage::new(width, block.height);
    let row_length = block.width as usize;
    let mut band = vec![0u8; row_length * BAND.min(block.height) as usize];
    for start in (0..block.height).step_by(BAND as usize) {
        let end = (start + BAND).min(block.height);
        let band = &mut band[..row_length * (end - start) as usize];
        band.fill(0);
        block.draw(start..end, band);
        for (source, target) in band
            .chunks_exact(row_length)
            .zip(narrow.chunks_exact_mut(width as usize).skip(start as usize))
        {
            resample_row(source, &columns, target);
        }
    }

    let mut result = GrayImage::new(width, height);
    let mut sums = vec![0i32; width as usize];
    for (window, target) in windows(block.height, height)
        .iter()
        .zip(result.chunks_exact_mut(width as usize))
    {
        sums.fill(1 << (PRECISION_BITS - 1));
        let sources = narrow.chunks_exact(width as usize).skip(window.start);
        for (source, &weight) in sources.zip(&window.weights) {
            for (sum, &value) in sums.iter_mut().zip(source) {
                *sum += i32::from(value) * weight;
            }
        }
        for (target, &sum) in target.iter_mut().zip(&sums) {
            *target = to_pixel(sum);
        }
    }
    result
}

fn resample_row(source: &[u8], windows: &[Window], target: &mut [u8]) {
    // Most of a row is often black, and black stays black.
    let Some(first) = source.iter().position(|&value| value != 0) else {
        return;
    };
    let last = source
        .iter()
        .rposition(|&value| value != 0)
        .unwrap_or(first);
    for (window, target) in windows.iter().zip(target) {
        let end = window.start + window.weights.len();
        if end <= first || window.start > last {
            continue;
        }
        let sum: i32 = source[window.start..end]
            .iter()
            .zip(&window.weights)
            .map(|(&value, &weight)| i32::from(value) * weight)
            .sum();
        *target = to_pixel(sum + (1 << (PRECISION_BITS - 1)));
    }
}

fn to_pixel(sum: i32) -> u8 {
    (sum >> PRECISION_BITS).clamp(0, 255) as u8
}

/// The source pixels that make up one pixel of the result, and how much each counts.
struct Window {
    start: usize,
    weights: Vec<i32>,
}

fn windows(source: u32, target: u32) -> Vec<Window> {
    let scale = f64::from(source) / f64::from(target);
    let filter_scale = scale.max(1.0);
    let support = SUPPORT * filter_scale;
    let step = 1.0 / filter_scale;

    (0..target)
        .map(|i| {
            let center = (f64::from(i) + 0.5) * scale;
            // These conversions truncate, as in C.
            let start = ((center - support + 0.5) as i64).max(0);
            let end = ((center + support + 0.5) as i64).min(i64::from(source));
            let weights: Vec<f64> = (start..end)
                .map(|x| bicubic((x as f64 - center + 0.5) * step))
                .collect();
            let total: f64 = weights.iter().sum();
            Window {
                start: start as usize,
                weights: weights
                    .into_iter()
                    .map(|weight| {
                        to_fixed_point(if total == 0.0 { weight } else { weight / total })
                    })
                    .collect(),
            }
        })
        .collect()
}

fn to_fixed_point(weight: f64) -> i32 {
    let scaled = weight * f64::from(1 << PRECISION_BITS);
    (if weight < 0.0 {
        scaled - 0.5
    } else {
        scaled + 0.5
    }) as i32
}

fn bicubic(x: f64) -> f64 {
    const A: f64 = -0.5;
    let x = x.abs();
    if x < 1.0 {
        ((A + 2.0) * x - (A + 3.0)) * x * x + 1.0
    } else if x < 2.0 {
        (((x - 5.0) * x + 8.0) * x - 4.0) * A
    } else {
        0.0
    }
}
