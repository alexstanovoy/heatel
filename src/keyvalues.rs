//! KeyValues (KV1) text as Valve's scripts and localization files write it: quoted keys and
//! values, braces, `//` and `/* */` comments. Every reader is bounded: the text is an untrusted
//! file.
//!
//! ```
//! use heatel::keyvalues::{Kv, parse_kv};
//!
//! let tree = parse_kv(r#""GameInfo" { "FileSystem" { "SteamAppId" "570" } }"#)?;
//! let app = tree
//!     .get("GameInfo")
//!     .and_then(|b| b.get("FileSystem"))
//!     .and_then(|b| b.get("SteamAppId"));
//! assert!(matches!(app, Some(Kv::Text(t)) if t == "570"));
//! # Ok::<(), heatel::Error>(())
//! ```

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::{BuildHasher, RandomState};

use hashbrown::HashTable;

use crate::budget::Budget;
use crate::error::{Result, malformed};
use crate::kv1::{OrderedToken, OrderedTokens, quoted_end};
pub use crate::kv1::{Token, Tokens};

/// Deepest nesting of a script's blocks.
const MAX_DEPTH: usize = 64;

/// File-size limit for scripts and localization read through `text`.
const MAX_SCRIPT_FILE: usize = 16 << 20;
/// Dota's combined item definitions approach 50 MiB.
const MAX_ORDERED_FILE: usize = 64 << 20;

/// Cumulative allocation budget for the ordered tree and its per-block key indexes.
const MAX_ORDERED_BYTES: usize = 512 << 20;

/// Most tokens/nodes accepted by [`parse_ordered`] and [`parse_ordered_in`].
pub const MAX_ORDERED_NODES: usize = 1 << 22;

/// A script or localization file as text, without a byte-order mark. Invalid UTF-8 or files
/// over 16 MiB are errors.
pub fn text(bytes: &[u8]) -> Result<&str> {
    if bytes.len() > MAX_SCRIPT_FILE {
        return Err(malformed("keyvalues", format!("{} bytes", bytes.len())));
    }
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    std::str::from_utf8(bytes).map_err(|e| malformed("keyvalues", e.to_string()))
}

/// Decodes a UTF-8 (with optional BOM) or UTF-16LE/BE (with BOM) script or localization file
/// within the 16 MiB file-size limit.
pub fn decode_text(bytes: &[u8]) -> Result<Cow<'_, str>> {
    if bytes.len() > MAX_SCRIPT_FILE {
        return Err(malformed("keyvalues", format!("{} bytes", bytes.len())));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, u16::from_le_bytes).map(Cow::Owned);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, u16::from_be_bytes).map(Cow::Owned);
    }
    text(bytes).map(Cow::Borrowed)
}

fn decode_utf16(bytes: &[u8], word: fn([u8; 2]) -> u16) -> Result<String> {
    if !bytes.len().is_multiple_of(2) {
        return Err(malformed("keyvalues", "odd byte length in UTF-16 text"));
    }
    let units = bytes.as_chunks::<2>().0.iter().copied().map(word);
    let mut out = String::with_capacity(bytes.len() / 2);
    for ch in char::decode_utf16(units) {
        out.push(ch.map_err(|_| malformed("keyvalues", "invalid UTF-16 text"))?);
    }
    Ok(out)
}

/// A KeyValues node: a string, or a block of keys in file order (a repeated key keeps its
/// first value; repeated blocks merge into the first).
#[derive(Debug)]
pub enum Kv {
    /// A string value.
    Text(String),
    /// A block of keyed values.
    Block(Block),
}

/// A block's items in file order, each key's first place found by hash: a script may hold
/// any number of keys, and each is looked up as it is read.
#[derive(Default)]
pub struct Block {
    items: Vec<(String, Kv)>,
    first: HashTable<usize>,
    hasher: RandomState,
    conditions: Vec<(usize, String)>,
}

impl fmt::Debug for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Block")
            .field("items", &self.items)
            .field("conditions", &self.conditions)
            .finish()
    }
}

