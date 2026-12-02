//! Text KeyValues3: the form Valve's own scripts take (`scripts/soundmixers.txt`), a header
//! comment, then objects `{ key = value }`, arrays `[ a, b ]`, strings, hexadecimal blobs
//! `#[ 00 ff ]`, numbers and the words `true`, `false` and `null`.
//!
//! Every input is bounded: its size, its nesting and the number of values it holds.

use super::{Document, Object, Value};
use crate::budget::Budget;
use crate::error::{Result, malformed};

/// Most bytes a text document holds.
const MAX_BYTES: usize = 4 << 20;
/// Deepest nesting of objects and arrays.
const MAX_DEPTH: usize = 32;
/// Most values (members and elements) a document holds.
const MAX_VALUES: usize = 1 << 17;
/// Longest string, key or word.
const MAX_TOKEN: usize = 1 << 12;

/// Reads a text KV3 document. Numbers read as `Float` (or `Int` for whole ones), and a flag in
/// front of a string (`resource:"x"`) is retained. Syntax errors include their location.
pub fn parse_text(bytes: &[u8]) -> Result<Document> {
    parse_text_in(bytes, &mut Budget::named("kv3 text"))
}

/// [`parse_text`] within `budget`: each value is charged as a slot of its list (twice, for the
/// list's growth), each string and word as it is copied.
pub fn parse_text_in(bytes: &[u8], budget: &mut Budget) -> Result<Document> {
    if bytes.len() > MAX_BYTES {
        return Err(malformed(
            "kv3 text",
            "larger than any script of the install",
        ));
    }
    let bytes = without_bom(bytes);
    let bytes = bytes.strip_suffix(b"\0").unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).map_err(|_| malformed("kv3 text", "not UTF-8"))?;
    let format = header_body(bytes).and_then(format_guid).unwrap_or_default();
    let mut reader = Reader {
        text: text.as_bytes(),
        at: 0,
        values: 0,
        budget,
    };
    reader.skip_space()?;
    let root = reader.value(0)?;
    reader.skip_space()?;
    if reader.at != reader.text.len() {
        return Err(reader.fault("text after the document"));
    }
    Ok(Document { format, root })
}

fn without_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes)
}

fn header_body(bytes: &[u8]) -> Option<&[u8]> {
    let body = bytes.trim_ascii_start().strip_prefix(b"<!--")?;
    let body = body.trim_ascii_start().strip_prefix(b"kv3")?;
    body.first()
        .is_some_and(u8::is_ascii_whitespace)
        .then_some(body)
}

pub(crate) fn has_header(bytes: &[u8]) -> bool {
    header_body(without_bom(bytes)).is_some()
}

fn format_guid(header: &[u8]) -> Option<[u8; 16]> {
    let end = header.windows(3).position(|part| part == b"-->")?;
    let format = header[..end]
        .split(u8::is_ascii_whitespace)
        .find_map(|word| word.strip_prefix(b"format:"))?;
    let version = format.windows(9).position(|part| part == b":version{")?;
    let value = format[version + 9..].strip_suffix(b"}")?;
    let mut guid = [0; 16];
    let mut groups = value.split(|&byte| byte == b'-');
    for (range, reverse) in [
        (0..4, true),
        (4..6, true),
        (6..8, true),
        (8..10, false),
        (10..16, false),
    ] {
        let (pairs, spare) = groups.next()?.as_chunks::<2>();
        let output = &mut guid[range];
        if pairs.len() != output.len() || !spare.is_empty() {
            return None;
        }
        for (slot, &pair) in output.iter_mut().zip(pairs) {
            *slot = hex_byte(pair)?;
        }
        if reverse {
            output.reverse();
        }
    }
    groups.next().is_none().then_some(guid)
}

fn hex_byte([hi, lo]: [u8; 2]) -> Option<u8> {
    let digit = |b: u8| (b as char).to_digit(16).map(|n| n as u8);
    Some(digit(hi)? << 4 | digit(lo)?)
}

struct Reader<'a, 'b> {
    text: &'a [u8],
    at: usize,
    values: usize,
    budget: &'b mut Budget,
}

impl Reader<'_, '_> {
    fn fault(&self, what: &str) -> crate::error::Error {
        let line = 1 + self.text[..self.at.min(self.text.len())]
            .iter()
            .filter(|b| **b == b'\n')
            .count();
        malformed("kv3 text", format!("line {line}: {what}"))
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }

