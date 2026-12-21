//! Read-only Slack canvas model and conversion.
//!
//! Slack serves a canvas as Quip flavoured HTML. [`convert::convert`] turns
//! that HTML into a [`CanvasDocument`], a small page model (headings, nested
//! task lists, tables, images) that `render` turns into native widgets on the
//! GTK thread. Everything except `render*` and `view` is pure and GTK free, so
//! it can run on the runtime worker. Documents are never persisted, hence no
//! serde derives.

mod cache;
mod convert;
mod document;
mod error;
mod html;
mod inline;
mod render;
mod render_blocks;
mod render_markup;
mod view;

#[cfg(test)]
mod cache_tests;
#[cfg(test)]
mod html_tests;
#[cfg(test)]
mod render_tests;
#[cfg(test)]
mod tests;

pub(crate) use cache::{
    system_clock, CanvasCache, CanvasClock, CanvasPlan, CanvasSnapshot, CANVAS_CACHE_CAPACITY,
    CANVAS_RECHECK_AFTER, CANVAS_TITLE_BATCH,
};
pub(crate) use convert::convert;
pub(crate) use document::CanvasDocument;
pub(crate) use error::CanvasError;
pub(crate) use render::LinkHandler;
pub(crate) use view::{CanvasCallbacks, CanvasHeader, CanvasView, CanvasWidgets};
