use super::{SourceKind, charge_entry, source_from_resource};
use crate::budget::Budget;
use crate::error::{Result, malformed};
use crate::kv3::Value;
use crate::resource::Resource;

/// Deepest allowed nesting of Panorama layout panels.
pub const MAX_LAYOUT_DEPTH: usize = 128;
/// Most panels allowed in one layout file.
pub const MAX_PANELS: usize = 65_536;
/// Most attributes or classes allowed on one panel.
pub const MAX_ATTRIBUTES_PER_PANEL: usize = 256;
/// Most stylesheet or script includes allowed in one layout file.
pub(super) const MAX_INCLUDES: usize = 1024;
/// Most snippets allowed in one layout file.
pub(super) const MAX_SNIPPETS: usize = 4096;

/// A compiled Panorama layout (`.vxml_c`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Layout {
    /// Stylesheets referenced from `<styles><include .../></styles>`, in document order.
    pub styles: Vec<StyleInclude>,
    /// Script includes and inline `<script>` bodies in document order.
    pub scripts: Vec<Script>,
    /// Reusable `<snippets><snippet name="...">...</snippet></snippets>` definitions.
    pub snippets: Vec<Snippet>,
    /// Top-level panel tree, when the layout declares one.
    pub root: Option<Panel>,
}

/// An included or inline layout script.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(untagged))]
pub enum Script {
    /// An include path, with the same resolution rules as [`StyleInclude::path`].
    Include(String),
    /// Code authored directly in the layout.
    Inline {
        /// The script body, including its original whitespace.
        body: String,
    },
}

/// A `<include src="..."/>` entry inside `<styles>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct StyleInclude {
    /// A compiled resource path (e.g. `panorama/styles/dashboard.vcss`) or a `file://` passthrough URI.
    pub path: String,
}

/// A named `<snippet>` template inside `<snippets>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Snippet {
    /// The snippet's `name` attribute.
    pub name: String,
    /// The snippet's root panel.
    pub panel: Panel,
}

/// One XML attribute on a [`Panel`] other than `id` and `class`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Attribute {
    /// Attribute name (e.g. `text`, `hittest`, `group`, `selected`, `style`).
    pub name: String,
    /// Attribute value string.
    pub value: String,
}

/// A panel node in a Panorama layout tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Panel {
    /// Element tag name (e.g. `Panel`, `Label`, `Button`, `RadioButton`, `DOTAScenePanel`).
    pub kind: String,
    /// The panel's `id` attribute, if present and non-empty.
    pub id: Option<String>,
    /// CSS classes split from the `class` attribute on ASCII whitespace.
    pub classes: Vec<String>,
    /// Remaining attributes in document order.
    pub attributes: Vec<Attribute>,
    /// Child panels in document order.
    pub children: Vec<Panel>,
}

impl Panel {
    /// Value of the first attribute named `name` (case-sensitive).
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attr| attr.name == name)
            .map(|attr| attr.value.as_str())
    }
}

/// Decodes a compiled `.vxml_c` file into a [`Layout`].
pub fn read_layout(bytes: &[u8]) -> Result<Layout> {
    read_layout_in(bytes, &mut Budget::named("vxml"))
}

/// Decodes a compiled `.vxml_c` file into a [`Layout`] within `budget`.
pub fn read_layout_in(bytes: &[u8], budget: &mut Budget) -> Result<Layout> {
    let resource = Resource::parse_in(bytes, budget)?;
    layout_from_resource(&resource, budget)
}

/// Decodes the `LaCo` AST or legacy XML DATA of an already-parsed `.vxml_c` [`Resource`].
pub fn layout_from_resource(resource: &Resource<'_>, budget: &mut Budget) -> Result<Layout> {
    if let Some(doc) = resource.kv3_in(b"LaCo", budget) {
        return layout_from_kv3(&doc?.root, budget);
    }
    let source = source_from_resource(resource, SourceKind::Layout, budget)?;
    super::xml::layout(source.text, budget)
}

