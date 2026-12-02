use super::source::{MAX_SOURCE_BYTES, SourceKind, source_from_resource};
use crate::budget::Budget;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::resource::Resource;

/// Most image references in one `.vcss_c` header.
pub const MAX_IMAGES: usize = 16_384;
/// Largest CSS payload accepted by the parser.
const MAX_CSS_BYTES: usize = MAX_SOURCE_BYTES;
const MAX_SOURCE_LOCATIONS: usize = 1 << 20;
/// Most style rules in one stylesheet.
pub const MAX_RULES: usize = 65_536;
/// Most `@import` directives in one stylesheet.
const MAX_IMPORTS: usize = 1024;
/// Most `@define` variables in one stylesheet.
const MAX_DEFINES: usize = 16_384;
/// Most `@keyframes` blocks in one stylesheet.
const MAX_KEYFRAMES: usize = 4096;
/// Most comma-separated selectors on a single rule.
pub const MAX_SELECTORS_PER_RULE: usize = 256;
/// Most combinator-separated compound segments in a single selector.
pub const MAX_SEGMENTS_PER_SELECTOR: usize = 16;
/// Most classes or pseudo-classes in one compound selector.
pub const MAX_SIMPLE_SELECTORS: usize = 64;
/// Most declarations in a single rule or keyframe stop.
pub const MAX_DECLARATIONS_PER_RULE: usize = 512;
/// Deepest `:not(...)` nesting allowed in a selector.
pub const MAX_NOT_DEPTH: usize = 4;

/// Advances `pos` past one UTF-8 character in `s`, staying on a valid char boundary.
fn advance_char(s: &str, pos: usize) -> usize {
    match s.get(pos..).and_then(|tail| tail.chars().next()) {
        Some(ch) => pos + ch.len_utf8(),
        None => s.len(),
    }
}

/// Advances past an ASCII backslash `\` and the full UTF-8 character that follows it (if any).
fn advance_escape(s: &str, pos: usize) -> usize {
    let after_slash = (pos + 1).min(s.len());
    advance_char(s, after_slash)
}

/// Skips from the opening `/*` at `pos` to just after the closing `*/`, or to `s.len()`.
fn skip_block_comment(s: &str, mut pos: usize) -> usize {
    let bytes = s.as_bytes();
    pos = (pos + 2).min(bytes.len());
    while pos < bytes.len() {
        if bytes[pos] == b'*' && bytes.get(pos + 1) == Some(&b'/') {
            return pos + 2;
        }
        pos = advance_char(s, pos);
    }
    bytes.len()
}

/// A compiled Panorama stylesheet (`.vcss_c`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Stylesheet {
    /// CRC32 stored in the `.vcss_c` `DATA` header (`0` when parsed from raw CSS text).
    pub crc32: u32,
    /// Source locations from the optional SrMa block, in compiler order.
    pub source_map: Vec<SourceLocation>,
    /// Referenced image paths and dimensions from the `.vcss_c` `DATA` header.
    pub images: Vec<ImageRef>,
    /// Paths named by `@import` directives, in document order.
    pub imports: Vec<String>,
    /// `@define name: value;` variables, in document order.
    pub defines: Vec<Define>,
    /// Style rules in document order.
    pub rules: Vec<Rule>,
    /// `@keyframes` animation blocks in document order.
    pub keyframes: Vec<Keyframes>,
}

/// A DBITSLC entry relating compiled stylesheet bytes to their source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SourceLocation {
    /// Byte offset in the stored CSS.
    pub offset: u32,
    /// Line recorded by the compiler.
    pub line: u32,
    /// Column recorded by the compiler.
    pub column: u32,
}

/// One image entry from a `.vcss_c` `DATA` block header.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ImageRef {
    /// Resource path (e.g. `panorama/images/topbar/topbar_png.vtex`).
    pub path: String,
    /// Authored width in pixels.
    pub width: u16,
    /// Authored height in pixels.
    pub height: u16,
    /// Image CRC32 recorded by Valve's resource compiler, or zero for a CRC-free entry.
    pub crc32: u32,
}

/// One `@define name: value;` constant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Define {
    /// Variable identifier without leading `@define`.
    pub name: String,
    /// Raw value text before substitution.
    pub value: String,
}

/// One CSS style rule: one or more selectors and a list of declarations.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Rule {
    /// Comma-separated selectors that trigger this rule.
    pub selectors: Vec<Selector>,
    /// Property declarations inside `{ ... }`, in document order.
    pub declarations: Vec<Declaration>,
}

