//! Legacy VXML stores UTF-8 markup in DATA. Parse the layout vocabulary directly;
//! external entities and DTDs are outside the resource format.
use crate::{
    Budget,
    error::{Result, malformed},
};

use super::{
    Layout, MAX_ATTRIBUTES_PER_PANEL, MAX_LAYOUT_DEPTH, MAX_PANELS, Panel, Script, Snippet,
    StyleInclude, charge_entry,
    layout::{MAX_INCLUDES, MAX_SNIPPETS, set_attribute},
};

struct Element<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, String)>,
    children: Vec<Element<'a>>,
    body: String,
}

impl Element<'_> {
    fn take_attribute(&mut self, key: &str) -> Option<String> {
        let i = self.attributes.iter().position(|(name, _)| *name == key)?;
        Some(self.attributes.swap_remove(i).1)
    }

    fn include(mut self) -> Result<String> {
        let mut path = self
            .take_attribute("src")
            .filter(|s| !s.is_empty())
            .ok_or_else(|| malformed("vxml", "include missing src"))?;
        if path.starts_with("s2r://") {
            path.drain(..6);
        }
        Ok(path)
    }

    fn panel(self, budget: &mut Budget) -> Result<Panel> {
        budget.slots::<Panel>(self.children.len())?;
        let mut panel = Panel {
            kind: budget.copy(self.name)?,
            children: Vec::with_capacity(self.children.len()),
            ..Panel::default()
        };
        for (name, value) in self.attributes {
            set_attribute(&mut panel, name, value, budget)?;
        }
        for child in self.children {
            panel.children.push(child.panel(budget)?);
        }
        Ok(panel)
    }
}

struct Parser<'a, 'b> {
    rest: &'a str,
    budget: &'b mut Budget,
    nodes: usize,
}