impl Block {
    /// The value of `key` (its first, keys matching exactly).
    pub fn get(&self, key: &str) -> Option<&Kv> {
        self.position(key).map(|at| &self.items[at].1)
    }

    /// The keys and values in file order.
    pub fn items(&self) -> &[(String, Kv)] {
        &self.items
    }

    fn position(&self, key: &str) -> Option<usize> {
        self.first
            .find(self.hasher.hash_one(key), |&at| self.items[at].0 == key)
            .copied()
    }

    fn push(&mut self, key: String, value: Kv) {
        let items = &self.items;
        let hasher = &self.hasher;
        self.first
            .entry(
                hasher.hash_one(key.as_str()),
                |&at| items[at].0 == key,
                |&at| hasher.hash_one(items[at].0.as_str()),
            )
            .or_insert(items.len());
        self.items.push((key, value));
    }

    fn add_condition(&mut self, text: &str, budget: &mut Budget) -> Result<()> {
        let index = self
            .items
            .len()
            .checked_sub(1)
            .ok_or_else(|| malformed("keyvalues", "a conditional without an associated key"))?;
        if self.conditions.len() == self.conditions.capacity() {
            let growth = self.conditions.len().max(4);
            budget.slots::<(usize, String)>(growth)?;
            self.conditions.reserve_exact(growth);
        }
        self.conditions.push((index, budget.copy(text)?));
        Ok(())
    }
}

impl Kv {
    /// The value of `key` in a block (keys match exactly); none for a string.
    pub fn get(&self, key: &str) -> Option<&Kv> {
        match self {
            Self::Block(block) => block.position(key).map(|at| &block.items[at].1),
            Self::Text(_) => None,
        }
    }

    /// The string value, or none for a block.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Block(_) => None,
        }
    }

    /// A block's keys and values in file order; none for a string.
    pub fn block(&self) -> Option<&[(String, Kv)]> {
        match self {
            Self::Block(block) => Some(&block.items),
            Self::Text(_) => None,
        }
    }

    /// The authored conditions on the item at `index` in [`Self::block`] order.
    pub fn conditions(&self, index: usize) -> impl Iterator<Item = &str> {
        let conditions = match self {
            Self::Block(block) => block.conditions.as_slice(),
            Self::Text(_) => &[],
        };
        let start = conditions.partition_point(|&(item, _)| item < index);
        conditions[start..]
            .iter()
            .take_while(move |&(item, _)| *item == index)
            .map(|(_, condition)| condition.as_str())
    }

    /// A block's keys and values in file order, or an empty slice for a string value.
    pub fn children(&self) -> &[(String, Kv)] {
        self.block().unwrap_or_default()
    }

    /// The children of child block `key`, or an empty slice when `key` is absent or not a block.
    pub fn children_of(&self, key: &str) -> &[(String, Kv)] {
        self.get(key).map_or(&[], Self::children)
    }

    /// The trimmed string value of child `key`, or `None` when absent or a block.
    pub fn trimmed(&self, key: &str) -> Option<&str> {
        self.get(key)?.as_str().map(str::trim)
    }

    /// The trimmed non-empty string value of child `key`.
    pub fn nonempty(&self, key: &str) -> Option<&str> {
        self.trimmed(key).filter(|value| !value.is_empty())
    }

    /// Whether a KeyValues flag string is truthy (`"1"` or ASCII case-insensitive `"true"`).
    pub fn is_truthy(value: &str) -> bool {
        value == "1" || value.eq_ignore_ascii_case("true")
    }

    /// Whether child `key` holds a truthy string flag (`"1"` or `"true"`).
    pub fn flag(&self, key: &str) -> bool {
        self.trimmed(key).is_some_and(Self::is_truthy)
    }

    /// Visits every nested block under `self` in depth-first file order.
    pub fn walk_blocks<'a>(
        &'a self,
        mut visit: impl FnMut(&'a str, &'a Kv) -> Result<()>,
    ) -> Result<()> {
        let mut stack: Vec<(&'a str, &'a Kv)> = Vec::new();
        let push = |stack: &mut Vec<(&'a str, &'a Kv)>, node: &'a Kv| {
            stack.extend(node.children().iter().rev().map(|(k, v)| (k.as_str(), v)));
        };
        push(&mut stack, self);
        while let Some((name, node)) = stack.pop() {
            if node.block().is_none() {
                continue;
            }
            visit(name, node)?;
            push(&mut stack, node);
        }
        Ok(())
    }
}