/// One `property: value;` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Declaration {
    /// Lowercased ASCII property name.
    pub property: String,
    /// Trimmed value string.
    pub value: String,
}

/// One `@keyframes` animation block.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Keyframes {
    /// Animation name (unquoted).
    pub name: String,
    /// Keyframe stops (e.g. `0%`, `50%`, `100%`, `from`, `to`).
    pub stops: Vec<KeyframeStop>,
}

/// One stop inside `@keyframes`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct KeyframeStop {
    /// Stop selector text (e.g. `0%`, `100%`).
    pub offset: String,
    /// Declarations applied at this stop.
    pub declarations: Vec<Declaration>,
}

/// A parsed selector chain from leftmost ancestor to rightmost subject.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Selector {
    /// Compound selectors ordered from ancestor to subject.
    /// `segments[0].combinator` is `None`; subsequent segments carry the combinator linking them
    /// to the preceding segment.
    pub segments: Vec<SelectorSegment>,
}

impl Selector {
    /// CSS specificity tuple `(ids, classes + pseudos, tags)`.
    pub fn specificity(&self) -> (u32, u32, u32) {
        let mut ids = 0u32;
        let mut classes = 0u32;
        let mut tags = 0u32;
        for segment in &self.segments {
            let (i, c, t) = segment.compound.specificity();
            ids = ids.saturating_add(i);
            classes = classes.saturating_add(c);
            tags = tags.saturating_add(t);
        }
        (ids, classes, tags)
    }
}

/// One link in a [`Selector`] chain.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct SelectorSegment {
    /// Combinator separating the previous segment from this one (`None` for the first segment).
    pub combinator: Option<Combinator>,
    /// Compound selector matched against a single panel.
    pub compound: CompoundSelector,
}

/// Relationship between two adjacent [`CompoundSelector`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum Combinator {
    /// Whitespace combinator (`A B`): any descendant.
    Descendant,
    /// Child combinator (`A > B`): direct child only.
    Child,
}

/// Simple selectors that must all match the same panel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct CompoundSelector {
    /// Optional element tag (`Panel`, `Label`, `DOTADashboard`, ...); `None` for `*` or omitted.
    pub tag: Option<String>,
    /// Optional `#id` matcher.
    pub id: Option<String>,
    /// `.class` matchers.
    pub classes: Vec<String>,
    /// Pseudo-class matchers (`:hover`, `:selected`, `:not(...)`, ...).
    pub pseudos: Vec<PseudoClass>,
}

impl CompoundSelector {
    /// CSS specificity contribution `(ids, classes + pseudos, tags)`.
    pub fn specificity(&self) -> (u32, u32, u32) {
        let mut ids = u32::from(self.id.is_some());
        let mut classes = self.classes.len() as u32;
        let mut tags = u32::from(self.tag.is_some());
        for pseudo in &self.pseudos {
            match pseudo {
                PseudoClass::Not(inner) => {
                    let (i, c, t) = inner.specificity();
                    ids = ids.saturating_add(i);
                    classes = classes.saturating_add(c);
                    tags = tags.saturating_add(t);
                }
                _ => {
                    classes = classes.saturating_add(1);
                }
            }
        }
        (ids, classes, tags)
    }

    fn is_empty(&self) -> bool {
        self.tag.is_none()
            && self.id.is_none()
            && self.classes.is_empty()
            && self.pseudos.is_empty()
    }
}

/// Panorama pseudo-class matcher.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub enum PseudoClass {
    /// `:hover`
    Hover,
    /// `:active`
    Active,
    /// `:selected`
    Selected,
    /// `:disabled`
    Disabled,
    /// `:enabled`
    Enabled,
    /// `:focus`
    Focus,
    /// `:descendantfocus`
    DescendantFocus,
    /// `:parentdisabled`
    ParentDisabled,
    /// `:not(<compound>)`
    Not(Box<CompoundSelector>),
    /// Any other pseudo-class token (stored lowercased without leading `:`).
    Other(String),
}

/// Decodes a compiled `.vcss_c` file into a [`Stylesheet`].
pub fn read_style(bytes: &[u8]) -> Result<Stylesheet> {
    read_style_in(bytes, &mut Budget::named("vcss"))
}

/// Decodes a compiled `.vcss_c` file into a [`Stylesheet`] within `budget`.
pub fn read_style_in(bytes: &[u8], budget: &mut Budget) -> Result<Stylesheet> {
    let resource = Resource::parse_in(bytes, budget)?;
    style_from_resource(&resource, budget)
}