impl<'a> Parser<'a, '_> {
    fn eat(&mut self, prefix: &str) -> bool {
        let Some(rest) = self.rest.strip_prefix(prefix) else {
            return false;
        };
        self.rest = rest;
        true
    }

    fn require(&mut self, token: &str) -> Result<()> {
        if !self.eat(token) {
            return Err(malformed("vxml", format!("expected {token}")));
        }
        Ok(())
    }

    fn until(&mut self, end: &str) -> Result<&'a str> {
        let (part, rest) = self
            .rest
            .split_once(end)
            .ok_or_else(|| malformed("vxml", "unterminated XML construct"))?;
        self.rest = rest;
        Ok(part)
    }

    fn whitespace(&mut self) {
        self.rest = self.rest.trim_start_matches(xml_space);
    }

    fn quoted(&mut self) -> Result<&'a str> {
        let quote = if self.eat("\"") {
            "\""
        } else {
            self.require("'")?;
            "'"
        };
        self.until(quote)
    }

    fn declaration_value(&mut self, name: &str) -> Result<&'a str> {
        self.require(name)?;
        self.whitespace();
        self.require("=")?;
        self.whitespace();
        self.quoted()
    }

    fn declaration(&mut self) -> Result<()> {
        if !self
            .rest
            .strip_prefix("<?xml")
            .is_some_and(|tail| tail.starts_with(xml_space))
        {
            return Ok(());
        }
        self.require("<?xml")?;
        self.whitespace();
        if self.declaration_value("version")? != "1.0" {
            return Err(malformed("vxml", "unsupported XML version"));
        }
        for field in ["encoding", "standalone"] {
            if self.rest.trim_start_matches(xml_space).starts_with(field) {
                if !self.rest.starts_with(xml_space) {
                    return Err(malformed("vxml", "missing XML declaration whitespace"));
                }
                self.whitespace();
                let value = self.declaration_value(field)?;
                let ok = match field {
                    "encoding" => value.eq_ignore_ascii_case("utf-8"),
                    _ => matches!(value, "yes" | "no"),
                };
                if !ok {
                    return Err(malformed("vxml", "invalid XML declaration value"));
                }
            }
        }
        self.whitespace();
        self.require("?>")
    }

    fn misc(&mut self) -> Result<bool> {
        if self.eat("<!--") {
            let comment = self.until("-->")?;
            if comment.ends_with('-') || comment.contains("--") {
                return Err(malformed("vxml", "invalid XML comment"));
            }
        } else if self.eat("<?") {
            let target = self.name()?;
            if target.eq_ignore_ascii_case("xml")
                || !(self.rest.starts_with(xml_space) || self.rest.starts_with("?>"))
            {
                return Err(malformed("vxml", "invalid processing instruction"));
            }
            self.until("?>")?;
        } else {
            return Ok(false);
        }
        Ok(true)
    }

    fn name(&mut self) -> Result<&'a str> {
        let len = self
            .rest
            .find(|ch: char| !xml_name_char(ch))
            .unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(len);
        if !name.starts_with(xml_name_start) {
            return Err(malformed("vxml", "invalid XML name"));
        }
        self.rest = rest;
        Ok(name)
    }

    fn attributes(&mut self) -> Result<Vec<(&'a str, String)>> {
        let mut attributes = Vec::new();
        loop {
            let before = self.rest.len();
            self.whitespace();
            if self.rest.starts_with(['/', '>']) {
                break;
            }
            if self.rest.len() == before || attributes.len() >= MAX_ATTRIBUTES_PER_PANEL {
                return Err(malformed("vxml", "invalid or excessive XML attributes"));
            }
            let name = self.name()?;
            if attributes.iter().any(|(prior, _)| *prior == name) {
                return Err(malformed("vxml", "duplicate XML attribute"));
            }
            self.whitespace();
            self.require("=")?;
            self.whitespace();
            let raw = self.quoted()?;
            if raw.contains('<') {
                return Err(malformed("vxml", "unescaped < in attribute"));
            }
            self.budget.slots::<(&str, String)>(1)?;
            attributes.push((name, unescape(raw, false, self.budget)?));
        }
        Ok(attributes)
    }

    fn element(&mut self, depth: usize) -> Result<Element<'a>> {
        if depth > MAX_LAYOUT_DEPTH || self.nodes >= MAX_PANELS {
            return Err(malformed("vxml", "too many XML elements or nesting levels"));
        }
        self.nodes += 1;
        self.budget.slots::<Element>(1)?;
        self.require("<")?;
        let name = self.name()?;
        let attributes = self.attributes()?;
        let mut element = Element {
            name,
            attributes,
            children: Vec::new(),
            body: String::new(),
        };
        if self.eat("/>") {
            return Ok(element);
        }
        self.require(">")?;
        loop {
            let script = name == "script";
            let closing_script = self
                .rest
                .strip_prefix("</script")
                .is_some_and(|tail| tail.starts_with('>') || tail.starts_with(xml_space));
            if (!script || closing_script) && self.eat("</") {
                if self.name()? != name {
                    return Err(malformed("vxml", "mismatched XML close tag"));
                }
                self.whitespace();
                self.require(">")?;
                return Ok(element);
            }
            if self.misc()? {
                continue;
            }
            if self.eat("<![CDATA[") {
                let text = self.until("]]>")?;
                if !script {
                    return Err(malformed("vxml", "CDATA outside a script"));
                }
                self.budget.bytes(text.len())?;
                element.body.push_str(text);
            } else if self.rest.starts_with('<') {
                if script {
                    // Inline Panorama <script> blocks without CDATA can contain raw `<`
                    // comparisons (such as `i < iterations`).
                    self.rest = &self.rest[1..];
                    self.budget.bytes(1)?;
                    element.body.push('<');
                } else {
                    element.children.push(self.element(depth + 1)?);
                }
            } else {
                let end = self
                    .rest
                    .find('<')
                    .ok_or_else(|| malformed("vxml", "missing XML close tag"))?;
                let (part, rest) = self.rest.split_at(end);
                self.rest = rest;
                if part.contains("]]>") {
                    return Err(malformed("vxml", "CDATA terminator in character data"));
                }
                if script {
                    let text = unescape(part, true, self.budget)?;
                    self.budget.bytes(text.len())?;
                    element.body.push_str(&text);
                } else if !part.chars().all(xml_space) {
                    return Err(malformed("vxml", "unexpected text in a layout element"));
                }
            }
        }
    }

    fn skip_prolog(&mut self) -> Result<()> {
        self.whitespace();
        while self.misc()? {
            self.whitespace();
        }
        Ok(())
    }
}

fn xml_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r')
}

fn xml_char(ch: char) -> bool {
    xml_space(ch) || ch >= ' ' && !matches!(ch, '\u{fffe}' | '\u{ffff}')
}