/// The tokens of `text`, read as they are asked for.
pub fn tokens(text: &str) -> Tokens<'_> {
    Tokens::new(text)
}

/// KeyValues text as a lossless ordered tree (a [`Kv::Block`] at the root).
///
/// Unlike [`parse_kv`], this retains unquoted keys and block names (such as Valve's
/// `soundscapes_manifest` root), preserves every repeated sibling sub-block (`playlooping`,
/// `playrandom`, `rndwave`) and repeated string key in file order without merging, keeps
/// anonymous `{ ... }` blocks under an empty key `""`, retains platform conditions for the
/// caller to evaluate, and rejects unbalanced braces,
/// unterminated strings, files larger than 64 MiB, nesting deeper than 64, or more than
/// [`MAX_ORDERED_NODES`] tokens.
pub fn parse_ordered(text: &str) -> Result<Kv> {
    parse_ordered_in(
        text,
        &mut Budget::with_limit("keyvalues", MAX_ORDERED_BYTES),
    )
}

/// [`parse_ordered`] within `budget`: every key, string, and block growth is charged before it
/// is allocated.
pub fn parse_ordered_in(text: &str, budget: &mut Budget) -> Result<Kv> {
    if text.len() > MAX_ORDERED_FILE {
        return Err(malformed("keyvalues", format!("{} bytes", text.len())));
    }
    let mut stack = vec![(String::new(), Block::default(), None)];
    let mut key: Option<String> = None;
    let mut condition = None;
    let mut lexer = OrderedTokens::new(text);
    let mut count = 0usize;
    while let Some(token) = lexer.next_token(key.is_none())? {
        count += 1;
        if count > MAX_ORDERED_NODES {
            return Err(malformed(
                "keyvalues",
                format!("more than {MAX_ORDERED_NODES} tokens"),
            ));
        }
        match token {
            OrderedToken::Open => {
                if stack.len() > MAX_DEPTH {
                    return Err(malformed("keyvalues", "blocks nested too deep"));
                }
                let block_key = key.take().unwrap_or_default();
                stack.push((block_key, Block::default(), condition.take()));
            }
            OrderedToken::Close => {
                if stack.len() < 2 {
                    return Err(malformed("keyvalues", "unexpected closing brace"));
                }
                key = None;
                condition = None;
                let (block_key, block, prefix) = stack.pop().expect("more than the root");
                let parent = &mut stack.last_mut().expect("the root stays").1;
                budget.charge(push_cost(parent, block_key.len()))?;
                parent.push(block_key, Kv::Block(block));
                if let Some(text) = prefix {
                    parent.add_condition(text, budget)?;
                }
            }
            OrderedToken::Conditional(text) if key.is_some() => {
                if condition.replace(text).is_some() {
                    return Err(malformed("keyvalues", "multiple conditions before a value"));
                }
            }
            OrderedToken::Conditional(text) => {
                let top = &mut stack.last_mut().expect("the root stays").1;
                top.add_condition(text, budget)?;
            }
            OrderedToken::Text(s) => match key.take() {
                None => {
                    budget.charge(s.len() + 16)?;
                    key = Some(s.to_owned());
                }
                Some(k) => {
                    let top = &mut stack.last_mut().expect("the root stays").1;
                    budget.charge(push_cost(top, k.len()) + s.len() + 16)?;
                    top.push(k, Kv::Text(s.to_owned()));
                    if let Some(text) = condition.take() {
                        top.add_condition(text, budget)?;
                    }
                }
            },
        }
    }
    if stack.len() != 1 {
        return Err(malformed("keyvalues", "unclosed block"));
    }
    Ok(Kv::Block(
        stack.pop().map(|(_, block, _)| block).unwrap_or_default(),
    ))
}