/// Decodes the `DATA` block of an already-parsed `.vcss_c` [`Resource`].
pub fn style_from_resource(resource: &Resource<'_>, budget: &mut Budget) -> Result<Stylesheet> {
    let source = source_from_resource(resource, SourceKind::Style, budget)?;
    let mut sheet = parse_css_in(source.text, budget)?;
    sheet.crc32 = source.crc32.unwrap_or_default();
    sheet.images = source.images;
    if let Some(map) = resource.kv3_in(b"SrMa", budget) {
        sheet.source_map = source_locations(&map?.root, source.text.len(), budget)?;
    }
    Ok(sheet)
}

fn source_locations(
    root: &Value,
    text_len: usize,
    budget: &mut Budget,
) -> Result<Vec<SourceLocation>> {
    if let Some(table) = root.get("DBITSLC") {
        if matches!(table.unflagged(), Value::Null) {
            return Ok(Vec::new());
        }
        return dbitslc_locations(table, text_len, budget);
    }
    if let Some(ranges) = root.get("SourceByteRangeToDestByteRange") {
        if matches!(ranges.unflagged(), Value::Null) {
            return Ok(Vec::new());
        }
        return legacy_range_locations(root.get("SourceLineByteIndexes"), ranges, text_len, budget);
    }
    Ok(Vec::new())
}

fn source_u32(v: &Value) -> Result<u32> {
    v.as_u64()
        .and_then(|i| u32::try_from(i).ok())
        .ok_or_else(|| malformed("vcss", "invalid source location"))
}

fn dbitslc_locations(
    table: &Value,
    text_len: usize,
    budget: &mut Budget,
) -> Result<Vec<SourceLocation>> {
    let rows = table
        .as_array()
        .filter(|rows| rows.len() <= MAX_SOURCE_LOCATIONS)
        .ok_or_else(|| malformed("vcss", "invalid source map table"))?;
    budget.slots::<SourceLocation>(rows.len())?;
    let mut output = Vec::with_capacity(rows.len());
    let mut previous = 0;
    for row in rows {
        let Some([offset, line, column]) = row.as_array() else {
            return Err(malformed(
                "vcss",
                "source location must have three integers",
            ));
        };
        let offset = source_u32(offset)?;
        if offset < previous || offset as usize > text_len {
            return Err(malformed(
                "vcss",
                "source location outside the compiled CSS",
            ));
        }
        output.push(SourceLocation {
            offset,
            line: source_u32(line)?,
            column: source_u32(column)?,
        });
        previous = offset;
    }
    Ok(output)
}

fn legacy_range_locations(
    line_indexes: Option<&Value>,
    ranges: &Value,
    text_len: usize,
    budget: &mut Budget,
) -> Result<Vec<SourceLocation>> {
    let mut line_starts = Vec::new();
    if let Some(lines) = line_indexes
        && !matches!(lines.unflagged(), Value::Null)
    {
        let rows = lines
            .as_array()
            .filter(|rows| rows.len() <= MAX_SOURCE_LOCATIONS)
            .ok_or_else(|| malformed("vcss", "invalid legacy source line table"))?;
        budget.slots::<u32>(rows.len())?;
        line_starts.reserve(rows.len());
        let mut prev_line = 0u32;
        for row in rows {
            let start = source_u32(row)?;
            if start < prev_line {
                return Err(malformed("vcss", "unsorted legacy source line offsets"));
            }
            line_starts.push(start);
            prev_line = start;
        }
    }

    let rows = ranges
        .as_array()
        .filter(|rows| rows.len() <= MAX_SOURCE_LOCATIONS)
        .ok_or_else(|| malformed("vcss", "invalid legacy source range table"))?;
    budget.slots::<SourceLocation>(rows.len())?;
    let mut output = Vec::with_capacity(rows.len());
    let mut previous = 0u32;
    for row in rows {
        let Some([src, dst]) = row.as_array() else {
            return Err(malformed(
                "vcss",
                "legacy source range must pair source and destination spans",
            ));
        };
        let Some([src_start, _src_end]) = src.as_array() else {
            return Err(malformed("vcss", "invalid legacy source span"));
        };
        let Some([dst_start, _dst_end]) = dst.as_array() else {
            return Err(malformed("vcss", "invalid legacy destination span"));
        };
        let src_start = source_u32(src_start)?;
        let offset = source_u32(dst_start)?;
        if offset < previous || offset as usize > text_len {
            return Err(malformed(
                "vcss",
                "source location outside the compiled CSS",
            ));
        }
        let (line, column) = if line_starts.is_empty() {
            (1, src_start.saturating_add(1))
        } else {
            let idx = line_starts
                .partition_point(|&start| start <= src_start)
                .saturating_sub(1);
            let line = u32::try_from(idx).unwrap_or(u32::MAX).saturating_add(1);
            let column = src_start.saturating_sub(line_starts[idx]).saturating_add(1);
            (line, column)
        };
        output.push(SourceLocation {
            offset,
            line,
            column,
        });
        previous = offset;
    }
    Ok(output)
}