/// Walks a decoded `LaCo` KV3 root value (`m_AST.m_pRoot`) into a [`Layout`].
pub fn layout_from_kv3(root: &Value, budget: &mut Budget) -> Result<Layout> {
    let ast_root = root
        .get("m_AST")
        .and_then(|ast| ast.get("m_pRoot"))
        .ok_or_else(|| malformed("vxml", "missing m_AST.m_pRoot"))?;
    let kind = ast_root
        .str_field("eType")
        .ok_or_else(|| malformed("vxml", "root AST node missing eType"))?;
    if kind != "ROOT" {
        return Err(malformed(
            "vxml",
            format!("expected ROOT node, got {kind:?}"),
        ));
    }

    let mut layout = Layout::default();
    let mut panel_count = 0usize;
    for child in node_children(ast_root, budget)? {
        let Some(node_type) = child.str_field("eType") else {
            continue;
        };
        match node_type {
            "STYLES" => read_style_includes(child, &mut layout.styles, budget)?,
            "SCRIPTS" => {
                for script in node_children(child, budget)? {
                    read_script(script, &mut layout.scripts, budget)?;
                }
            }
            "SCRIPT_BODY" => read_script(child, &mut layout.scripts, budget)?,
            "SNIPPETS" => read_snippets(child, &mut layout.snippets, &mut panel_count, budget)?,
            "PANEL" => {
                let panel = read_panel(child, 0, &mut panel_count, budget)?;
                layout.root = Some(panel);
            }
            _ => {}
        }
    }
    Ok(layout)
}

fn node_children<'a>(
    node: &'a Value,
    budget: &mut Budget,
) -> Result<impl Iterator<Item = &'a Value> + use<'a>> {
    let single = node.get("child").into_iter();
    let many = node.array("vecChildren");
    let count = many.len().saturating_add(single.len());
    if count > MAX_PANELS {
        return Err(malformed("vxml", "too many children in a layout node"));
    }
    budget.bytes(count)?;
    Ok(single.chain(many.iter()))
}

fn reference_value(node: &Value, budget: &mut Budget) -> Result<String> {
    let name = node.str_field("name").unwrap_or_default();
    if node.str_field("eType") == Some("REFERENCE_PASSTHROUGH") {
        budget.string_of(name.len().saturating_add(7))?;
        Ok(format!("file://{name}"))
    } else {
        budget.copy(name)
    }
}

fn read_include_path(node: &Value, budget: &mut Budget) -> Result<Option<String>> {
    node_children(node, budget)?
        .chain(std::iter::once(node))
        .find(|n| n.str_field("name").is_some_and(|s| !s.is_empty()))
        .map(|n| reference_value(n, budget))
        .transpose()
}

fn read_style_includes(
    styles_node: &Value,
    out: &mut Vec<StyleInclude>,
    budget: &mut Budget,
) -> Result<()> {
    for child in node_children(styles_node, budget)? {
        if child.str_field("eType") != Some("INCLUDE") {
            continue;
        }
        if let Some(path) = read_include_path(child, budget)? {
            charge_entry(
                out,
                MAX_INCLUDES,
                "vxml",
                format_args!("more than {MAX_INCLUDES} style includes"),
                budget,
            )?;
            out.push(StyleInclude { path });
        }
    }
    Ok(())
}

fn read_script(node: &Value, out: &mut Vec<Script>, budget: &mut Budget) -> Result<()> {
    let script = match node.str_field("eType") {
        Some("INCLUDE") => {
            let Some(path) = read_include_path(node, budget)? else {
                return Ok(());
            };
            Script::Include(path)
        }
        Some("SCRIPT_BODY") => Script::Inline {
            body: budget.copy(node.str_field("name").unwrap_or_default())?,
        },
        _ => return Ok(()),
    };
    charge_entry(
        out,
        MAX_INCLUDES,
        "vxml",
        format_args!("too many layout scripts"),
        budget,
    )?;
    out.push(script);
    Ok(())
}