/// KeyValues text as a tree (a [`Kv::Block`] at the root). Keys and values are quoted strings;
/// a block without a key, or whose key already holds a string, is read and dropped; a repeated
/// block key reopens the first block of that key in its place. Blocks nested deeper than 64
/// are an error. What it makes is bounded by the text's size alone; [`parse_kv_in`] holds it to
/// a budget.
pub fn parse_kv(text: &str) -> Result<Kv> {
    parse(text, false, &mut Budget::new(usize::MAX))
}

/// [`parse_kv`] within `budget`: every key and string copied, every block's growth of its items
/// and of the index of its keys, charged before it is made.
pub fn parse_kv_in(text: &str, budget: &mut Budget) -> Result<Kv> {
    parse(text, false, budget)
}

/// [`parse_kv`] that keeps every repeated string key (a `precache` block lists its particles
/// under one key, `"particle"`, many times); [`Block::get`] still finds the first.
pub fn parse_kv_repeats(text: &str) -> Result<Kv> {
    parse(text, true, &mut Budget::new(usize::MAX))
}

/// Item storage and index growth. Retain the conservative charge for an index with owned keys
/// so callers' budgets cover the same scripts.
fn push_cost(block: &Block, key: usize) -> usize {
    let mut bytes = key + 16;
    let items = block.items.capacity();
    if block.items.len() == items {
        bytes += (2 * items).max(4).saturating_sub(items) * size_of::<(String, Kv)>();
    }
    if block.first.len() == block.first.capacity() {
        let grown = (2 * block.first.capacity()).max(3);
        let buckets = (grown * 8 / 7 + 1).next_power_of_two();
        bytes += buckets * (size_of::<(String, usize)>() + 1) + 16;
    }
    bytes
}

fn parse(text: &str, keep_repeats: bool, budget: &mut Budget) -> Result<Kv> {
    // Each open block: its items, and its key and place in its parent (none for a dropped one).
    let mut stack: Vec<Open> = vec![(Block::default(), None)];
    let mut key: Option<String> = None;
    for token in tokens(text) {
        match token {
            Token::Open => {
                if stack.len() > MAX_DEPTH {
                    return Err(malformed("keyvalues", "blocks nested too deep"));
                }
                let top = &mut stack.last_mut().expect("the root stays").0;
                let open = match key.take() {
                    Some(k) => match top.position(&k) {
                        None => Some((k, top.items.len(), Block::default())),
                        Some(at) => match &mut top.items[at].1 {
                            Kv::Block(block) => Some((k, at, std::mem::take(block))),
                            Kv::Text(_) => None,
                        },
                    },
                    None => None,
                };
                match open {
                    Some((k, at, block)) => stack.push((block, Some((k, at)))),
                    None => stack.push((Block::default(), None)),
                }
            }
            Token::Close => close(&mut stack, budget)?,
            Token::Text(s) => match key.take() {
                None => {
                    // A key waits for its value as a copy: charged as it is made, whatever comes
                    // after it (a key left at the end is dropped, as KeyValues readers drop one).
                    budget.charge(s.len() + 16)?;
                    key = Some(s.to_owned());
                }
                Some(k) => {
                    let top = &mut stack.last_mut().expect("the root stays").0;
                    if keep_repeats || top.position(&k).is_none() {
                        budget.charge(push_cost(top, k.len()) + s.len() + 16)?;
                        top.push(k, Kv::Text(s.to_owned()));
                    }
                }
            },
        }
    }
    while stack.len() > 1 {
        close(&mut stack, budget)?;
    }
    Ok(Kv::Block(
        stack.pop().map(|(block, _)| block).unwrap_or_default(),
    ))
}

/// An open block: its items so far, and its key and place in its parent.
type Open = (Block, Option<(String, usize)>);