/// Parses raw Panorama CSS text into a [`Stylesheet`].
pub fn parse_css(css: &str) -> Result<Stylesheet> {
    parse_css_in(css, &mut Budget::named("vcss"))
}

/// Parses raw Panorama CSS text into a [`Stylesheet`] within `budget`.
pub fn parse_css_in(css: &str, budget: &mut Budget) -> Result<Stylesheet> {
    if css.len() > MAX_CSS_BYTES {
        return Err(malformed(
            "vcss",
            format!("CSS text {} bytes exceeds {MAX_CSS_BYTES}", css.len()),
        ));
    }
    let mut sheet = Stylesheet::default();
    let mut parser = CssParser {
        src: css,
        pos: 0,
        budget,
    };
    parser.parse_stylesheet(&mut sheet)?;
    Ok(sheet)
}

struct CssParser<'a> {
    src: &'a str,
    pos: usize,
    budget: &'a mut Budget,
}

impl<'a> CssParser<'a> {
    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<u8> {
        self.src.as_bytes().get(self.pos).copied()
    }

    fn skip_ws_and_comments(&mut self) {
        let bytes = self.src.as_bytes();
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b'/' && bytes.get(self.pos + 1) == Some(&b'*') {
                self.pos = skip_block_comment(self.src, self.pos);
            } else if b == b'/' && bytes.get(self.pos + 1) == Some(&b'/') {
                self.pos += 2;
                while self.pos < bytes.len() && bytes[self.pos] != b'\n' {
                    self.pos = advance_char(self.src, self.pos);
                }
            } else {
                break;
            }
        }
    }

    fn parse_stylesheet(&mut self, sheet: &mut Stylesheet) -> Result<()> {
        // Skip optional UTF-8 BOM.
        if self.rest().starts_with('\u{feff}') {
            self.pos += '\u{feff}'.len_utf8();
        }
        loop {
            self.skip_ws_and_comments();
            let Some(b) = self.peek() else {
                break;
            };
            if b == b';' || b == b'}' {
                self.pos += 1;
                continue;
            }
            if b == b'@' {
                self.parse_at_rule(sheet)?;
            } else {
                self.parse_rule(sheet)?;
            }
        }
        Ok(())
    }

    fn parse_at_rule(&mut self, sheet: &mut Stylesheet) -> Result<()> {
        self.pos += 1; // consume '@'
        let kw_start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        let keyword = &self.src[kw_start..self.pos];
        self.skip_ws_and_comments();
        if keyword.eq_ignore_ascii_case("define") {
            let line = self.read_until_semicolon_or_brace();
            if self.peek() == Some(b';') {
                self.pos += 1;
            }
            if let Some((name, value)) = line.split_once(':') {
                let name = name.trim();
                let value = value.trim();
                if !name.is_empty() {
                    if sheet.defines.len() >= MAX_DEFINES {
                        return Err(malformed(
                            "vcss",
                            format!("more than {MAX_DEFINES} @define entries"),
                        ));
                    }
                    self.budget.slots::<Define>(1)?;
                    sheet.defines.push(Define {
                        name: self.budget.copy(name)?,
                        value: self.budget.copy(value)?,
                    });
                }
            }
        } else if keyword.eq_ignore_ascii_case("import") {
            let line = self.read_until_semicolon_or_brace();
            if self.peek() == Some(b';') {
                self.pos += 1;
            }
            let target = unwrap_import_target(line.trim());
            if !target.is_empty() {
                if sheet.imports.len() >= MAX_IMPORTS {
                    return Err(malformed(
                        "vcss",
                        format!("more than {MAX_IMPORTS} @import directives"),
                    ));
                }
                self.budget.slots::<String>(1)?;
                sheet.imports.push(self.budget.copy(target)?);
            }
        } else if keyword.eq_ignore_ascii_case("keyframes") {
            self.parse_keyframes(sheet)?;
        } else {
            // Skip unknown at-rule safely: either up to ';' or balanced '{ ... }'.
            let _ = self.read_until_semicolon_or_brace();
            if self.peek() == Some(b';') {
                self.pos += 1;
            } else if self.peek() == Some(b'{') {
                self.skip_balanced_block();
            }
        }
        Ok(())
    }

    fn parse_keyframes(&mut self, sheet: &mut Stylesheet) -> Result<()> {
        let name_raw = self.read_until_semicolon_or_brace().trim();
        let name_str = unquote(name_raw);
        if self.peek() != Some(b'{') {
            if self.peek() == Some(b';') {
                self.pos += 1;
            }
            return Ok(());
        }
        self.pos += 1; // consume '{'
        let mut stops = Vec::new();
        loop {
            self.skip_ws_and_comments();
            match self.peek() {
                None => break,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(_) => {
                    let offset_raw = self.read_until_semicolon_or_brace().trim();
                    if self.peek() == Some(b'{') {
                        self.pos += 1;
                        let declarations = self.parse_declarations()?;
                        if !offset_raw.is_empty() && stops.len() < MAX_DECLARATIONS_PER_RULE {
                            self.budget.slots::<KeyframeStop>(1)?;
                            stops.push(KeyframeStop {
                                offset: self.budget.copy(offset_raw)?,
                                declarations,
                            });
                        }
                    } else if self.peek() == Some(b';') {
                        self.pos += 1;
                    } else if self.peek() == Some(b'}') {
                        self.pos += 1;
                        break;
                    }
                }
            }
        }
        if !name_str.is_empty() {
            if sheet.keyframes.len() >= MAX_KEYFRAMES {
                return Err(malformed(
                    "vcss",
                    format!("more than {MAX_KEYFRAMES} @keyframes blocks"),
                ));
            }
            self.budget.slots::<Keyframes>(1)?;
            sheet.keyframes.push(Keyframes {
                name: self.budget.copy(name_str)?,
                stops,
            });
        }
        Ok(())
    }

    fn parse_rule(&mut self, sheet: &mut Stylesheet) -> Result<()> {
        let header = self.read_until_semicolon_or_brace();
        match self.peek() {
            Some(b'{') => {
                self.pos += 1;
            }
            Some(b';') => {
                self.pos += 1;
                return Ok(());
            }
            _ => return Ok(()),
        }
        let declarations = self.parse_declarations()?;
        let selectors = parse_selector_list(header.trim(), self.budget)?;
        if !selectors.is_empty() {
            if sheet.rules.len() >= MAX_RULES {
                return Err(malformed(
                    "vcss",
                    format!("more than {MAX_RULES} style rules"),
                ));
            }
            self.budget.slots::<Rule>(1)?;
            sheet.rules.push(Rule {
                selectors,
                declarations,
            });
        }
        Ok(())
    }

    fn parse_declarations(&mut self) -> Result<Vec<Declaration>> {
        let mut out = Vec::new();
        loop {
            self.skip_ws_and_comments();
            match self.peek() {
                None => break,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b';') => {
                    self.pos += 1;
                    continue;
                }
                Some(_) => {
                    let raw = self.read_declaration_chunk();
                    if self.peek() == Some(b';') {
                        self.pos += 1;
                    }
                    let trimmed = raw.trim();
                    if let Some((prop, val)) = trimmed.split_once(':') {
                        let prop = prop.trim();
                        let val = strip_inline_comments(val.trim());
                        let val = val.trim();
                        if !prop.is_empty() && !val.is_empty() {
                            if out.len() >= MAX_DECLARATIONS_PER_RULE {
                                return Err(malformed(
                                    "vcss",
                                    format!(
                                        "more than {MAX_DECLARATIONS_PER_RULE} declarations in a rule"
                                    ),
                                ));
                            }
                            self.budget.slots::<Declaration>(1)?;
                            let prop_lower = prop.to_ascii_lowercase();
                            self.budget.string_of(prop_lower.len())?;
                            out.push(Declaration {
                                property: prop_lower,
                                value: self.budget.copy(val)?,
                            });
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Reads raw text up to `;`, `{`, or `}` (outside quotes and comments).
    fn read_until_semicolon_or_brace(&mut self) -> &'a str {
        let start = self.pos;
        let bytes = self.src.as_bytes();
        let mut quote = 0u8;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if quote != 0 {
                if b == b'\\' {
                    self.pos = advance_escape(self.src, self.pos);
                    continue;
                }
                if b == quote {
                    quote = 0;
                    self.pos += 1;
                } else {
                    self.pos = advance_char(self.src, self.pos);
                }
                continue;
            }
            if b == b'"' || b == b'\'' {
                quote = b;
                self.pos += 1;
            } else if b == b'/' && bytes.get(self.pos + 1) == Some(&b'*') {
                self.pos = skip_block_comment(self.src, self.pos);
            } else if b == b';' || b == b'{' || b == b'}' {
                break;
            } else {
                self.pos = advance_char(self.src, self.pos);
            }
        }
        &self.src[start..self.pos]
    }

    /// Reads one declaration up to `;` or `}` outside quotes (tolerates unmatched `(` in Valve
    /// stylesheets so a single typo never swallows subsequent declarations).
    fn read_declaration_chunk(&mut self) -> &'a str {
        let start = self.pos;
        let bytes = self.src.as_bytes();
        let mut quote = 0u8;
        while self.pos < bytes.len() {
            let b = bytes[self.pos];
            if quote != 0 {
                if b == b'\\' {
                    self.pos = advance_escape(self.src, self.pos);
                    continue;
                }
                if b == quote {
                    quote = 0;
                    self.pos += 1;
                } else {
                    self.pos = advance_char(self.src, self.pos);
                }
                continue;
            }
            if b == b'"' || b == b'\'' {
                quote = b;
                self.pos += 1;
            } else if b == b'/' && bytes.get(self.pos + 1) == Some(&b'*') {
                self.pos = skip_block_comment(self.src, self.pos);
            } else if b == b';' || b == b'}' {
                break;
            } else {
                self.pos = advance_char(self.src, self.pos);
            }
        }
        &self.src[start..self.pos]
    }

    fn skip_balanced_block(&mut self) {
        let bytes = self.src.as_bytes();
        if self.peek() != Some(b'{') {
            return;
        }
        self.pos += 1;
        let mut depth = 1usize;
        let mut quote = 0u8;
        while self.pos < bytes.len() && depth > 0 {
            let b = bytes[self.pos];
            if quote != 0 {
                if b == b'\\' {
                    self.pos = advance_escape(self.src, self.pos);
                    continue;
                }
                if b == quote {
                    quote = 0;
                    self.pos += 1;
                } else {
                    self.pos = advance_char(self.src, self.pos);
                }
                continue;
            }
            match b {
                b'"' | b'\'' => {
                    quote = b;
                    self.pos += 1;
                }
                b'{' => {
                    depth += 1;
                    self.pos += 1;
                }
                b'}' => {
                    depth -= 1;
                    self.pos += 1;
                }
                _ => {
                    self.pos = advance_char(self.src, self.pos);
                }
            }
        }
    }
}

fn strip_inline_comments(input: &str) -> String {
    if !input.contains("/*") {
        return input.to_owned();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    let mut quote = 0u8;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == b'\\' {
                let next = advance_escape(input, i);
                out.push_str(&input[i..next]);
                i = next;
                continue;
            }
            if b == quote {
                quote = 0;
                out.push(b as char);
                i += 1;
            } else {
                let next = advance_char(input, i);
                out.push_str(&input[i..next]);
                i = next;
            }
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = b;
            out.push(b as char);
            i += 1;
        } else if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(input, i);
        } else {
            let next = advance_char(input, i);
            out.push_str(&input[i..next]);
            i = next;
        }
    }
    out
}

