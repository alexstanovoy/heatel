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
const MAX_INCLUDES: usize = 1024;
/// Most snippets allowed in one layout file.
const MAX_SNIPPETS: usize = 4096;

/// A compiled Panorama layout (`.vxml_c`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Layout {
    /// Stylesheets referenced from `<styles><include .../></styles>`, in document order.
    pub styles: Vec<StyleInclude>,
    /// Scripts referenced from `<scripts><include .../></scripts>`, in document order.
    pub scripts: Vec<String>,
    /// Reusable `<snippets><snippet name="...">...</snippet></snippets>` definitions.
    pub snippets: Vec<Snippet>,
    /// Top-level panel tree, when the layout declares one.
    pub root: Option<Panel>,
}

/// A `<include src="..."/>` entry inside `<styles>`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct StyleInclude {
    /// Compiled or passthrough resource path (e.g. `panorama/styles/dashboard.vcss`).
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
    let resource = Resource::parse(bytes)?;
    layout_from_resource(&resource, budget)
}

/// Decodes the `LaCo` AST block of an already-parsed `.vxml_c` [`Resource`].
pub fn layout_from_resource(resource: &Resource<'_>, budget: &mut Budget) -> Result<Layout> {
    let doc = resource
        .kv3_in(b"LaCo", budget)
        .ok_or_else(|| malformed("vxml", "missing LaCo block"))??;
    layout_from_kv3(&doc.root, budget)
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
    for child in node_children(ast_root) {
        let Some(node_type) = child.str_field("eType") else {
            continue;
        };
        match node_type {
            "STYLES" => read_style_includes(child, &mut layout.styles, budget)?,
            "SCRIPTS" => read_script_includes(child, &mut layout.scripts, budget)?,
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

fn node_children(node: &Value) -> impl Iterator<Item = &Value> {
    let single = node.get("child").into_iter();
    let many = node.array("vecChildren").iter();
    single.chain(many)
}

fn read_include_path(node: &Value) -> Option<&str> {
    for child in node_children(node) {
        if let Some(name) = child.str_field("name")
            && !name.is_empty()
        {
            return Some(name);
        }
    }
    node.str_field("name").filter(|s| !s.is_empty())
}

fn read_style_includes(
    styles_node: &Value,
    out: &mut Vec<StyleInclude>,
    budget: &mut Budget,
) -> Result<()> {
    for child in node_children(styles_node) {
        if child.str_field("eType") != Some("INCLUDE") {
            continue;
        }
        let Some(path) = read_include_path(child) else {
            continue;
        };
        if out.len() >= MAX_INCLUDES {
            return Err(malformed(
                "vxml",
                format!("more than {MAX_INCLUDES} style includes"),
            ));
        }
        budget.slots::<StyleInclude>(1)?;
        out.push(StyleInclude {
            path: budget.copy(path)?,
        });
    }
    Ok(())
}

fn read_script_includes(
    scripts_node: &Value,
    out: &mut Vec<String>,
    budget: &mut Budget,
) -> Result<()> {
    for child in node_children(scripts_node) {
        if child.str_field("eType") != Some("INCLUDE") {
            continue;
        }
        let Some(path) = read_include_path(child) else {
            continue;
        };
        if out.len() >= MAX_INCLUDES {
            return Err(malformed(
                "vxml",
                format!("more than {MAX_INCLUDES} script includes"),
            ));
        }
        budget.slots::<String>(1)?;
        out.push(budget.copy(path)?);
    }
    Ok(())
}

fn read_snippets(
    snippets_node: &Value,
    out: &mut Vec<Snippet>,
    panel_count: &mut usize,
    budget: &mut Budget,
) -> Result<()> {
    for child in node_children(snippets_node) {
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
        let Some(panel_node) = node_children(child).find(|n| n.str_field("eType") == Some("PANEL"))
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
        id: None,
        classes: Vec::new(),
        attributes: Vec::new(),
        children: Vec::new(),
    };

    for child in node_children(node) {
        let Some(node_type) = child.str_field("eType") else {
            continue;
        };
        match node_type {
            "PANEL_ATTRIBUTE" => {
                let Some(attr_name) = child.str_field("name").filter(|s| !s.is_empty()) else {
                    continue;
                };
                let attr_val = child
                    .get("child")
                    .and_then(|v| v.str_field("name"))
                    .unwrap_or_default();
                if attr_name == "id" {
                    if !attr_val.is_empty() {
                        panel.id = Some(budget.copy(attr_val)?);
                    }
                } else if attr_name == "class" {
                    for class_name in attr_val.split_ascii_whitespace() {
                        if panel.classes.len() >= MAX_ATTRIBUTES_PER_PANEL {
                            return Err(malformed(
                                "vxml",
                                format!("panel has more than {MAX_ATTRIBUTES_PER_PANEL} classes"),
                            ));
                        }
                        budget.slots::<String>(1)?;
                        panel.classes.push(budget.copy(class_name)?);
                    }
                } else {
                    if panel.attributes.len() >= MAX_ATTRIBUTES_PER_PANEL {
                        return Err(malformed(
                            "vxml",
                            format!("panel has more than {MAX_ATTRIBUTES_PER_PANEL} attributes"),
                        ));
                    }
                    budget.slots::<Attribute>(1)?;
                    panel.attributes.push(Attribute {
                        name: budget.copy(attr_name)?,
                        value: budget.copy(attr_val)?,
                    });
                }
            }
            "PANEL" => {
                panel
                    .children
                    .push(read_panel(child, depth + 1, panel_count, budget)?);
            }
            _ => {}
        }
    }
    Ok(panel)
}
