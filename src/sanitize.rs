//! Makes untrusted text safe to print on a terminal.
//!
//! Escape sequences (CSI, OSC, DCS and friends, in 7- and 8-bit form) are
//! removed, as are all control characters except newline and tab.
//! Bidirectional controls are shown as `<U+202E>` so they cannot reorder what
//! the reader sees, and so are the invisible tag characters, which could hide
//! text meant for a language model.

use crate::validate::{is_bidi_control, is_tag_character};

/// How a string-type escape sequence may end.
#[derive(Clone, Copy)]
enum Terminator {
    /// OSC: BEL or ST.
    BelOrSt,
    /// DCS, SOS, PM, APC: ST only.
    St,
}

/// Finds string terminators, remembering failures so input made of many
/// unterminated sequences stays linear.
#[derive(Default)]
struct Scanner {
    no_end_before: [usize; 2],
}

impl Scanner {
    /// Index just past the terminator of a string starting at `from`. A string
    /// never runs past the end of its line.
    fn string_end(&mut self, chars: &[char], from: usize, kind: Terminator) -> Option<usize> {
        let memo = &mut self.no_end_before[kind as usize];
        if from < *memo {
            return None;
        }
        let mut i = from;
        while i < chars.len() {
            match chars[i] {
                '\x07' if matches!(kind, Terminator::BelOrSt) => return Some(i + 1),
                '\u{9c}' => return Some(i + 1),
                '\x1b' if chars.get(i + 1) == Some(&'\\') => return Some(i + 2),
                '\n' => break,
                _ => i += 1,
            }
        }
        *memo = i;
        None
    }
}

/// Index just past a CSI sequence whose parameters start at `from`.
fn csi_end(chars: &[char], mut from: usize) -> usize {
    while matches!(chars.get(from), Some('\x20'..='\x3f')) {
        from += 1;
    }
    if matches!(chars.get(from), Some('\x40'..='\x7e')) {
        from += 1;
    }
    from
}

/// Cleans text of any number of lines, such as a note body.
///
/// CRLF becomes LF. An unterminated escape sequence loses its introducer and
/// the rest stays visible.
pub fn terminal(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut scanner = Scanner::default();
    let mut i = 0;
    while let Some(&c) = chars.get(i) {
        let next = i + 1;
        i = match c {
            '\x1b' => match chars.get(next) {
                Some('[') => csi_end(&chars, next + 1),
                Some(']') => scanner
                    .string_end(&chars, next + 1, Terminator::BelOrSt)
                    .unwrap_or(next + 1),
                Some('P' | 'X' | '^' | '_') => scanner
                    .string_end(&chars, next + 1, Terminator::St)
                    .unwrap_or(next + 1),
                // Two or more bytes: intermediates, then one final byte.
                Some('\x20'..='\x7e') => {
                    let mut j = next;
                    while matches!(chars.get(j), Some('\x20'..='\x2f')) {
                        j += 1;
                    }
                    if matches!(chars.get(j), Some('\x30'..='\x7e')) {
                        j += 1;
                    }
                    j
                }
                _ => next,
            },
            '\u{9b}' => csi_end(&chars, next),
            '\u{9d}' => scanner
                .string_end(&chars, next, Terminator::BelOrSt)
                .unwrap_or(next),
            '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => scanner
                .string_end(&chars, next, Terminator::St)
                .unwrap_or(next),
            '\n' | '\t' => {
                out.push(c);
                next
            }
            _ if c.is_control() => next,
            _ if is_bidi_control(c) || is_tag_character(c) => {
                out.push_str(&format!("<U+{:04X}>", u32::from(c)));
                next
            }
            _ => {
                out.push(c);
                next
            }
        };
    }
    out
}

/// Like [`terminal`] for a value that must stay on one line, such as a
/// description or a name: newlines and tabs become spaces.
pub fn terminal_line(text: &str) -> String {
    terminal(text).replace(['\n', '\t', '\u{2028}', '\u{2029}'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_sequences() {
        for (input, want) in [
            ("plain\ttext\nhere", "plain\ttext\nhere"),
            ("\x1b[31mred\x1b[0m", "red"),
            ("a\x1b[2J\x1b[1;1Hb", "ab"),
            ("a\x1b]0;title\x07b", "ab"),
            ("a\x1b]52;c;ZXZpbA==\x1b\\b", "ab"),
            (
                "\x1b]8;;https://evil.example\x1b\\bank\x1b]8;;\x1b\\",
                "bank",
            ),
            ("a\x1bPdcs\x1b\\b\x1b_apc\x1b\\c\x1b^pm\x1b\\", "abc"),
            ("a\u{9b}31mb\u{9d}0;t\u{9c}c", "abc"),
            ("a\x1bcb\x1b(Bc\x1b7d", "abcd"),
            ("over\rwrite\r\n", "overwrite\n"),
            ("back\x08\x08space\0\x07\x7f", "backspace"),
            ("end\x1b", "end"),
            ("end\x1b[", "end"),
            ("x\u{202E}y", "x<U+202E>y"),
            ("x\u{E0041}y", "x<U+E0041>y"),
        ] {
            assert_eq!(terminal(input), want, "{input:?}");
        }
    }

    #[test]
    fn unterminated_string_keeps_text() {
        assert_eq!(terminal("a\x1b]0;no end\nnext"), "a0;no end\nnext");
        assert_eq!(terminal("a\x1bPx\x07y"), "axy");
    }

    #[test]
    fn many_unterminated_sequences_are_linear() {
        let input = "\x1b]".repeat(500_000) + &"\x1bP".repeat(500_000);
        let start = std::time::Instant::now();
        assert_eq!(terminal(&input), "");
        assert!(start.elapsed().as_secs() < 5);
    }

    #[test]
    fn output_never_has_controls() {
        let pieces = [
            "\x1b", "[", "]", "P", "\\", "\x07", "\u{9b}", "\u{9d}", "m", ";", "\n", "a",
        ];
        for a in pieces {
            for b in pieces {
                for c in pieces {
                    let out = terminal(&[a, b, c, a].concat());
                    assert!(!out.chars().any(|c| c.is_control() && c != '\n'));
                }
            }
        }
    }

    #[test]
    fn single_line() {
        assert_eq!(terminal_line("a\nb\tc\u{2028}d"), "a b c d");
    }
}
