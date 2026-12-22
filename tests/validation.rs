use std::time::{Duration, Instant};

use soapstone::validate::*;

fn check(text: &str) -> Result<(), ValidationError> {
    validate_body(text.as_bytes(), &BodyRules::default()).map(|_| ())
}

#[test]
fn accepts_ordinary_markdown() {
    for text in [
        "",
        "# Title\n\nSome *text*, `code`, a [link](https://example.com).\n",
        "- one\n- two\n    - nested\n\n> quote\n\n```html\n<script>alert(1)</script>\n```\n",
        "Inline code `<b>` and a comparison a < b > c.\n",
        "<https://example.com> and <someone@example.com>\n",
        "| a | b |\n|---|---|\n| 1 | 2 |\n\n~~gone~~\n\n- [x] done\n",
        "tab\there\r\nwindows line\r\n",
        "* * *\n\n- - -\n\n> * * *\n",
        "Émoji 🪨 and Ελληνικά\n",
        "&lt;b&gt; written as entities\n",
    ] {
        assert_eq!(check(text), Ok(()), "{text:?}");
    }
}

#[test]
fn refuses_raw_html() {
    for text in [
        "<script>alert(1)</script>",
        "<div>\nblock\n</div>",
        "text <span onclick=x>inline</span>",
        "<!-- comment -->",
        "a <!-- comment --> b",
        "<?php echo 1 ?>",
        "<!DOCTYPE html>",
        "<![CDATA[x]]>",
        "> <iframe src=x></iframe>",
        "- <img src=x onerror=y>",
        "# <b>heading</b>",
        "[<b>link</b>](https://example.com)",
        "| a |\n|---|\n| <br> |\n",
        // A code span in plain CommonMark, real HTML once tables split the row.
        "| a | b |\n|---|---|\n| `x | <b>` |\n",
        "$<b>x</b>$",
        "[^1]: <b>x</b>\n\nref[^1]",
    ] {
        assert_eq!(check(text), Err(ValidationError::RawHtml), "{text:?}");
    }
}

#[test]
fn refuses_control_characters() {
    for c in [
        '\0', '\x01', '\x07', '\x08', '\x0b', '\x0c', '\x1b', '\x7f', '\u{85}', '\u{9b}',
    ] {
        assert_eq!(
            check(&format!("a{c}b")),
            Err(ValidationError::ControlCharacter(c.into())),
            "{c:?}"
        );
    }
    for text in ["lone\rcr", "trailing\r", "\r\r\n"] {
        assert_eq!(
            check(text),
            Err(ValidationError::ControlCharacter(13)),
            "{text:?}"
        );
    }
}

#[test]
fn encoding_size_and_normal_form() {
    let rules = BodyRules::default();
    assert_eq!(
        validate_body(b"a\xff", &rules),
        Err(ValidationError::NotUtf8)
    );
    assert!(validate_body(&vec![b'a'; DEFAULT_MAX_BYTES], &rules).is_ok());
    assert_eq!(
        validate_body(&vec![b'a'; DEFAULT_MAX_BYTES + 1], &rules),
        Err(ValidationError::TooLarge {
            max: DEFAULT_MAX_BYTES
        })
    );
    let decomposed = "e\u{301}";
    assert_eq!(check(decomposed), Err(ValidationError::NotNfc));
    assert_eq!(check(&normalize(decomposed)), Ok(()));
}

#[test]
fn bidi_in_bodies_is_flagged_not_refused() {
    let rules = BodyRules::default();
    for c in ('\u{202A}'..='\u{202E}').chain('\u{2066}'..='\u{2069}') {
        let text = format!("a{c}b");
        assert!(validate_body(text.as_bytes(), &rules).unwrap().has_bidi);
    }
    assert!(!validate_body(b"plain", &rules).unwrap().has_bidi);
}

