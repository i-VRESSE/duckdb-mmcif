//! The token grammar of mmCIF.

use std::ops::Range;

use memchr::{memchr, memchr_iter, memmem};

/// CIF whitespace. Vertical tab and form feed are not valid in CIF, but they
/// also separate tokens here. `u8::is_ascii_whitespace` leaves out the former.
pub(crate) fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t'..=b'\r')
}

/// The position of the next newline at or after `from`, or the end of the text.
pub(crate) fn line_end(text: &[u8], from: usize) -> usize {
    memchr(b'\n', &text[from..]).map_or(text.len(), |n| from + n)
}

pub(crate) fn is_line_start(text: &[u8], at: usize) -> bool {
    at == 0 || text[at - 1] == b'\n'
}

/// The end of a text field that starts at `start`: after the `;` of the next
/// line that starts with one.
pub(crate) fn text_field_end(text: &[u8], start: usize) -> usize {
    memmem::find(&text[start..], b"\n;").map_or(text.len(), |n| start + n + 2)
}

/// The end of a bare word that starts at `start`.
pub(crate) fn word_end(text: &[u8], start: usize) -> usize {
    text[start..]
        .iter()
        .position(|&byte| is_space(byte))
        .map_or(text.len(), |n| start + n)
}

/// One token, as it is written in the file.
///
/// A tag or a keyword such as `loop_` is also a token. The tokenizer does not
/// tell them apart from values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<'a> {
    offset: usize,
    raw: &'a [u8],
}

impl<'a> Token<'a> {
    /// The token that was found at `range` before. `None` if it is empty.
    pub(crate) fn from_range(text: &'a [u8], range: Range<usize>) -> Option<Self> {
        (!range.is_empty()).then(|| Self {
            offset: range.start,
            raw: &text[range],
        })
    }

    /// The position of the token in the text.
    pub fn range(&self) -> Range<usize> {
        self.offset..self.offset + self.raw.len()
    }

    /// The bytes in the file, with the quotes or the `;` delimiters.
    pub fn raw(&self) -> &'a [u8] {
        self.raw
    }

    /// Whether this is a null marker: `.` or `?` without quotes.
    pub fn is_null(&self) -> bool {
        matches!(self.raw, b"." | b"?")
    }

    /// The value, without the quotes or the `;` delimiters.
    ///
    /// A null marker is returned as it is, so call [`Token::is_null`] first.
    // Called for each value of a file. Without this, it is a real call from
    // other crates.
    #[inline]
    pub fn value(&self) -> &'a [u8] {
        let raw = self.raw;
        match raw.first() {
            Some(&quote @ (b'\'' | b'"')) => {
                let triple = [quote; 3];
                let body = &raw[1..];
                raw.strip_prefix(&triple)
                    .and_then(|rest| rest.strip_suffix(&triple))
                    .or_else(|| body.strip_suffix(&[quote]))
                    .unwrap_or(body) // no closing quote
            }
            // A text field always has more than one line. A plain ";x" does not.
            Some(b';') if memchr(b'\n', raw).is_some() => {
                let body = &raw[1..];
                match body.strip_suffix(b"\n;") {
                    Some(value) => value.strip_suffix(b"\r").unwrap_or(value),
                    None => body,
                }
            }
            _ => raw,
        }
    }
}

/// Iterates over the tokens of mmCIF text, and skips whitespace and comments.
///
/// It handles bare words, `'...'` and `"..."`, triple quotes, and text fields
/// between lines that start with `;`.
#[derive(Debug, Clone)]
pub struct Tokenizer<'a> {
    text: &'a [u8],
    pos: usize,
}

impl<'a> Tokenizer<'a> {
    /// Reads all of `text`.
    pub fn new(text: &'a [u8]) -> Self {
        Self { text, pos: 0 }
    }

    /// Reads only the bytes of `text` in `range`. Offsets stay relative to
    /// `text`.
    ///
    /// # Panics
    ///
    /// Panics if `range` ends after the end of `text`.
    pub fn with_range(text: &'a [u8], range: Range<usize>) -> Self {
        Self {
            text: &text[..range.end],
            pos: range.start,
        }
    }

    /// Where the next token is searched. A new tokenizer can continue there.
    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    fn skip_blank(&mut self) {
        while let Some(&byte) = self.text.get(self.pos) {
            if is_space(byte) {
                self.pos += 1;
            } else if byte == b'#' {
                self.pos = line_end(self.text, self.pos);
            } else {
                break;
            }
        }
    }

