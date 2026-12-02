//! Shared Valve KeyValues1 (KV1) lexical primitives.

use crate::error::{Result, malformed};

/// A token of KeyValues text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token<'a> {
    /// A quoted string's text, escapes left as they are.
    Text(&'a str),
    /// `{`
    Open,
    /// `}`
    Close,
}

/// The quoted strings and braces of KeyValues text, one at a time; comments and anything else
/// are skipped.
#[derive(Clone, Debug)]
pub struct Tokens<'a> {
    text: &'a str,
    at: usize,
    no_comment_end: Option<usize>,
    no_quote_end: usize,
}

impl<'a> Tokens<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            no_comment_end: None,
            no_quote_end: 0,
        }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        let bytes = self.text.as_bytes();
        while self.at < bytes.len() {
            let i = self.at;
            self.at += 1;
            match bytes[i] {
                b'"' if i >= self.no_quote_end => match quoted_end(bytes, i + 1) {
                    Ok(end) => {
                        self.at = end + 1;
                        return Some(Token::Text(&self.text[i + 1..end]));
                    }
                    Err(stop) => self.no_quote_end = stop,
                },
                b'{' => return Some(Token::Open),
                b'}' => return Some(Token::Close),
                b'/' if bytes.get(i + 1) == Some(&b'/') => self.at = line_end(bytes, i),
                b'/' if bytes.get(i + 1) == Some(&b'*') && self.no_comment_end.is_none() => {
                    match self.text[i + 2..].find("*/") {
                        Some(n) => self.at = i + n + 4,
                        None => self.no_comment_end = Some(i),
                    }
                }
                _ => {}
            }
        }
        None
    }
}

/// The quoted strings, unquoted tokens, and braces of KeyValues text, one at a time;
/// comments are skipped, and unterminated quotes are reported as an error.
#[derive(Clone, Debug)]
pub(crate) struct OrderedTokens<'a> {
    text: &'a str,
    at: usize,
    no_conditional_end: usize,
}

pub(crate) enum OrderedToken<'a> {
    Text(&'a str),
    Open,
    Close,
    Conditional(&'a str),
}

impl<'a> OrderedTokens<'a> {
    pub(crate) fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            no_conditional_end: 0,
        }
    }

    pub(crate) fn next_token(&mut self, expecting_key: bool) -> Result<Option<OrderedToken<'a>>> {
        let bytes = self.text.as_bytes();
        while self.at < bytes.len() {
            let i = self.at;
            match bytes[i] {
                b if b.is_ascii_whitespace() => {
                    self.at += 1;
                }
                b'/' if bytes.get(i + 1) == Some(&b'/') => {
                    self.at = line_end(bytes, i + 2);
                }
                b'/' if bytes.get(i + 1) == Some(&b'*') => match self.text[i + 2..].find("*/") {
                    Some(n) => self.at = i + n + 4,
                    None => self.at = bytes.len(),
                },
                b'{' => {
                    self.at += 1;
                    return Ok(Some(OrderedToken::Open));
                }
                b'}' => {
                    self.at += 1;
                    return Ok(Some(OrderedToken::Close));
                }
                b'"' => {
                    let end = if expecting_key {
                        ordered_key_end(bytes, i + 1)
                    } else {
                        quoted_end(bytes, i + 1)
                    }
                    .map_err(|_| malformed("keyvalues", "unterminated string"))?;
                    self.at = end + 1;
                    return Ok(Some(OrderedToken::Text(&self.text[i + 1..end])));
                }
                b'[' if i >= self.no_conditional_end && starts_conditional(&bytes[i + 1..]) => {
                    match conditional_end(bytes, i + 1) {
                        Ok(end) if bytes[i + 1..end].contains(&b'$') => {
                            self.at = end + 1;
                            return Ok(Some(OrderedToken::Conditional(&self.text[i..=end])));
                        }
                        Ok(end) => self.no_conditional_end = end,
                        Err(stop) => self.no_conditional_end = stop,
                    }
                    return Ok(Some(OrderedToken::Text(self.scan_word(i))));
                }
                _ => {
                    let word = self.scan_word(i);
                    return Ok(Some(OrderedToken::Text(word)));
                }
            }
        }
        Ok(None)
    }

    fn scan_word(&mut self, start: usize) -> &'a str {
        let bytes = self.text.as_bytes();
        self.at = start + 1;
        while self.at < bytes.len() {
            match bytes[self.at] {
                b if b.is_ascii_whitespace() => break,
                b'{' | b'}' | b'"' => break,
                b'/' if matches!(bytes.get(self.at + 1), Some(b'/' | b'*')) => break,
                _ => self.at += 1,
            }
        }
        &self.text[start..self.at]
    }
}

fn starts_conditional(rest: &[u8]) -> bool {
    matches!(
        rest,
        [b'$', ..] | [b'!', b'$', ..] | [b'(', ..] | [b'!', b'(', ..]
    )
}

fn conditional_end(bytes: &[u8], from: usize) -> std::result::Result<usize, usize> {
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b']' => return Ok(i),
            b'\n' | b'\r' | b'{' | b'}' | b'"' => return Err(i),
            b'/' if matches!(bytes.get(i + 1), Some(b'/' | b'*')) => return Err(i),
            _ => i += 1,
        }
    }
    Err(bytes.len())
}

fn ordered_key_end(bytes: &[u8], from: usize) -> std::result::Result<usize, usize> {
    // A VCFG binding can use a single backslash as its key before a quoted value.
    // An escaped quote followed by text still belongs to the current key.
    if let [b'\\', b'"', following @ ..] = &bytes[from..]
        && following.first().is_some_and(u8::is_ascii_whitespace)
        && following.trim_ascii_start().starts_with(b"\"")
    {
        return Ok(from + 1);
    }
    quoted_end(bytes, from)
}

pub(crate) fn line_end(bytes: &[u8], from: usize) -> usize {
    bytes[from..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |n| from + n)
}

pub(crate) fn quoted_end(bytes: &[u8], from: usize) -> std::result::Result<usize, usize> {
    let mut i = from;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Ok(i),
            b'\\' if bytes.get(i + 1).is_some_and(|&b| b != b'\n') => i += 2,
            b'\\' => return Err(i),
            _ => i += 1,
        }
    }
    Err(bytes.len())
}

pub(crate) fn only_comments(text: &str) -> bool {
    text.lines().all(|l| {
        let l = l.trim_start();
        l.is_empty() || l.starts_with("//")
    })
}

pub(crate) fn next_strict<'a>(rest: &mut &'a str, what: &'static str) -> Result<Option<Token<'a>>> {
    loop {
        *rest = rest.trim_start();
        match rest.strip_prefix("//") {
            Some(after) => *rest = after.split_once('\n').map_or("", |(_, tail)| tail),
            None => break,
        }
    }
    match rest.as_bytes().first() {
        None => Ok(None),
        Some(&b'{') => {
            *rest = &rest[1..];
            Ok(Some(Token::Open))
        }
        Some(&b'}') => {
            *rest = &rest[1..];
            Ok(Some(Token::Close))
        }
        Some(&b'"') => {
            let body = &rest[1..];
            let end = body
                .find('"')
                .ok_or_else(|| malformed(what, "an unterminated string"))?;
            *rest = &body[end + 1..];
            Ok(Some(Token::Text(&body[..end])))
        }
        Some(_) => Err(malformed(what, "an unquoted token")),
    }
}
