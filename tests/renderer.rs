//! Compares the renderer with reference images made by the original Python renderer.
//! See tests/reference/generate.py.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use citadorbot::render::{Quote, render};
use image::{DynamicImage, GrayImage, RgbImage};
use serde_json::Value;

fn reference_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/reference")
}

fn open_rgb(path: &Path) -> RgbImage {
    image::open(path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .into_rgb8()
}

fn photo(name: &str) -> RgbImage {
    open_rgb(&reference_dir().join(format!("photos/{name}.png")))
}

/// The number of differing pixels and an image that shows them, in white on black.
/// A pixel that exists in only one of the images counts as different.
fn compare(actual: &RgbImage, expected: &RgbImage) -> (usize, GrayImage) {
    let width = actual.width().max(expected.width());
    let height = actual.height().max(expected.height());
    let mut differing = 0;
    let diff = GrayImage::from_fn(width, height, |x, y| {
        if actual.get_pixel_checked(x, y) == expected.get_pixel_checked(x, y) {
            image::Luma([0])
        } else {
            differing += 1;
            image::Luma([255])
        }
    });
    (differing, diff)
}

/// Render one reference case. If it differs, save the actual image and a diff, and say so.
fn check(case: &Value, output: &Path) -> Option<String> {
    let name = case["name"].as_str().unwrap();
    let photo = photo(case["photo"].as_str().unwrap());
    let actual = render(&Quote {
        text: case["quote"].as_str().unwrap(),
        author: case["author"].as_str().unwrap(),
        context: case["context"].as_str(),
        photo: Some(&photo),
    })
    .unwrap();
    let actual = DynamicImage::from(actual).into_rgb8();
    let expected = open_rgb(&reference_dir().join(format!("images/{name}.png")));

    let (differing, diff) = compare(&actual, &expected);
    if differing == 0 {
        return None;
    }
    fs::create_dir_all(output).unwrap();
    let save = |image: DynamicImage, kind: &str| {
        image
            .save(output.join(format!("{name}-{kind}.png")))
            .unwrap();
    };
    save(actual.clone().into(), "actual");
    save(diff.into(), "diff");
    Some(format!(
        "{name}: {differing} differing pixels (actual {:?}, expected {:?})",
        actual.dimensions(),
        expected.dimensions(),
    ))
}

#[test]
fn quote_images_are_identical_to_the_references() {
    let manifest = fs::read_to_string(reference_dir().join("cases.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest).unwrap();
    let output = Path::new(env!("CARGO_TARGET_TMPDIR")).join("reference-failures");
    let _ = fs::remove_dir_all(&output);

    let cases = manifest["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let failures: Vec<String> = thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|worker| {
                let cases = cases.iter().skip(worker).step_by(threads);
                let output = &output;
                scope.spawn(move || cases.filter_map(|case| check(case, output)).collect())
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|worker| -> Vec<String> { worker.join().unwrap() })
            .collect()
    });

    assert!(
        failures.is_empty(),
        "{} of {} quote images differ from their references:\n{}\nimages saved in {}",
        failures.len(),
        cases.len(),
        failures.join("\n"),
        output.display(),
    );
}

#[test]
fn a_difference_of_one_pixel_is_found() {
    let image = RgbImage::from_pixel(4, 3, image::Rgb([7, 7, 7]));
    assert_eq!(compare(&image, &image).0, 0);

    let mut changed = image.clone();
    changed.put_pixel(2, 1, image::Rgb([7, 7, 8]));
    let (differing, diff) = compare(&changed, &image);
    assert_eq!(differing, 1);
    assert_eq!(diff.get_pixel(2, 1).0, [255]);

    let wider = RgbImage::from_pixel(5, 3, image::Rgb([7, 7, 7]));
    assert_eq!(compare(&wider, &image).0, 3);
}

const LONGEST_MESSAGE: usize = 4096;

/// What Telegram accepts from sendPhoto.
fn assert_telegram_accepts(image: &GrayImage) {
    let (width, height) = image.dimensions();
    assert!(width + height <= 10_000, "{width}x{height}");
    assert!(
        width.max(height) <= 20 * width.min(height),
        "{width}x{height}"
    );
}

#[test]
fn without_a_photo_the_image_has_only_text() {
    let photo = photo("square-640");
    let quote = |photo| Quote {
        text: "Bom dia, grupo!",
        author: "SILVA, Ana",
        context: Some("depois do café"),
        photo,
    };
    let with_photo = render(&quote(Some(&photo))).unwrap();
    let text_only = render(&quote(None)).unwrap();

    // It is the text that would be beside the photo, without the space around it.
    let (width, height) = text_only.dimensions();
    assert_eq!(width, with_photo.width() - photo.width() - 80);
    let top = (with_photo.height() - height) / 2;
    let beside_photo = image::imageops::crop_imm(&with_photo, 25, top, width, height).to_image();
    assert!(text_only == beside_photo);
    assert_telegram_accepts(&text_only);
}

#[test]
fn the_longest_quotes_are_drawn_even_without_a_photo() {
    let long = "palavra ".repeat(LONGEST_MESSAGE / 8);
    let one_letter_per_line = "a\n".repeat(LONGEST_MESSAGE / 2);
    let wide_and_tall = format!("{}{}", "W".repeat(30), "\nW".repeat(2033));
    let emoji = "\u{1f600}".repeat(LONGEST_MESSAGE / 4);
    for text in [&long, &one_letter_per_line, &wide_and_tall, &emoji] {
        assert_eq!(text.len(), LONGEST_MESSAGE);
        for context in [None, Some(text.as_str())] {
            let image = render(&Quote {
                text,
                author: "SILVA, Ana",
                context,
                photo: None,
            })
            .unwrap();
            assert_telegram_accepts(&image);
            assert!(image.iter().any(|&pixel| pixel > 0), "the image is blank");
        }
    }
}

/// The quote image of this text only, with a short author name.
fn render_text(text: &str) -> GrayImage {
    render(&Quote {
        text,
        author: "I",
        context: None,
        photo: None,
    })
    .unwrap()
}

#[test]
fn emoji_of_several_characters_are_drawn_as_one() {
    let emoji = [
        ("face", "😀"),
        ("heart without a style", "❤"),
        ("heart with the emoji style", "❤\u{fe0f}"),
        ("flag", "🇧🇷"),
        ("flag of a region", "🏴󠁧󠁢󠁥󠁮󠁧󠁿"),
        ("keycap", "1\u{fe0f}\u{20e3}"),
        ("skin tone", "👍🏽"),
        ("family", "👨\u{200d}👩\u{200d}👧"),
        ("profession with a skin tone", "👩🏿\u{200d}🚀"),
        ("rainbow flag", "🏳\u{fe0f}\u{200d}🌈"),
    ];
    let box_size = render_text("日").dimensions();
    let size = render_text("😀").dimensions();
    assert_ne!(size, box_size);
    for (name, text) in emoji {
        assert_eq!(render_text(text).dimensions(), size, "{name}");
    }
    // These characters are also in the font of the text.
    for (text, emoji) in [("1", "1\u{fe0f}\u{20e3}"), ("©", "©\u{fe0f}")] {
        assert_ne!(render_text(text).dimensions(), size);
        assert_eq!(render_text(emoji).dimensions(), size);
    }
}

#[test]
fn emoji_are_wrapped_as_two_letters_and_never_split() {
    // The quotation marks take a column each, so 14 flags fit in the first line.
    for (flags, lines) in [(14, 1), (15, 2), (28, 2), (29, 3)] {
        let image = render_text(&"🇧🇷".repeat(flags));
        let same_height = render_text(&vec!["I"; lines].join("\n"));
        assert_eq!(image.height(), same_height.height(), "{flags} flags");
    }
}

#[test]
fn joined_emoji_are_wrapped_when_they_have_no_glyph_of_their_own() {
    let widest = render_text(&"W".repeat(LONGEST_MESSAGE)).width();
    let photo = photo("square-640");
    for (text, repeated) in [
        ("😀", "\u{200d}😀"),
        ("1", "\u{20e3}"),
        ("👍", "🏽"),
        ("👨🏽", "\u{200d}👩🏽\u{200d}👧🏽"),
    ] {
        // Telegram counts UTF-16 units.
        let count = (LONGEST_MESSAGE - 4) / repeated.encode_utf16().count();
        for count in [count, 80] {
            let text = format!("{text}{}", repeated.repeat(count));
            let image = render_text(&text);
            assert_telegram_accepts(&image);
            assert!(image.width() <= 2 * widest, "{}", image.width());
            let with_photo = render(&Quote {
                text: &text,
                author: "I",
                context: Some(&text),
                photo: Some(&photo),
            });
            assert_telegram_accepts(&with_photo.unwrap());
        }
    }
}

#[test]
fn empty_and_unusual_text_is_drawn_without_failing() {
    for text in [
        "",
        " ",
        "\n",
        "\u{0}",
        "\u{200b}",
        "\u{1f600}",
        "\u{100000}",
        "\u{10ffff}",
        "\u{fe0f}",
        " \u{fe0f}",
        "\u{200d}",
        "a\u{fe0f}\u{20e3}",
        "-",
    ] {
        for photo in [None, Some(&RgbImage::new(1, 1))] {
            render(&Quote {
                text,
                author: text,
                context: Some(text),
                photo,
            })
            .unwrap();
        }
    }
}
