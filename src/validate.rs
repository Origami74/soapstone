//! Rules for everything a user writes: note bodies, tag names, tag
//! descriptions and box names. All of it is treated as hostile.
//!
//! The server applies these on post. Clients should apply them again on read.

use pulldown_cmark::{Event, Options, Parser, Tag};
use unicode_normalization::{UnicodeNormalization, is_nfc};

/// Default size limit of a note body or attachment.
pub const DEFAULT_MAX_BYTES: usize = 256 * 1024;
/// Default limit on nested markdown structures.
pub const DEFAULT_MAX_NESTING: usize = 32;
/// Default length limit of a tag description, in characters.
pub const DEFAULT_MAX_DESCRIPTION_CHARS: usize = 500;
/// Longest tag or box name.
pub const MAX_NAME_LEN: usize = 32;

/// Upper bound on parser events, well above what an honest note produces.
const MAX_EVENTS: usize = 1_000_000;

/// Why a text was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    /// Over the size limit.
    #[error("larger than {max} bytes")]
    TooLarge {
        /// The limit in bytes.
        max: usize,
    },
    /// Not valid UTF-8.
    #[error("not valid UTF-8")]
    NotUtf8,
    /// A NUL or another control character.
    #[error("control character U+{0:04X} is not allowed")]
    ControlCharacter(u32),
    /// The text is not in Unicode normalisation form C.
    #[error("text is not NFC-normalised")]
    NotNfc,
    /// Raw HTML, including comments.
    #[error("raw HTML is not allowed")]
    RawHtml,
    /// Markdown structures nested too deeply.
    #[error("nested deeper than {max} levels")]
    TooDeep {
        /// The limit.
        max: usize,
    },
    /// Markdown that expands to an excessive number of elements.
    #[error("document is too complex")]
    TooComplex,
    /// A tag or box name outside `[a-z0-9-]{1,32}`.
    #[error("names must match [a-z0-9-]{{1,32}}")]
    Name,
    /// A bidirectional control character where none is allowed.
    #[error("bidirectional control characters are not allowed here")]
    Bidi,
    /// An invisible tag character where none is allowed.
    #[error("invisible tag characters are not allowed here")]
    Invisible,
    /// An empty description.
    #[error("description is empty")]
    EmptyDescription,
    /// A description over the length limit.
    #[error("description is longer than {max} characters")]
    DescriptionTooLong {
        /// The limit in characters.
        max: usize,
    },
}

/// Limits applied to a note body or attachment.
#[derive(Debug, Clone, Copy)]
pub struct BodyRules {
    /// Size limit in bytes of the plaintext.
    pub max_bytes: usize,
    /// Limit on nested markdown structures.
    pub max_nesting: usize,
}

impl Default for BodyRules {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            max_nesting: DEFAULT_MAX_NESTING,
        }
    }
}

/// An accepted body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Body<'a> {
    /// The text.
    pub text: &'a str,
    /// The text has bidirectional control characters, so what a reader sees
    /// may differ from what is there. Show a warning.
    pub has_bidi: bool,
}

/// True for the characters that embed, override or isolate text direction.
pub fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// True for the Unicode tag characters, which show as nothing to a person but
/// can spell out text that a language model reads.
pub fn is_tag_character(c: char) -> bool {
    matches!(c, '\u{E0000}'..='\u{E007F}')
}

/// Normalises text to NFC. Clients do this before encrypting a note.
pub fn normalize(text: &str) -> String {
    text.nfc().collect()
}

/// Validates the plaintext of a note body or attachment.
///
/// The text must be UTF-8 and NFC, without control characters other than tab,
/// newline and the CR of a CRLF pair, without raw HTML, and within the limits.
pub fn validate_body<'a>(bytes: &'a [u8], rules: &BodyRules) -> Result<Body<'a>, ValidationError> {
    if bytes.len() > rules.max_bytes {
        return Err(ValidationError::TooLarge {
            max: rules.max_bytes,
        });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ValidationError::NotUtf8)?;

    let mut has_bidi = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let allowed = match c {
            '\t' | '\n' => true,
            '\r' => chars.peek() == Some(&'\n'),
            _ => !c.is_control(),
        };
        if !allowed {
            return Err(ValidationError::ControlCharacter(c.into()));
        }
        has_bidi |= is_bidi_control(c);
    }
    if !is_nfc(text) {
        return Err(ValidationError::NotNfc);
    }

    check_markdown(text, rules.max_nesting)?;
    Ok(Body { text, has_bidi })
}

