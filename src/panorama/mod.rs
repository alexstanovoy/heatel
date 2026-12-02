//! Compiled Source 2 Panorama layouts, stylesheets, scripts and vector images.
//!
//! - `.vxml_c` resources store their compiled XML AST in a `LaCo` KV3 block (`m_AST.m_pRoot`).
//!   [`read_layout`] walks it or the older stored markup into typed [`Layout`] and [`Panel`] trees.
//! - `.vcss_c` resources store an image reference table followed by minified Panorama CSS in their
//!   `DATA` block. [`read_style`] extracts the image table and parses `@import`, `@define`,
//!   `@keyframes`, selectors, and declarations into a typed [`Stylesheet`].
//!
//! Every entry point accepts untrusted bytes and enforces explicit depth, count, and [`Budget`]
//! limits without panicking.

mod layout;
mod source;
mod style;
mod xml;

use crate::budget::Budget;
use crate::error::{Result, malformed};

pub(super) fn push_bounded<T>(
    out: &mut Vec<T>,
    value: T,
    max: usize,
    what: &'static str,
    reason: &str,
    budget: &mut Budget,
) -> Result<()> {
    if out.len() >= max {
        return Err(malformed(what, reason));
    }
    budget.slots::<T>(1)?;
    out.push(value);
    Ok(())
}

pub use source::{PanoramaSource, SourceKind, source_from_resource};

pub use layout::{
    Attribute, Layout, MAX_ATTRIBUTES_PER_PANEL, MAX_LAYOUT_DEPTH, MAX_PANELS, Panel, Script,
    Snippet, StyleInclude, layout_from_kv3, layout_from_resource, read_layout, read_layout_in,
};
pub use style::{
    Combinator, CompoundSelector, Declaration, Define, ImageRef, KeyframeStop, Keyframes,
    MAX_DECLARATIONS_PER_RULE, MAX_IMAGES, MAX_NOT_DEPTH, MAX_RULES, MAX_SEGMENTS_PER_SELECTOR,
    MAX_SELECTORS_PER_RULE, MAX_SIMPLE_SELECTORS, PseudoClass, Rule, Selector, SelectorSegment,
    SourceLocation, Stylesheet, parse_css, parse_css_in, read_style, read_style_in,
    style_from_resource,
};