/// Closes the innermost open block, putting it back in its place (the root stays open): where
/// it was taken from when reopened, else after its parent's items (none came while it was open).
fn close(stack: &mut Vec<Open>, budget: &mut Budget) -> Result<()> {
    if stack.len() < 2 {
        return Ok(());
    }
    let (block, place) = stack.pop().expect("more than the root");
    let Some((key, at)) = place else {
        return Ok(());
    };
    let parent = &mut stack.last_mut().expect("the root stays").0;
    match parent.items.get_mut(at) {
        Some((k, slot)) if *k == key => *slot = Kv::Block(block),
        _ => {
            budget.charge(push_cost(parent, key.len()))?;
            parent.push(key, Kv::Block(block));
        }
    }
    Ok(())
}

/// The localization's `"key" "value"` lines (`resource/localization/*_english.txt`), keys
/// lower-cased, the first of a key kept, `\"` and `\n` in values unescaped.
/// Use [`ordered_localization_table`] to iterate in key order.
pub fn localization_table(text: &str) -> HashMap<String, String> {
    let mut table = HashMap::new();
    read_localization(text, |key, value| {
        table.entry(key).or_insert(value);
    });
    table
}

/// The entries of [`localization_table`] in key order.
pub fn ordered_localization_table(text: &str) -> BTreeMap<String, String> {
    let mut table = BTreeMap::new();
    read_localization(text, |key, value| {
        table.entry(key).or_insert(value);
    });
    table
}

fn read_localization(text: &str, mut insert: impl FnMut(String, String)) {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let mut line_end = bytes[at..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(bytes.len(), |n| at + n);
        let mut cur = at;
        while cur < line_end {
            while cur < line_end
                && (bytes[cur].is_ascii_whitespace() || matches!(bytes[cur], b'{' | b'}'))
            {
                cur += 1;
            }
            if cur >= line_end || (bytes[cur] == b'/' && bytes.get(cur + 1) == Some(&b'/')) {
                break;
            }
            if let Some((key, value, end)) = localization_pair(text, cur) {
                let value = value.replace("\\\"", "\"").replace("\\n", "\n");
                insert(key.to_lowercase(), value);
                if end > line_end {
                    line_end = bytes[end..]
                        .iter()
                        .position(|&b| b == b'\n')
                        .map_or(bytes.len(), |n| end + n);
                }
                cur = end;
            } else {
                // Skip a block header token on the same line (e.g. `"Tokens" { "k" "v" }`) if
                // followed by `{`, otherwise advance to the next line.
                if bytes[cur] == b'"'
                    && let Ok(q_end) = quoted_end(bytes, cur + 1)
                    && q_end < line_end
                {
                    let mut after = q_end + 1;
                    while after < line_end && bytes[after].is_ascii_whitespace() {
                        after += 1;
                    }
                    if after < line_end && bytes[after] == b'{' {
                        cur = after + 1;
                        continue;
                    }
                }
                break;
            }
        }
        at = line_end + 1;
    }
}