fn read_snippets(
    snippets_node: &Value,
    out: &mut Vec<Snippet>,
    panel_count: &mut usize,
    budget: &mut Budget,
) -> Result<()> {
    for child in node_children(snippets_node, budget)? {
        if child.str_field("eType") != Some("SNIPPET") {
            continue;
        }
        if out.len() >= MAX_SNIPPETS {
            return Err(malformed(
                "vxml",
                format!("more than {MAX_SNIPPETS} snippets"),
            ));
        }
        let name = child.str_field("name").unwrap_or_default();
        let Some(panel_node) =
            node_children(child, budget)?.find(|n| n.str_field("eType") == Some("PANEL"))
        else {
            continue;
        };
        let panel = read_panel(panel_node, 0, panel_count, budget)?;
        budget.slots::<Snippet>(1)?;
        out.push(Snippet {
            name: budget.copy(name)?,
            panel,
        });
    }
    Ok(())
}

fn read_panel(
    node: &Value,
    depth: usize,
    panel_count: &mut usize,
    budget: &mut Budget,
) -> Result<Panel> {
    if depth > MAX_LAYOUT_DEPTH {
        return Err(malformed(
            "vxml",
            format!("panel nesting exceeds {MAX_LAYOUT_DEPTH}"),
        ));
    }
    if *panel_count >= MAX_PANELS {
        return Err(malformed("vxml", format!("more than {MAX_PANELS} panels")));
    }
    *panel_count += 1;
    budget.slots::<Panel>(1)?;

    let kind_raw = node
        .str_field("name")
        .filter(|s| !s.is_empty())
        .unwrap_or("Panel");
    let mut panel = Panel {
        kind: budget.copy(kind_raw)?,
        ..Panel::default()
    };

    for child in node_children(node, budget)? {
        match child.str_field("eType") {
            Some("PANEL_ATTRIBUTE") => {
                let Some(attr_name) = child.str_field("name").filter(|s| !s.is_empty()) else {
                    continue;
                };
                let value = child
                    .get("child")
                    .map(|n| reference_value(n, budget))
                    .transpose()?
                    .unwrap_or_default();
                set_attribute(&mut panel, attr_name, value, budget)?;
            }
            Some("PANEL") => {
                panel
                    .children
                    .push(read_panel(child, depth + 1, panel_count, budget)?);
            }
            _ => {}
        }
    }
    Ok(panel)
}

pub(super) fn set_attribute(
    panel: &mut Panel,
    name: &str,
    value: String,
    budget: &mut Budget,
) -> Result<()> {
    match name {
        "id" => {
            if !value.is_empty() {
                panel.id = Some(value);
            }
        }
        "class" => {
            for class in value.split_ascii_whitespace() {
                charge_entry(
                    &panel.classes,
                    MAX_ATTRIBUTES_PER_PANEL,
                    "vxml",
                    format_args!("too many panel classes"),
                    budget,
                )?;
                panel.classes.push(budget.copy(class)?);
            }
        }
        _ => {
            charge_entry(
                &panel.attributes,
                MAX_ATTRIBUTES_PER_PANEL,
                "vxml",
                format_args!("too many panel attributes"),
                budget,
            )?;
            panel.attributes.push(Attribute {
                name: budget.copy(name)?,
                value,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_class_limit_precedes_copying_an_extra_class() {
        let mut panel = Panel {
            classes: vec![String::new(); MAX_ATTRIBUTES_PER_PANEL],
            ..Panel::default()
        };
        let error = set_attribute(&mut panel, "class", "extra".to_owned(), &mut Budget::new(0))
            .unwrap_err();
        assert_eq!(error.to_string(), "vxml: too many panel classes");
    }
}
