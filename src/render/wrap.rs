//! A port of Python 3.8's `textwrap.wrap(text, width, replace_whitespace=False)`.
//!
//! Lengths are counted in Unicode code points, as in Python, except that an emoji counts as
//! two, because it is about as wide as two letters.

use super::emoji::placeholder_glyph;
use unicode_general_category::{GeneralCategory, get_general_category};

const TAB_SIZE: usize = 8;

pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let text = expand_tabs(text);
    wrap_chunks(split_chunks(&text), width)
}

/// `str.expandtabs`.
fn expand_tabs(text: &str) -> Vec<char> {
    let mut expanded = Vec::with_capacity(text.len());
    let mut column = 0;
    for c in text.chars() {
        match c {
            '\t' => {
                let spaces = TAB_SIZE - column % TAB_SIZE;
                expanded.extend(std::iter::repeat_n(' ', spaces));
                column += spaces;
            }
            '\n' | '\r' => {
                expanded.push(c);
                column = 0;
            }
            _ => {
                expanded.push(c);
                column += columns(&[c]);
            }
        }
    }
    expanded
}

/// `TextWrapper._split`: split the text where a line may break.
///
/// Python does this with a regular expression. At each position it takes, in this order:
/// a run of whitespace; a dash of two or more hyphens between words; or the shortest word
/// that ends after a hyphen, at whitespace, or before such a dash.
fn split_chunks(text: &[char]) -> Vec<&[char]> {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < text.len() {
        let end = whitespace_end(text, start)
            .or_else(|| dash_end(text, start))
            .unwrap_or_else(|| word_end(text, start));
        chunks.push(&text[start..end]);
        start = end;
    }
    chunks
}

fn whitespace_end(text: &[char], start: usize) -> Option<usize> {
    let length = text[start..]
        .iter()
        .take_while(|&&c| is_whitespace(c))
        .count();
    (length > 0).then_some(start + length)
}

/// The end of a dash such as `--` that starts at `start` and is followed by a word.
fn dash_end(text: &[char], start: usize) -> Option<usize> {
    let after_word = start > 0 && is_word_or_punctuation(text[start - 1]);
    if !after_word {
        return None;
    }
    let length = text[start..].iter().take_while(|&&c| c == '-').count();
    let end = start + length;
    let before_word = text.get(end).is_some_and(|&c| is_word(c));
    (length >= 2 && before_word).then_some(end)
}

fn word_end(text: &[char], start: usize) -> usize {
    (start + 1..text.len())
        .find_map(|i| {
            if text[i] == '-' && breaks_after_hyphen(text, i) {
                Some(i + 1)
            } else if is_whitespace(text[i]) || dash_end(text, i).is_some() {
                Some(i)
            } else {
                None
            }
        })
        .unwrap_or(text.len())
}

/// Whether a compound word such as `guarda-chuva` may break after the hyphen at `i`.
fn breaks_after_hyphen(text: &[char], i: usize) -> bool {
    let letter = |index: Option<usize>| {
        index
            .and_then(|index| text.get(index))
            .is_some_and(|&c| is_letter(c))
    };
    let hyphen = |index: Option<usize>| index.and_then(|index| text.get(index)) == Some(&'-');

    let before = letter(i.checked_sub(1))
        && (letter(i.checked_sub(2)) || hyphen(i.checked_sub(2)) && letter(i.checked_sub(3)));
    let after =
        letter(Some(i + 1)) && (letter(Some(i + 2)) || hyphen(Some(i + 2)) && letter(Some(i + 3)));
    before && after
}

/// `TextWrapper._wrap_chunks`.
fn wrap_chunks(chunks: Vec<&[char]>, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut remaining = chunks.into_iter().rev().collect::<Vec<_>>();

    while let Some(first) = remaining.last() {
        if is_blank(first) && !lines.is_empty() {
            remaining.pop();
        }

        let mut line = Vec::new();
        let mut length = 0;
        while let Some(chunk) = remaining.pop_if(|chunk| length + columns(chunk) <= width) {
            length += columns(chunk);
            line.push(chunk);
        }

        // Break a word that does not fit in any line.
        if let Some(word) = remaining.last_mut()
            && columns(word) > width
        {
            let fitting = (0..=word.len())
                .take_while(|&end| length + columns(&word[..end]) <= width)
                .last();
            let (head, tail) = word.split_at(fitting.unwrap_or(0));
            line.push(head);
            *word = tail;
        }

        if line.last().is_some_and(|chunk| is_blank(chunk)) {
            line.pop();
        }
        if !line.is_empty() {
            lines.push(line.into_iter().flatten().collect());
        }
    }
    lines
}

/// The length of some text, whose emoji are placeholders.
fn columns(text: &[char]) -> usize {
    text.len() + text.iter().filter_map(|&c| placeholder_glyph(c)).count()
}

/// The whitespace that separates words for `textwrap`. It leaves out, for example, the
/// no-break space.
fn is_whitespace(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' ')
}

/// Whether Python's `str.strip` would leave nothing. Unlike `is_whitespace`, this covers
/// every Unicode space, and Python also counts four control characters.
fn is_blank(chunk: &[char]) -> bool {
    chunk
        .iter()
        .all(|&c| c.is_whitespace() || matches!(c, '\x1c'..='\x1f'))
}

/// `\w` in a Python regular expression.
fn is_word(c: char) -> bool {
    use GeneralCategory::*;
    c == '_'
        || matches!(
            get_general_category(c),
            UppercaseLetter
                | LowercaseLetter
                | TitlecaseLetter
                | ModifierLetter
                | OtherLetter
                | DecimalNumber
                | LetterNumber
                | OtherNumber
        )
}

/// `[^\d\W]` in a Python regular expression.
fn is_letter(c: char) -> bool {
    is_word(c) && get_general_category(c) != GeneralCategory::DecimalNumber
}

fn is_word_or_punctuation(c: char) -> bool {
    is_word(c) || matches!(c, '!' | '"' | '\'' | '&' | '.' | ',' | '?')
}