#[test]
fn nesting_limit() {
    let max = DEFAULT_MAX_NESTING;
    let deep = Err(ValidationError::TooDeep { max });
    assert_eq!(check(&format!("{}a", "> ".repeat(10))), Ok(()));
    assert_eq!(check(&format!("{}a", ">".repeat(max + 1))), deep);
    assert_eq!(check(&format!("{}a", "- ".repeat(max + 1))), deep);
    assert_eq!(check(&format!("{}a", "1. ".repeat(max + 1))), deep);
    let indented: String = (0..max)
        .map(|i| format!("{}- a\n", "  ".repeat(i)))
        .collect();
    assert_eq!(check(&indented), deep);
    let emphasis = format!("{}b{}", "*a ".repeat(40), " a*".repeat(40));
    assert_eq!(check(&emphasis), deep);
}

#[test]
fn pathological_input_is_fast() {
    let n = DEFAULT_MAX_BYTES;
    let fill = |unit: &str| unit.repeat(n / unit.len());
    let columns = n / 8;
    let wide_table = format!(
        "{}|\n{}|\n{}",
        "|a".repeat(columns),
        "|-".repeat(columns),
        "|\n".repeat(columns)
    );
    let cases = [
        fill(">"),
        fill("> "),
        fill("- "),
        fill("["),
        fill("]("),
        fill("[a]("),
        fill("![["),
        fill("*a **a "),
        fill("a_ "),
        fill("`"),
        fill("``a` "),
        fill("<a "),
        fill("<!--"),
        fill("\\"),
        fill("&#"),
        fill("[x]: y\n"),
        format!("[a]: {}\n{}", "u".repeat(n / 2), "[a] ".repeat(n / 8 - 8)),
        format!("e{}", "\u{316}\u{300}".repeat(n / 4 - 1)),
        format!("{}\n{}", "- ".repeat(30), "\n".repeat(n - 100)),
        wide_table,
    ];
    for case in cases {
        assert!(case.len() <= n);
        let start = Instant::now();
        let _ = check(&case);
        let took = start.elapsed();
        let head: String = case.chars().take(20).collect();
        assert!(took < Duration::from_secs(5), "{head:?} took {took:?}");
    }
}

#[test]
fn tag_and_box_names() {
    for ok in [
        "a",
        "human",
        "project",
        "inbox-alice",
        "2026",
        &"a".repeat(32),
    ] {
        assert_eq!(validate_tag_name(ok), Ok(()), "{ok}");
        assert_eq!(validate_box_name(ok), Ok(()), "{ok}");
    }
    for bad in [
        "",
        "A",
        "a b",
        "a_b",
        "é",
        "a.b",
        "a/b",
        "a\n",
        "\u{202E}a",
        &"a".repeat(33),
    ] {
        assert_eq!(
            validate_tag_name(bad),
            Err(ValidationError::Name),
            "{bad:?}"
        );
    }
}

#[test]
fn descriptions() {
    let max = DEFAULT_MAX_DESCRIPTION_CHARS;
    assert_eq!(
        normalize_description("  Cafe\u{301} talk  ", max).unwrap(),
        "Caf\u{e9} talk"
    );
    assert!(normalize_description(&"é".repeat(max), max).is_ok());
    let cases = [
        (" ", ValidationError::EmptyDescription),
        (
            &"a".repeat(max + 1),
            ValidationError::DescriptionTooLong { max },
        ),
        (
            &"a".repeat(max * 17),
            ValidationError::DescriptionTooLong { max },
        ),
        ("two\nlines", ValidationError::ControlCharacter(10)),
        ("tab\t", ValidationError::ControlCharacter(9)),
        ("esc\x1b[2J", ValidationError::ControlCharacter(27)),
        ("sep\u{2028}", ValidationError::ControlCharacter(0x2028)),
        ("hidden\u{E0041}", ValidationError::Invisible),
        ("abc\u{202E}def", ValidationError::Bidi),
        ("abc\u{2066}def", ValidationError::Bidi),
        ("<b>bold</b>", ValidationError::RawHtml),
    ];
    for (text, error) in cases {
        assert_eq!(normalize_description(text, max), Err(error), "{text:?}");
    }
}