/// Counts the block quote and list markers that open a line.
///
/// This bounds nesting before the parser runs, so that one long line of
/// markers cannot make it do quadratic work.
fn leading_containers(line: &str, limit: usize) -> usize {
    let bytes = line.as_bytes();
    // Where the trailing run of only `marker` and blanks starts, to leave
    // thematic breaks such as `* * *` alone.
    let break_start = |marker: u8| {
        bytes
            .iter()
            .rposition(|&b| b != marker && !matches!(b, b' ' | b'\t' | b'\r'))
            .map_or(0, |p| p + 1)
    };
    let (dash, star) = (break_start(b'-'), break_start(b'*'));
    let blank = |b: Option<&u8>| matches!(b, None | Some(b' ' | b'\t' | b'\r'));

    let (mut i, mut depth) = (0, 0);
    while depth <= limit {
        while matches!(bytes.get(i), Some(b' ' | b'\t')) {
            i += 1;
        }
        match bytes.get(i) {
            Some(b'>') => i += 1,
            Some(&m @ (b'-' | b'+' | b'*')) if blank(bytes.get(i + 1)) => {
                let in_break = (m == b'-' && i >= dash) || (m == b'*' && i >= star);
                if in_break && bytes[i..].iter().filter(|&&b| b == m).take(3).count() == 3 {
                    break;
                }
                i += 1;
            }
            Some(b'0'..=b'9') => {
                let digits = bytes[i..]
                    .iter()
                    .take(10)
                    .take_while(|b| b.is_ascii_digit())
                    .count();
                let delimiter = bytes.get(i + digits);
                if digits > 9
                    || !matches!(delimiter, Some(b'.' | b')'))
                    || !blank(bytes.get(i + digits + 1))
                {
                    break;
                }
                i += digits + 1;
            }
            _ => break,
        }
        depth += 1;
    }
    depth
}

fn check_markdown(text: &str, max_nesting: usize) -> Result<(), ValidationError> {
    let too_deep = ValidationError::TooDeep { max: max_nesting };
    if text
        .split('\n')
        .any(|line| leading_containers(line, max_nesting) > max_nesting)
    {
        return Err(too_deep);
    }

    // Extensions change where inline HTML can occur (a table splits a code
    // span, for one), so check both as plain CommonMark and as GitHub flavour.
    let extended = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;
    for options in [Options::empty(), extended] {
        let mut depth = 0usize;
        for (count, event) in Parser::new_ext(text, options).enumerate() {
            if count >= MAX_EVENTS {
                return Err(ValidationError::TooComplex);
            }
            match event {
                Event::Html(_) | Event::InlineHtml(_) | Event::Start(Tag::HtmlBlock) => {
                    return Err(ValidationError::RawHtml);
                }
                Event::Start(_) => {
                    depth += 1;
                    if depth > max_nesting {
                        return Err(too_deep);
                    }
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    Ok(())
}

/// Checks a tag name against `[a-z0-9-]{1,32}`.
pub fn validate_tag_name(name: &str) -> Result<(), ValidationError> {
    let ok = (1..=MAX_NAME_LEN).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(ValidationError::Name)
    }
}

/// Checks a box name. Boxes follow the same rule as tags.
pub fn validate_box_name(name: &str) -> Result<(), ValidationError> {
    validate_tag_name(name)
}

/// Validates a tag description and returns the form to store: NFC, trimmed.
///
/// A description is a single line without control characters, bidirectional
/// controls, invisible tag characters or raw HTML.
pub fn normalize_description(text: &str, max_chars: usize) -> Result<String, ValidationError> {
    let too_long = ValidationError::DescriptionTooLong { max: max_chars };
    // Refuse oversized input before doing any work on it.
    if text.len() > max_chars.saturating_mul(16) {
        return Err(too_long);
    }
    for c in text.chars() {
        if is_bidi_control(c) {
            return Err(ValidationError::Bidi);
        }
        if is_tag_character(c) {
            return Err(ValidationError::Invisible);
        }
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            return Err(ValidationError::ControlCharacter(c.into()));
        }
    }
    let text = normalize(text.trim());
    if text.is_empty() {
        return Err(ValidationError::EmptyDescription);
    }
    if text.chars().count() > max_chars {
        return Err(too_long);
    }
    check_markdown(&text, DEFAULT_MAX_NESTING)?;
    Ok(text)
}
