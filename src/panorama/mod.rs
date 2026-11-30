//! Compiled Source 2 Panorama UI layouts (`.vxml_c`) and stylesheets (`.vcss_c`).
//!
//! - `.vxml_c` resources store their compiled XML AST in a `LaCo` KV3 block (`m_AST.m_pRoot`).
//!   [`read_layout`] walks it into typed [`Layout`] and [`Panel`] trees.
//! - `.vcss_c` resources store an image reference table followed by minified Panorama CSS in their
//!   `DATA` block. [`read_style`] extracts the image table and parses `@import`, `@define`,
//!   `@keyframes`, selectors, and declarations into a typed [`Stylesheet`].
//!
//! Every entry point accepts untrusted bytes and enforces explicit depth, count, and [`Budget`]
//! limits without panicking.

mod layout;
mod style;

pub use layout::{
    Attribute, Layout, Panel, Snippet, StyleInclude, layout_from_kv3, layout_from_resource,
    read_layout, read_layout_in,
};
pub use style::{
    Combinator, CompoundSelector, Declaration, Define, ImageRef, KeyframeStop, Keyframes,
    PseudoClass, Rule, Selector, SelectorSegment, Stylesheet, parse_css, parse_css_in, read_style,
    read_style_in, style_from_resource,
};
