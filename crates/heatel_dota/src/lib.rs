//! Dota 2 file parsers built on top of [`heatel`].
//!
//! `heatel` reads generic Valve Source 2 containers and compiled assets; `heatel_dota` interprets
//! Dota 2-specific schemas, scripts, entity keys, shader conventions, navigation grids, and raw
//! tooltip files without embedding runtime gameplay or UI evaluation formulas.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

pub mod anim;
pub mod gridnav;
pub mod items_game;
#[cfg(any(unix, windows))]
pub mod locate;
pub mod material;
pub mod portraits;
pub mod scripts;
pub mod shops;
pub mod sound;
pub mod tooltips;
pub mod world;

#[cfg(any(unix, windows))]
pub use locate::find_game_dir;
