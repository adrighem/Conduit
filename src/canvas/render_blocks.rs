//! Block level canvas widgets: quotes, code, chips, lists and tables.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{Box, Grid, Label, Orientation};

use super::document::{CanvasList, CanvasListItem, CanvasNode, CanvasTable, ChipKind, ListKind};
use super::render::{Flow, Renderer};
use super::render_markup::list_marker;
use crate::timeline_message_widget::new_chip_wrap_box;

/// Indent of a nested list, in pixels.
const NESTED_INDENT: i32 = 24;

impl Renderer {
    pub(super) fn quote(&self, nodes: &[CanvasNode], flow: Flow, target: &Box) {
        let quote = Box::new(Orientation::Vertical, 8);
        quote.add_css_class("blockquote");
        for node in nodes {
            self.node(node, &quote, flow);
        }
        target.append(&quote);
    }

    /// Where conversion stopped at a size cap.
    pub(super) fn truncated(&self, target: &Box) {
        let label = Label::new(Some(&gettext(
            "Canvas truncated, open in Slack for the rest",
        )));
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.add_css_class("dim-label");
        target.append(&label);
    }

    pub(super) fn code_block(&self, code: &str, target: &Box) {
        let label = Label::new(Some(code));
        label.set_wrap(true);
        label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        label.set_selectable(true);
        label.set_focus_on_click(false);
        label.set_xalign(0.0);
        label.add_css_class("monospace");
        label.add_css_class("code-block");
        target.append(&label);
    }

    /// A file or link chip. Slack sends only its text, so it is not clickable.
    pub(super) fn chip(&self, kind: ChipKind, text: &str, target: &Box) {
        let icon_name = match kind {
            ChipKind::File => "text-x-generic-symbolic",
            ChipKind::Link => "insert-link-symbolic",
        };
        let chip = Box::new(Orientation::Horizontal, 6);
        chip.add_css_class("card");
        let icon = gtk::Image::from_icon_name(icon_name);
        icon.set_margin_start(10);
        icon.set_margin_top(6);
        icon.set_margin_bottom(6);
        let label = Label::new(Some(text));
        label.set_xalign(0.0);
        label.set_margin_end(10);
        label.set_margin_top(6);
        label.set_margin_bottom(6);
        chip.append(&icon);
        chip.append(&label);
        let row = new_chip_wrap_box();
        row.append(&chip);
        target.append(&row);
    }

    pub(super) fn list(&self, list: &CanvasList, flow: Flow) -> Box {
        self.list_items(list.kind, &list.items, 0, flow)
    }

    fn list_items(
        &self,
        kind: ListKind,
        items: &[CanvasListItem],
        depth: usize,
        flow: Flow,
    ) -> Box {
        let container = Box::new(Orientation::Vertical, 4);
        if depth > 0 {
            container.set_margin_start(NESTED_INDENT);
        }
        for (index, item) in items.iter().enumerate() {
            container.append(&self.list_row(kind, item, depth, index, flow));
            if !item.children.is_empty() {
                container.append(&self.list_items(kind, &item.children, depth + 1, flow));
            }
        }
        container
    }

    fn list_row(
        &self,
        kind: ListKind,
        item: &CanvasListItem,
        depth: usize,
        index: usize,
        flow: Flow,
    ) -> Box {
        let row = Box::new(Orientation::Horizontal, 8);
        match list_marker(kind, depth, index) {
            Some(marker) => {
                let marker = Label::new(Some(&marker));
                marker.add_css_class("document");
                marker.set_valign(gtk::Align::Start);
                marker.set_xalign(1.0);
                if kind == ListKind::Numbered {
                    marker.set_width_chars(2);
                }
                row.append(&marker);
            }
            None => {
                // Read-only: a canvas is never edited here.
                let check = gtk::CheckButton::new();
                check.set_active(item.checked);
                check.set_sensitive(false);
                check.set_valign(gtk::Align::Start);
                row.append(&check);
            }
        }
        let content = self.inline_content(&item.inlines, flow);
        content.set_hexpand(true);
        row.append(&content);
        row
    }

    pub(super) fn table(&self, table: &CanvasTable, target: &Box) {
        let grid = Grid::new();
        grid.add_css_class("timeline-table");
        grid.set_halign(gtk::Align::Start);
        for (row_index, row) in table.rows.iter().enumerate() {
            for (column, cell) in row.iter().enumerate() {
                let content = Box::new(Orientation::Vertical, 4);
                content.add_css_class("timeline-table-cell");
                let flow = Flow {
                    bold: cell.header,
                    in_cell: true,
                };
                for block in &cell.blocks {
                    self.node(block, &content, flow);
                }
                grid.attach(&content, column as i32, row_index as i32, 1, 1);
            }
        }
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&grid));
        target.append(&scroller);
    }
}