// XML 1.0 (fifth edition), NameStartChar and NameChar.
fn xml_name_start(ch: char) -> bool {
    matches!(ch, ':' | 'A'..='Z' | '_' | 'a'..='z' | '\u{c0}'..='\u{d6}'
        | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}' | '\u{370}'..='\u{37d}'
        | '\u{37f}'..='\u{1fff}' | '\u{200c}'..='\u{200d}' | '\u{2070}'..='\u{218f}'
        | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}'
        | '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
}

fn xml_name_char(ch: char) -> bool {
    xml_name_start(ch)
        || matches!(ch, '-' | '.' | '0'..='9' | '\u{b7}' | '\u{300}'..='\u{36f}' | '\u{203f}'..='\u{2040}')
}

fn unescape(raw: &str, script: bool, budget: &mut Budget) -> Result<String> {
    if !raw.contains('&') {
        return budget.copy(raw);
    }
    budget.string_of(raw.len())?;
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((plain, entity)) = rest.split_once('&') {
        out.push_str(plain);
        let pair = if script {
            // Raw JavaScript may contain ampersands. Stop the candidate at the first
            // non-entity character so repeated operators take linear time.
            entity
                .find(|ch: char| !ch.is_ascii_alphanumeric() && ch != '#')
                .and_then(|at| Some((&entity[..at], entity[at..].strip_prefix(';')?)))
        } else {
            entity.split_once(';')
        };
        if let Some((character, tail)) =
            pair.and_then(|(name, tail)| entity_character(name).map(|character| (character, tail)))
        {
            out.push(character);
            rest = tail;
        } else if script {
            out.push('&');
            rest = entity;
        } else if pair.is_some() {
            return Err(malformed("vxml", "invalid XML character reference"));
        } else {
            return Err(malformed("vxml", "unterminated entity"));
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn entity_character(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let code = if let Some(hex) = name.strip_prefix("#x") {
                if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                u32::from_str_radix(hex, 16).ok()?
            } else {
                let digits = name.strip_prefix('#')?;
                if !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                digits.parse::<u32>().ok()?
            };
            char::from_u32(code).filter(|&ch| xml_char(ch))
        }
    }
}

fn push<T>(out: &mut Vec<T>, value: T, max: usize, budget: &mut Budget) -> Result<()> {
    charge_entry(
        out,
        max,
        "vxml",
        format_args!("too many layout entries"),
        budget,
    )?;
    out.push(value);
    Ok(())
}

pub(super) fn layout(text: &str, budget: &mut Budget) -> Result<Layout> {
    if !text.chars().all(xml_char) {
        return Err(malformed("vxml", "invalid XML character"));
    }
    let mut parser = Parser {
        rest: text.strip_prefix('\u{feff}').unwrap_or(text),
        budget,
        nodes: 0,
    };
    parser.declaration()?;
    parser.skip_prolog()?;
    let root = parser.element(0)?;
    parser.skip_prolog()?;
    if root.name != "root" || !parser.rest.is_empty() {
        return Err(malformed("vxml", "expected one layout root"));
    }
    let mut layout = Layout::default();
    for element in root.children {
        match element.name {
            "styles" => {
                for include in element.children.into_iter().filter(|e| e.name == "include") {
                    push(
                        &mut layout.styles,
                        StyleInclude {
                            path: include.include()?,
                        },
                        MAX_INCLUDES,
                        budget,
                    )?;
                }
            }
            "scripts" => {
                for child in element.children {
                    let script = match child.name {
                        "include" => Script::Include(child.include()?),
                        "script" => Script::Inline { body: child.body },
                        _ => continue,
                    };
                    push(&mut layout.scripts, script, MAX_INCLUDES, budget)?;
                }
            }
            "script" => push(
                &mut layout.scripts,
                Script::Inline { body: element.body },
                MAX_INCLUDES,
                budget,
            )?,
            "snippets" => {
                for mut snippet in element.children.into_iter().filter(|e| e.name == "snippet") {
                    let name = snippet.take_attribute("name").unwrap_or_default();
                    if let Some(child) = snippet.children.into_iter().next() {
                        let panel = child.panel(budget)?;
                        push(
                            &mut layout.snippets,
                            Snippet { name, panel },
                            MAX_SNIPPETS,
                            budget,
                        )?;
                    }
                }
            }
            _ => layout.root = Some(element.panel(budget)?),
        }
    }
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_scripts_preserve_raw_operators_and_markup_strings() {
        let body = r#"if (i < 2 && ok) { show("<b>text</b>"); }"#;
        let source = format!("<root><scripts><script>{body}</script></scripts></root>");
        let parsed = layout(&source, &mut Budget::default()).unwrap();
        assert_eq!(parsed.scripts, [Script::Inline { body: body.into() }]);
    }

    #[test]
    fn stored_xml_preserves_panel_hierarchy_resource_schemes_and_script_bodies() {
        let text = r#"<?xml version="1.0"?><root><!-- ok -->
            <styles><include src="s2r://base.vcss"/><include src="file://plain.css"/></styles>
            <scripts><include src="s2r://menu.vjs"/><script><![CDATA[a < b && c]]></script></scripts>
            <snippets><snippet name="one"><Label class="part"/></snippet></snippets>
            <Panel id="p" class="a b"><Label text="&#x3bb; &amp; &#65;"/></Panel></root>"#;
        let parsed = layout(text, &mut Budget::default()).unwrap();
        assert_eq!(parsed.styles[0].path, "base.vcss");
        assert_eq!(parsed.styles[1].path, "file://plain.css");
        assert_eq!(
            parsed.scripts,
            [
                Script::Include("menu.vjs".into()),
                Script::Inline {
                    body: "a < b && c".into()
                }
            ]
        );
        assert_eq!(parsed.snippets[0].panel.classes, ["part"]);
        let panel = parsed.root.unwrap();
        assert_eq!(panel.id.as_deref(), Some("p"));
        assert_eq!(panel.classes, ["a", "b"]);
        assert_eq!(panel.children[0].attr("text"), Some("λ & A"));
        assert!(layout(text, &mut Budget::new(10)).is_err());

        let raw_lt =
            "<root><scripts><script>for (var i = 0; i < n; i++) {}</script></scripts></root>";
        let parsed_lt = layout(raw_lt, &mut Budget::default()).unwrap();
        assert_eq!(
            parsed_lt.scripts,
            [Script::Inline {
                body: "for (var i = 0; i < n; i++) {}".into()
            }]
        );
    }

    #[test]
    fn audit_xml_rejects_malformed_markup_and_preserves_valid_unicode_names() {
        let malformed = [
            "<root><Panel id='&#++65;'/></root>",
            "<root><Panel id='&#+65;'/></root>",
            "<root><Panel id='&#x+41;'/></root>",
            "<root><Panel id='\0'/></root>",
            "<root><!-- ending hyphen ---></root>",
            "<root><??></root>",
            "<root><?7x info?></root>",
            "<root><?XML info?></root>",
            "<root><?xml version='1.0'?></root>",
            "<root><script>a]]>b</script></root>",
            "<?xml?><root/>",
            "<root>\u{a0}</root>",
        ];
        let accepted: Vec<_> = malformed
            .into_iter()
            .filter(|text| layout(text, &mut Budget::default()).is_ok())
            .collect();
        assert!(accepted.is_empty(), "{accepted:?}");
        let legal = "<?xml version='1.0' encoding='UTF-8' standalone='yes'?><?ui foo?><root><A\u{301} text='&#x3BB;'/></root>";
        assert_eq!(
            layout(legal, &mut Budget::default())
                .unwrap()
                .root
                .unwrap()
                .kind,
            "A\u{301}"
        );
    }

    #[test]
    fn xml_rejects_truncation_invalid_entities_duplicate_attributes_and_excessive_depth() {
        let text = "<root><styles><include src='s2r://a'/></styles></root>";
        for end in 0..text.len() {
            assert!(layout(&text[..end], &mut Budget::default()).is_err());
        }
        for text in [
            "<root><P></root></P>",
            "<root><P a='&xx;'/></root>",
            "<root><P a='1' a='2'/></root>",
            "<!DOCTYPE root><root/>",
            "<root/><root/>",
        ] {
            assert!(layout(text, &mut Budget::default()).is_err(), "{text}");
        }
        let deep = format!(
            "<root>{}{}</root>",
            "<P>".repeat(MAX_LAYOUT_DEPTH + 1),
            "</P>".repeat(MAX_LAYOUT_DEPTH + 1)
        );
        assert!(layout(&deep, &mut Budget::default()).is_err());
    }
}