fn unquote(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && ((bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\''))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn unwrap_import_target(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed
        .strip_prefix("url(")
        .or_else(|| trimmed.strip_prefix("URL("))
        && let Some(inner) = rest.strip_suffix(')')
    {
        return unquote(inner.trim());
    }
    unquote(trimmed)
}

fn parse_selector_list(input: &str, budget: &mut Budget) -> Result<Vec<Selector>> {
    let mut selectors = Vec::new();
    let mut start = 0usize;
    let mut paren_depth = 0usize;
    let bytes = input.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b',' if paren_depth == 0 => {
                if let Some(sel) = parse_selector(input[start..i].trim(), budget)? {
                    if selectors.len() >= MAX_SELECTORS_PER_RULE {
                        return Err(malformed(
                            "vcss",
                            format!("more than {MAX_SELECTORS_PER_RULE} selectors in a rule"),
                        ));
                    }
                    budget.slots::<Selector>(1)?;
                    selectors.push(sel);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if let Some(sel) = parse_selector(input[start..].trim(), budget)? {
        if selectors.len() >= MAX_SELECTORS_PER_RULE {
            return Err(malformed(
                "vcss",
                format!("more than {MAX_SELECTORS_PER_RULE} selectors in a rule"),
            ));
        }
        budget.slots::<Selector>(1)?;
        selectors.push(sel);
    }
    Ok(selectors)
}

fn parse_selector(input: &str, budget: &mut Budget) -> Result<Option<Selector>> {
    if input.is_empty() {
        return Ok(None);
    }
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut segments = Vec::new();
    let mut pending_combinator: Option<Combinator> = None;

    while pos < bytes.len() {
        let mut saw_ws = false;
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            saw_ws = true;
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        if bytes[pos] == b'>' {
            pending_combinator = Some(Combinator::Child);
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
        } else if saw_ws && !segments.is_empty() && pending_combinator.is_none() {
            pending_combinator = Some(Combinator::Descendant);
        }

        let (compound, next_pos) = parse_compound(input, pos, 0, budget)?;
        if next_pos == pos {
            // Unrecognized character in selector: skip one full UTF-8 char to guarantee progress.
            pos = advance_char(input, pos);
            continue;
        }
        pos = next_pos;
        if compound.is_empty() {
            continue;
        }
        if segments.len() >= MAX_SEGMENTS_PER_SELECTOR {
            return Err(malformed(
                "vcss",
                format!("selector exceeds {MAX_SEGMENTS_PER_SELECTOR} segments"),
            ));
        }
        let combinator = if segments.is_empty() {
            None
        } else {
            Some(pending_combinator.unwrap_or(Combinator::Descendant))
        };
        pending_combinator = None;
        budget.slots::<SelectorSegment>(1)?;
        segments.push(SelectorSegment {
            combinator,
            compound,
        });
    }

    if segments.is_empty() {
        Ok(None)
    } else {
        Ok(Some(Selector { segments }))
    }
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn parse_compound(
    input: &str,
    mut pos: usize,
    not_depth: usize,
    budget: &mut Budget,
) -> Result<(CompoundSelector, usize)> {
    let bytes = input.as_bytes();
    let mut compound = CompoundSelector::default();
    let mut simple_count = 0usize;

    while pos < bytes.len() {
        let b = bytes[pos];
        if b.is_ascii_whitespace() || b == b'>' || b == b',' || b == b')' {
            break;
        }
        if b == b'*' {
            pos += 1;
            continue;
        }
        if b == b'#' {
            pos += 1;
            let start = pos;
            while pos < bytes.len() && is_ident_byte(bytes[pos]) {
                pos += 1;
            }
            if pos > start {
                compound.id = Some(budget.copy(&input[start..pos])?);
            }
        } else if b == b'.' {
            pos += 1;
            let start = pos;
            while pos < bytes.len() && is_ident_byte(bytes[pos]) {
                pos += 1;
            }
            if pos > start {
                simple_count += 1;
                if simple_count > MAX_SIMPLE_SELECTORS {
                    return Err(malformed(
                        "vcss",
                        format!("compound selector exceeds {MAX_SIMPLE_SELECTORS} parts"),
                    ));
                }
                budget.slots::<String>(1)?;
                compound.classes.push(budget.copy(&input[start..pos])?);
            }
        } else if b == b':' {
            pos += 1;
            if pos < bytes.len() && bytes[pos] == b':' {
                pos += 1;
            }
            let start = pos;
            while pos < bytes.len() && is_ident_byte(bytes[pos]) {
                pos += 1;
            }
            let name = &input[start..pos];
            simple_count += 1;
            if simple_count > MAX_SIMPLE_SELECTORS {
                return Err(malformed(
                    "vcss",
                    format!("compound selector exceeds {MAX_SIMPLE_SELECTORS} parts"),
                ));
            }
            if name.eq_ignore_ascii_case("not") && bytes.get(pos) == Some(&b'(') {
                if not_depth >= MAX_NOT_DEPTH {
                    return Err(malformed(
                        "vcss",
                        format!(":not() nesting exceeds {MAX_NOT_DEPTH}"),
                    ));
                }
                pos += 1; // consume '('
                while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                    pos += 1;
                }
                let (inner, after_inner) = parse_compound(input, pos, not_depth + 1, budget)?;
                pos = after_inner;
                while pos < bytes.len() && bytes[pos] != b')' {
                    pos = advance_char(input, pos);
                }
                if bytes.get(pos) == Some(&b')') {
                    pos += 1;
                }
                budget.slots::<PseudoClass>(1)?;
                budget.slots::<CompoundSelector>(1)?;
                compound.pseudos.push(PseudoClass::Not(Box::new(inner)));
            } else {
                // Skip optional functional pseudo-class arguments, e.g. `:nth-child(2n)`.
                if bytes.get(pos) == Some(&b'(') {
                    let mut depth = 1usize;
                    pos += 1;
                    while pos < bytes.len() && depth > 0 {
                        match bytes[pos] {
                            b'(' => {
                                depth += 1;
                                pos += 1;
                            }
                            b')' => {
                                depth -= 1;
                                pos += 1;
                            }
                            _ => {
                                pos = advance_char(input, pos);
                            }
                        }
                    }
                }
                if !name.is_empty() {
                    budget.slots::<PseudoClass>(1)?;
                    compound.pseudos.push(classify_pseudo(name, budget)?);
                }
            }
        } else if is_ident_byte(b)
            && compound.tag.is_none()
            && compound.id.is_none()
            && compound.classes.is_empty()
            && compound.pseudos.is_empty()
        {
            let start = pos;
            while pos < bytes.len() && is_ident_byte(bytes[pos]) {
                pos += 1;
            }
            compound.tag = Some(budget.copy(&input[start..pos])?);
        } else {
            break;
        }
    }

    Ok((compound, pos))
}

fn classify_pseudo(name: &str, budget: &mut Budget) -> Result<PseudoClass> {
    if name.eq_ignore_ascii_case("hover") {
        Ok(PseudoClass::Hover)
    } else if name.eq_ignore_ascii_case("active") {
        Ok(PseudoClass::Active)
    } else if name.eq_ignore_ascii_case("selected") {
        Ok(PseudoClass::Selected)
    } else if name.eq_ignore_ascii_case("disabled") {
        Ok(PseudoClass::Disabled)
    } else if name.eq_ignore_ascii_case("enabled") {
        Ok(PseudoClass::Enabled)
    } else if name.eq_ignore_ascii_case("focus") {
        Ok(PseudoClass::Focus)
    } else if name.eq_ignore_ascii_case("descendantfocus") {
        Ok(PseudoClass::DescendantFocus)
    } else if name.eq_ignore_ascii_case("parentdisabled") {
        Ok(PseudoClass::ParentDisabled)
    } else {
        let lower = name.to_ascii_lowercase();
        budget.string_of(lower.len())?;
        Ok(PseudoClass::Other(lower))
    }
}

#[cfg(test)]
mod source_map_tests {
    use super::*;

    #[test]
    fn source_rows_keep_compiled_byte_offsets_and_original_line_breaks() {
        let table = |rows: Vec<Vec<i32>>| {
            Value::object([(
                "DBITSLC",
                Value::from_array(rows.into_iter().map(Value::from_array)),
            )])
        };
        let read =
            |rows: Vec<Vec<i32>>, budget: &mut Budget| source_locations(&table(rows), 8, budget);
        let rows = vec![vec![0, 4, 12], vec![8, 2, 0]];
        let mapped = read(rows.clone(), &mut Budget::default()).unwrap();
        assert_eq!(
            mapped,
            [
                SourceLocation {
                    offset: 0,
                    line: 4,
                    column: 12
                },
                SourceLocation {
                    offset: 8,
                    line: 2,
                    column: 0
                }
            ]
        );
        assert!(read(rows, &mut Budget::new(2)).is_err());
        for rows in [
            vec![vec![1, 1]],
            vec![vec![0, -1, 0]],
            vec![vec![9, 1, 0]],
            vec![vec![7, 1, 0], vec![2, 2, 0]],
        ] {
            assert!(read(rows, &mut Budget::default()).is_err());
        }
    }

    #[test]
    fn null_dbitslc_source_map_yields_empty_locations() {
        let root = Value::object([("DBITSLC", Value::Null)]);
        let mapped = source_locations(&root, 16, &mut Budget::default()).unwrap();
        assert!(mapped.is_empty());
    }

    #[test]
    fn legacy_srma_byte_ranges_map_to_line_and_column() {
        let pair = |a: [i32; 2], b: [i32; 2]| {
            Value::from_array([Value::from_array(a), Value::from_array(b)])
        };
        let root = Value::object([
            ("SourceLineByteIndexes", Value::from_array([0i32, 11, 14])),
            (
                "SourceByteRangeToDestByteRange",
                Value::from_array([pair([0, 10], [0, 10]), pair([19, 0], [11, 16])]),
            ),
        ]);
        let mapped = source_locations(&root, 20, &mut Budget::default()).unwrap();
        assert_eq!(
            mapped,
            [
                SourceLocation {
                    offset: 0,
                    line: 1,
                    column: 1,
                },
                SourceLocation {
                    offset: 11,
                    line: 3,
                    column: 6,
                },
            ]
        );
        assert!(source_locations(&root, 10, &mut Budget::default()).is_err());
        assert!(source_locations(&root, 20, &mut Budget::new(2)).is_err());
    }
}
