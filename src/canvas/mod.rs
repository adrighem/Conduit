//! Read-only Slack canvas model and conversion.
//!
//! Slack serves a canvas as Quip flavoured HTML. [`convert::convert`] turns
//! that HTML into a [`CanvasDocument`], a small page model (headings, nested
//! task lists, tables, images) that `render` turns into native widgets on the
//! GTK thread. Everything except `render*` is pure and GTK free, so it can run
//! on the runtime worker. Documents are never persisted, hence no serde
//! derives.

// Removed when the canvas view is wired in: nothing outside the tests calls
// this module yet.
#![cfg_attr(not(test), allow(dead_code))]

mod cache;
mod convert;
mod document;
mod error;
mod html;
mod inline;
mod render;
mod render_blocks;
mod render_markup;

#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod html_tests;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub(crate) use cache::{
    system_clock, CanvasCache, CanvasClock, CanvasPlan, CanvasSnapshot, CANVAS_CACHE_CAPACITY,
    CANVAS_REVALIDATE_AFTER,
};
#[allow(unused_imports)]
pub(crate) use convert::convert;
#[allow(unused_imports)]
pub(crate) use document::{
    CanvasDocument, CanvasImage, CanvasInline, CanvasList, CanvasListItem, CanvasNode, CanvasTable,
    CanvasTableCell, ChipKind, InlineStyle, ListKind,
};
#[allow(unused_imports)]
pub use error::CanvasError;
#[allow(unused_imports)]
pub(crate) use render::{render_document, CanvasRender, LinkHandler};