/// A `"key" "value"` pair starting at line start `at` (whitespace may come first): the key, the
/// raw value and where the match ends.
fn localization_pair(text: &str, at: usize) -> Option<(&str, &str, usize)> {
    let bytes = text.as_bytes();
    let skip_ws = |mut i: usize| {
        while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        i
    };
    let i = skip_ws(at);
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    let key_start = i + 1;
    let key_end = key_start + bytes[key_start..].iter().position(|&b| b == b'"')?;
    if key_end == key_start {
        return None;
    }
    let i = skip_ws(key_end + 1);
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    let end = quoted_end(bytes, i + 1).ok()?;
    Some((&text[key_start..key_end], &text[i + 1..end], end + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localization_table_preserves_its_hash_map_return_type() {
        let table: HashMap<String, String> =
            localization_table("\"ALFA\" \"first\"\n\"alfa\" \"later\"");
        assert_eq!(table["alfa"], "first");
    }

    #[test]
    fn parsed_kv_debug_lists_authored_items_and_conditions() {
        let node = parse_ordered(r#""z" "last" [$WIN32] "a" "first" "z" "again""#).unwrap();
        assert_eq!(
            format!("{node:?}"),
            r#"Block(Block { items: [("z", Text("last")), ("a", Text("first")), ("z", Text("again"))], conditions: [(0, "[$WIN32]")] })"#,
        );
    }

    #[test]
    fn localization_iteration_is_sorted_and_retains_first_spelling() {
        let input = "\"zulu\" \"z\"\n\"ALFA\" \"first\"\n\"bravo\" \"b\"\n\"alfa\" \"later\"\n\"charlie\" \"c\"\n\"delta\" \"d\"\n\"echo\" \"e\"\n\"foxtrot\" \"f\"\n\"golf\" \"g\"";
        for _ in 0..4 {
            let table = ordered_localization_table(input);
            let keys: Vec<_> = table.keys().map(String::as_str).collect();
            assert_eq!(
                keys,
                [
                    "alfa", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "zulu"
                ]
            );
            assert_eq!(table["alfa"], "first");
        }
    }

    #[test]
    fn ordered_kv1_keeps_a_leading_escaped_quote_in_text() {
        let text = r#""note" "\" hello" "\" title" "value""#;
        let tree = parse_ordered(text).expect("escaped leading quotes");
        assert_eq!(tree.get("note").and_then(Kv::as_str), Some(r#"\" hello"#));
        assert_eq!(tree.get(r#"\" title"#).and_then(Kv::as_str), Some("value"));
    }

    #[test]
    fn localization_handles_adjacent_quotes_escaped_quotes_and_empty_values() {
        let input = concat!(
            "\"lang\"\n{\n",
            "\"Tokens\"\n{\n",
            "\"DOTA_Tooltip_ability_special_bonus_unique_witch_doctor_2\"\"+12% Maledict Damage\"\n",
            "\"escaped_key\" \"say \\\"hello\\\"\\nworld\"\n",
            "\"adjacent_escaped\"\"say \\\"hi\\\"\"\n",
            "\"empty_spaced\" \"\"\n",
            "\"empty_adjacent\"\"\"\n",
            "\"normal\" \"value\"\n",
            "}\n}\n",
        );
        let table = localization_table(input);
        assert_eq!(
            table
                .get("dota_tooltip_ability_special_bonus_unique_witch_doctor_2")
                .map(String::as_str),
            Some("+12% Maledict Damage")
        );
        assert_eq!(
            table.get("escaped_key").map(String::as_str),
            Some("say \"hello\"\nworld")
        );
        assert_eq!(
            table.get("adjacent_escaped").map(String::as_str),
            Some("say \"hi\"")
        );
        assert_eq!(table.get("empty_spaced").map(String::as_str), Some(""));
        assert_eq!(table.get("empty_adjacent").map(String::as_str), Some(""));
        assert_eq!(table.get("normal").map(String::as_str), Some("value"));
    }

    #[test]
    fn localization_reads_multiple_same_line_pairs_and_decode_text_handles_utf16() {
        let same_line = r#""lang" { "Tokens" { "First" "one" "Second" "two" // trailing comment
"Third" "three" } }"#;
        let table = ordered_localization_table(same_line);
        assert_eq!(table.get("first").map(String::as_str), Some("one"));
        assert_eq!(table.get("second").map(String::as_str), Some("two"));
        assert_eq!(table.get("third").map(String::as_str), Some("three"));

        let mut utf16le = vec![0xFF, 0xFE];
        for unit in "\"lang\" { \"k\" \"v\" }".encode_utf16() {
            utf16le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_text(&utf16le).unwrap(), "\"lang\" { \"k\" \"v\" }");

        let mut utf16be = vec![0xFE, 0xFF];
        for unit in "hello".encode_utf16() {
            utf16be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_text(&utf16be).unwrap(), "hello");
    }

    #[test]
    fn localization_reads_later_pairs_after_a_multiline_value() {
        let table = ordered_localization_table(
            r#""lang" { "Tokens" {
"first" "line one
line two" "next" "still on this line"
} }"#,
        );
        assert_eq!(
            table.get("next").map(String::as_str),
            Some("still on this line")
        );
    }

    #[test]
    fn kv_parser_handles_adjacent_quotes_escaped_quotes_empty_values_and_nested_blocks() {
        let input = r#""Root" { "Sub" { "k1""v1" "k2" "" "k3""a\"b" "Inner" { "x""y" } } }"#;
        let tree = parse_kv(input).unwrap();
        let sub = tree.get("Root").unwrap().get("Sub").unwrap();
        assert_eq!(sub.get("k1").and_then(Kv::as_str), Some("v1"));
        assert_eq!(sub.get("k2").and_then(Kv::as_str), Some(""));
        assert_eq!(sub.get("k3").and_then(Kv::as_str), Some(r#"a\"b"#));
        assert_eq!(
            sub.get("Inner").unwrap().get("x").and_then(Kv::as_str),
            Some("y")
        );
    }

    #[test]
    fn parse_ordered_preserves_unquoted_names_and_repeated_sibling_blocks() {
        let input = r#"
// comment
soundscapes_manifest
{
    "file" "scripts/a.txt"
    /* block comment */
    "playlooping" { "wave" "sounds/a.vsnd" }
    "playlooping" { "wave" "sounds/b.vsnd" }
    "playrandom"
    {
        "rndwave"
        {
            "wave" "sounds/r1.vsnd"
            "wave" "sounds/r2.vsnd"
        }
        "rndwave"
        {
            "wave" "sounds/r3.vsnd"
        }
    }
}
"#;
        let tree = parse_ordered(input).unwrap();
        let root = tree.block().unwrap();
        assert_eq!(root.len(), 1);
        assert_eq!(root[0].0, "soundscapes_manifest");
        let items = root[0].1.block().unwrap();
        let keys: Vec<&str> = items.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["file", "playlooping", "playlooping", "playrandom"]);
        assert_eq!(
            items[1].1.get("wave").and_then(Kv::as_str),
            Some("sounds/a.vsnd")
        );
        assert_eq!(
            items[2].1.get("wave").and_then(Kv::as_str),
            Some("sounds/b.vsnd")
        );
        let rndwaves: Vec<&[(String, Kv)]> = items[3]
            .1
            .block()
            .unwrap()
            .iter()
            .filter_map(|(k, v)| (k == "rndwave").then(|| v.block()).flatten())
            .collect();
        assert_eq!(rndwaves.len(), 2);
        assert_eq!(rndwaves[0].len(), 2);
        assert_eq!(rndwaves[1].len(), 1);
    }

    #[test]
    fn parse_ordered_enforces_bounds_and_syntax() {
        assert!(parse_ordered("\"a\" { \"b\" \"c\"").is_err());
        assert!(parse_ordered("}").is_err());
        assert!(parse_ordered("\"unterminated").is_err());
        let deep = format!(
            "{} {}",
            "a {".repeat(MAX_DEPTH + 1),
            "}".repeat(MAX_DEPTH + 1)
        );
        assert!(parse_ordered(&deep).is_err());
        let mut tiny = Budget::new(16);
        assert!(parse_ordered_in("\"a\" \"bbbbbbbbbbbbbbbbbbbb\"", &mut tiny).is_err());
    }

    #[test]
    fn parse_ordered_retains_compound_spaced_conditionals_and_stays_linear() {
        let input = r#""settings" {
            "platform" "desktop" [$WIN32 || $LINUX]
            "sub" [!($X360 || $PS3)] { "x" "1" }
            "shared" "always"
        }"#;
        let tree = parse_ordered(input).unwrap();
        let settings = tree.get("settings").unwrap();
        assert_eq!(
            settings.conditions(0).collect::<Vec<_>>(),
            ["[$WIN32 || $LINUX]"]
        );
        assert_eq!(
            settings.conditions(1).collect::<Vec<_>>(),
            ["[!($X360 || $PS3)]"]
        );
        assert_eq!(settings.get("shared").and_then(Kv::as_str), Some("always"));

        // Many unclosed or dollar-less conditional openers on one line must scan in linear time.
        let _ = parse_ordered(&"[$ ".repeat(50_000));
        let _ = parse_ordered(&format!("{}]", "[( ".repeat(50_000)));
    }
}