    /// The end of a quoted value that starts at `start`.
    fn quoted_end(&self, start: usize) -> usize {
        let quote = self.text[start];
        let triple = [quote; 3];
        if self.text[start..].starts_with(&triple) {
            let body = start + 3;
            return memmem::find(&self.text[body..], &triple)
                .map_or(self.text.len(), |n| body + n + 3);
        }
        // Only a quote before whitespace closes the value, so 'it's' is one.
        let body = start + 1;
        memchr_iter(quote, &self.text[body..])
            .map(|n| body + n + 1)
            .find(|&after| self.text.get(after).is_none_or(|&next| is_space(next)))
            .unwrap_or(self.text.len())
    }
}

impl<'a> Iterator for Tokenizer<'a> {
    type Item = Token<'a>;

    // Makes the loops over all tokens in the index about 40% faster.
    #[inline]
    fn next(&mut self) -> Option<Token<'a>> {
        self.skip_blank();
        let start = self.pos;
        let end = match self.text.get(start)? {
            b'\'' | b'"' => self.quoted_end(start),
            // Only a ';' at the start of a line opens a text field.
            b';' if is_line_start(self.text, start) => text_field_end(self.text, start),
            _ => word_end(self.text, start),
        };
        self.pos = end;
        Some(Token {
            offset: start,
            raw: &self.text[start..end],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(text: &str) -> Vec<&str> {
        Tokenizer::new(text.as_bytes())
            .map(|token| std::str::from_utf8(token.raw()).unwrap())
            .collect()
    }

    fn values(text: &str) -> Vec<&str> {
        Tokenizer::new(text.as_bytes())
            .map(|token| std::str::from_utf8(token.value()).unwrap())
            .collect()
    }

    #[test]
    fn reads_nulls_and_plain_tokens() {
        let nulls: Vec<_> = Tokenizer::new(b". ? foo .5 ?x '.'")
            .map(|token| token.is_null())
            .collect();
        assert_eq!(nulls, [true, true, false, false, false, false]);
        assert_eq!(raw(". ? foo abc"), [".", "?", "foo", "abc"]);
    }

    #[test]
    fn reads_quoted_values() {
        assert_eq!(raw("'ab''cd' tail"), ["'ab''cd'", "tail"]);
        assert_eq!(raw("\"a\"\"b\" rest"), ["\"a\"\"b\"", "rest"]);
        assert_eq!(values("'it's' \"say \"x\"\" ''"), ["it's", "say \"x\"", ""]);
    }

    #[test]
    fn reads_triple_quoted_values() {
        assert_eq!(raw("'''hello world''' x"), ["'''hello world'''", "x"]);
        assert_eq!(
            values("\"\"\"a\"b\"\"\" '''a\nb''' y"),
            ["a\"b", "a\nb", "y"]
        );
    }

    #[test]
    fn reads_text_fields() {
        assert_eq!(
            raw(";\nline one\nline two\n;\ndone"),
            [";\nline one\nline two\n;", "done"]
        );
        assert_eq!(values(";a\n_b.c 'd\n;\n"), ["a\n_b.c 'd"]);
        assert_eq!(values(";a\r\nb\r\n;\r\n"), ["a\r\nb"]);
    }

    #[test]
    fn a_semicolon_inside_a_line_does_not_open_a_text_field() {
        assert_eq!(values("1 ;x\n2"), ["1", ";x", "2"]);
    }

    #[test]
    fn skips_comments_only_between_tokens() {
        assert_eq!(values("a # b c\n#d\n'#e' f#g"), ["a", "#e", "f#g"]);
    }

    #[test]
    fn keeps_what_it_can_of_unterminated_values() {
        assert_eq!(values("'open\n2"), ["open\n2"]);
        assert_eq!(values(";open\n2\n"), ["open\n2\n"]);
        assert_eq!(values("'"), [""]);
    }

    #[test]
    fn separates_tokens_at_each_whitespace_character() {
        assert_eq!(raw("a\x0bb\x0cc\rd\te"), ["a", "b", "c", "d", "e"]);
    }

    #[test]
    fn accepts_bytes_that_are_not_utf8() {
        let tokens: Vec<_> = Tokenizer::new(b"caf\xe9 '\xff'")
            .map(|t| t.value())
            .collect();
        assert_eq!(tokens, [&b"caf\xe9"[..], &b"\xff"[..]]);
    }

    #[test]
    fn a_range_keeps_offsets_in_the_full_text() {
        let text = b"skip\n;a\n; 'b c'";
        let tokens: Vec<_> = Tokenizer::with_range(text, 5..12)
            .map(|token| (token.range(), token.value()))
            .collect();
        assert_eq!(tokens, [(5..9, &b"a"[..]), (10..12, &b"b"[..])]);
        // The byte before the range decides if a ';' starts a line.
        let inside: Vec<_> = Tokenizer::with_range(b"x;a\nb", 1..5)
            .map(|token| token.raw())
            .collect();
        assert_eq!(inside, [&b";a"[..], &b"b"[..]]);
    }
}