    /// Skips white space, commas, `//` and `/* */` comments, and `<!-- -->` headers.
    fn skip_space(&mut self) -> Result<()> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n' | b',') => self.at += 1,
                Some(b'/') if self.text.get(self.at + 1) == Some(&b'/') => {
                    while self.peek().is_some_and(|b| b != b'\n') {
                        self.at += 1;
                    }
                }
                Some(b'/') if self.text.get(self.at + 1) == Some(&b'*') => {
                    self.skip_until(b"*/")?;
                }
                Some(b'<') if self.text[self.at..].starts_with(b"<!--") => {
                    self.skip_until(b"-->")?;
                }
                _ => return Ok(()),
            }
        }
    }

    fn skip_until(&mut self, end: &[u8]) -> Result<()> {
        match self.text[self.at..]
            .windows(end.len())
            .position(|w| w == end)
        {
            Some(at) => {
                self.at += at + end.len();
                Ok(())
            }
            None => Err(self.fault("a comment that never ends")),
        }
    }

    fn count(&mut self) -> Result<()> {
        self.values += 1;
        if self.values > MAX_VALUES {
            return Err(self.fault("more values than any script has"));
        }
        self.budget.slots::<(String, Value)>(2)
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(self.fault("nested deeper than any script"));
        }
        self.count()?;
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b'#') if self.text[self.at..].starts_with(b"#[") => self.blob(),
            Some(_) => self.word(),
            None => Err(self.fault("a value was expected")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value> {
        self.at += 1;
        let mut object = Object::default();
        loop {
            self.skip_space()?;
            match self.peek() {
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Value::Object(object));
                }
                None => return Err(self.fault("an object that never ends")),
                _ => {}
            }
            let key = if self.peek() == Some(b'"') {
                self.string()?
            } else {
                self.token()?
            };
            self.skip_space()?;
            if self.peek() != Some(b'=') {
                return Err(self.fault("'=' after a key"));
            }
            self.at += 1;
            self.skip_space()?;
            let value = self.value(depth + 1)?;
            object.push(key, value);
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value> {
        self.at += 1;
        let mut list = Vec::new();
        loop {
            self.skip_space()?;
            match self.peek() {
                Some(b']') => {
                    self.at += 1;
                    return Ok(Value::Array(list));
                }
                None => return Err(self.fault("an array that never ends")),
                _ => list.push(self.value(depth + 1)?),
            }
        }
    }

    fn string(&mut self) -> Result<String> {
        if self.text[self.at..].starts_with(b"\"\"\"") {
            return self.multiline_string();
        }
        self.at += 1;
        let start = self.at;
        let mut length = 0;
        let mut escaped = false;
        loop {
            match self.peek() {
                None | Some(b'\r' | b'\n') => return Err(self.fault("a string that never ends")),
                Some(b'"') => break,
                Some(b'\\') => {
                    escaped = true;
                    self.at += 1;
                    self.string_escape(self.peek())?;
                }
                Some(_) => {}
            }
            self.at += 1;
            length += 1;
            if length > MAX_TOKEN {
                return Err(self.fault("a string longer than any script has"));
            }
        }
        let raw = &self.text[start..self.at];
        self.at += 1;
        if !escaped {
            return self.budget.text(raw);
        }
        self.budget.string_of(length)?;
        let mut out = Vec::with_capacity(length);
        let mut bytes = raw.iter().copied();
        while let Some(byte) = bytes.next() {
            out.push(if byte == b'\\' {
                self.string_escape(bytes.next())?
            } else {
                byte
            });
        }
        String::from_utf8(out).map_err(|_| self.fault("a string not UTF-8"))
    }

    fn string_escape(&self, byte: Option<u8>) -> Result<u8> {
        Ok(match byte {
            Some(b'a') => 7,
            Some(b'b') => 8,
            Some(b't') => b'\t',
            Some(b'n') => b'\n',
            Some(b'v') => 11,
            Some(b'f') => 12,
            Some(b'r') => b'\r',
            Some(c @ (b'"' | b'\'' | b'?' | b'\\' | b'/')) => c,
            _ => return Err(self.fault("an escape the format does not have")),
        })
    }

    fn multiline_string(&mut self) -> Result<String> {
        self.at += 3;
        self.at += match self.text.get(self.at..) {
            Some([b'\r', b'\n', ..]) => 2,
            Some([b'\n', ..]) => 1,
            _ => return Err(self.fault("a multiline string must start with a newline")),
        };
        let start = self.at;
        for line in self.text[start..].split_inclusive(|byte| *byte == b'\n') {
            if line.starts_with(b"\"\"\"") {
                let raw = &self.text[start..self.at];
                let raw = raw
                    .strip_suffix(b"\r\n")
                    .or_else(|| raw.strip_suffix(b"\n"))
                    .unwrap_or(raw);
                self.at += 3;
                self.budget.string_of(raw.len())?;
                let mut out = Vec::with_capacity(raw.len());
                let mut rest = raw;
                while let Some((&byte, tail)) = rest.split_first() {
                    match rest {
                        [b'\\', b'"', b'"', b'"', after @ ..] => {
                            out.extend_from_slice(b"\"\"\"");
                            rest = after;
                        }
                        [b'\r', b'\n', ..] => rest = tail,
                        _ => {
                            out.push(byte);
                            rest = tail;
                        }
                    }
                }
                return String::from_utf8(out).map_err(|_| self.fault("a string not UTF-8"));
            }
            self.at += line.len();
            if self.at - start > MAX_TOKEN {
                return Err(self.fault("a multiline string longer than any script has"));
            }
        }
        Err(self.fault("a multiline string that never ends"))
    }

    fn blob(&mut self) -> Result<Value> {
        self.at += 2;
        let length = self.text[self.at..]
            .iter()
            .position(|&byte| byte == b']')
            .ok_or_else(|| self.fault("a binary blob that never ends"))?;
        let pairs = self.text[self.at..self.at + length]
            .split(u8::is_ascii_whitespace)
            .filter(|part| !part.is_empty());
        let count = pairs.clone().count();
        self.budget.bytes(count)?;
        let mut blob = Vec::with_capacity(count);
        for pair in pairs {
            let value = pair
                .try_into()
                .ok()
                .and_then(hex_byte)
                .ok_or_else(|| self.fault("a blob byte must be two hexadecimal digits"))?;
            blob.push(value);
        }
        self.at += length + 1;
        Ok(Value::Blob(blob))
    }

    /// A bare word: letters, digits and `_ . - + : / @`.
    fn token(&mut self) -> Result<String> {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b"_.-+:/@".contains(&b))
        {
            self.at += 1;
            if self.at - start > MAX_TOKEN {
                return Err(self.fault("a word longer than any script has"));
            }
        }
        if self.at == start {
            return Err(self.fault("a word was expected"));
        }
        self.budget.text(&self.text[start..self.at])
    }

    /// `true`, `false`, `null`, a number, or a flag in front of a string.
    fn word(&mut self) -> Result<Value> {
        let mut word = self.token()?;
        if self.peek() == Some(b'"') && word.ends_with(':') {
            word.pop();
            return Value::String(self.string()?).with_flag(super::Flag::Text(word), self.budget);
        }
        match word.as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            "null" => Ok(Value::Null),
            _ => {
                if let Ok(whole) = word.parse::<i64>() {
                    return Ok(Value::Int(whole));
                }
                match word.parse::<f64>() {
                    Ok(number) if number.is_finite() => Ok(Value::Float(number)),
                    _ => Err(self.fault(&format!("'{word}' is no value"))),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_with_objects_arrays_strings_and_numbers_reads() {
        let text =
            b"<!-- kv3 encoding:text -->\n{ A = [ { n = \"x\" v = 0.5 i = 3 b = true }, ] // c\n }";
        let document = parse_text(text).expect("a document");
        let root = document.root.as_object().expect("an object");
        let first = root.get("A").and_then(Value::as_array).expect("an array")[0]
            .as_object()
            .expect("an object");
        assert_eq!(first.get("n").and_then(Value::as_str), Some("x"));
        assert_eq!(first.get("v").and_then(Value::as_f64), Some(0.5));
        assert_eq!(first.get("i").and_then(Value::as_f64), Some(3.0));
        assert_eq!(first.get("b").and_then(Value::as_bool), Some(true));
    }

    #[test]
    fn nesting_past_the_bound_is_refused_not_recursed_into() {
        let text = "{ a = ".repeat(1000) + &"}".repeat(1000);
        let err = parse_text(text.as_bytes()).unwrap_err();
        assert!(err.to_string().contains("nested deeper"), "{err}");
    }

    #[test]
    fn a_number_that_is_not_finite_is_refused() {
        for bad in ["{ v = NaN }", "{ v = inf }", "{ v = 1e999 }"] {
            let err = parse_text(bad.as_bytes()).unwrap_err();
            assert!(err.to_string().contains("is no value"), "{bad}: {err}");
        }
    }

    #[test]
    fn a_truncated_document_is_refused_with_its_line() {
        let err = parse_text(b"{\n a = [ 1 2\n").unwrap_err();
        assert!(err.to_string().contains("line 3"), "{err}");
    }
}
