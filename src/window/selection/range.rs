//! Selection spanning independent read-only widgets in one timeline.
//! GTK owns PRIMARY per widget, so use display-only highlighting and copy
//! the combined range once, rather than selecting each label in turn.
use super::*;
use gtk::pango;
use std::collections::BTreeMap;

const TAG: &str = "conduit-drag-highlight";

// Slack timestamps identify rows even when the list recycles its widgets.
// The ordinal distinguishes paragraphs and code blocks within one bubble.
type Key = (String, usize);

struct Block {
    widget: glib::WeakRef<gtk::Widget>,
    text: String,
    attrs: Option<pango::AttrList>,
    marked: Option<(usize, usize)>,
}

fn byte_at(text: &str, chars: usize) -> usize {
    text.char_indices()
        .nth(chars)
        .map_or(text.len(), |(i, _)| i)
}

impl Block {
    fn new(widget: &gtk::Widget) -> Self {
        let (text, attrs) = if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            (label.text().to_string(), label.attributes())
        } else {
            let buffer = widget.downcast_ref::<gtk::TextView>().unwrap().buffer();
            let (a, b) = buffer.bounds();
            (buffer.slice(&a, &b, false).to_string(), None)
        };
        Self {
            widget: widget.downgrade(),
            text,
            attrs,
            marked: None,
        }
    }

    fn mark(&mut self, range: Option<(usize, usize)>) {
        if self.marked == range {
            return;
        }
        self.marked = range;
        let Some(widget) = self.widget.upgrade() else {
            return;
        };
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            if let Some((a, b)) = range {
                let attrs = self
                    .attrs
                    .as_ref()
                    .and_then(|v| v.copy())
                    .unwrap_or_default();
                let mut color = pango::AttrColor::new_background(0x5555, 0x4444, 0xbbbb);
                color.set_start_index(a as u32);
                color.set_end_index(b as u32);
                attrs.insert(color);
                let mut ink = pango::AttrColor::new_foreground(65535, 65535, 65535);
                ink.set_start_index(a as u32);
                ink.set_end_index(b as u32);
                attrs.insert(ink);
                label.set_attributes(Some(&attrs));
            } else {
                label.set_attributes(self.attrs.as_ref());
            }
        } else if let Some(view) = widget.downcast_ref::<gtk::TextView>() {
            let buf = view.buffer();
            if buf.tag_table().lookup(TAG).is_none() {
                buf.create_tag(
                    Some(TAG),
                    &[("background", &"#5544bb"), ("foreground", &"white")],
                );
            }
            let (start, end) = buf.bounds();
            buf.remove_tag_by_name(TAG, &start, &end);
            if let Some((a, b)) = range {
                let at = |i| buf.iter_at_offset(self.text[..i].chars().count() as i32);
                buf.apply_tag_by_name(TAG, &at(a), &at(b));
            }
        }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        self.mark(None);
    }
}

fn offset(widget: &gtk::Widget, text: &str, x: i32, y: i32) -> usize {
    if y < 0 {
        return 0;
    }
    if y >= widget.height() {
        return text.len();
    }
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        let (dx, dy) = label.layout_offsets();
        let (_, i, trail) = label
            .layout()
            .xy_to_index((x - dx) * pango::SCALE, (y - dy) * pango::SCALE);
        let i = (i.max(0) as usize).min(text.len());
        return i + byte_at(&text[i..], trail.max(0) as usize);
    }
    let view = widget.downcast_ref::<gtk::TextView>().unwrap();
    let (x, y) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x, y);
    view.iter_at_position(x, y).map_or_else(
        || if x <= 0 { 0 } else { text.len() },
        |(iter, trail)| byte_at(text, (iter.offset() + trail) as usize),
    )
}

fn ancestor(widget: &gtk::Widget, class: &str) -> Option<gtk::Widget> {
    std::iter::successors(Some(widget.clone()), |w| w.parent()).find(|w| w.has_css_class(class))
}

fn visit(widget: &gtk::Widget, inside: bool, f: &mut impl FnMut(&gtk::Widget)) {
    if !widget.is_mapped()
        || widget.is::<gtk::Button>()
        || widget.is::<gtk::MenuButton>()
        || widget.is::<gtk::Popover>()
        || widget.has_css_class("reaction-row")
    {
        return;
    }
    let inside = inside || widget.has_css_class("chat-bubble");
    if inside && (widget.is::<gtk::Label>() || widget.is::<gtk::TextView>()) {
        if source(widget.clone()).is_some() {
            f(widget);
        }
        return;
    }
    let mut child = widget.first_child();
    while let Some(w) = child {
        child = w.next_sibling();
        visit(&w, inside, f);
    }
}

pub(super) struct Range {
    list: glib::WeakRef<gtk::Widget>,
    origin: glib::WeakRef<gtk::Widget>,
    start: (f64, f64),
    anchor: Option<(Key, usize)>,
    blocks: BTreeMap<Key, Block>,
    pub(super) dragging: bool,
    pub(super) active: bool,
}

impl Range {
    pub(super) fn begin(widget: &gtk::Widget, start: (f64, f64)) -> Option<Self> {
        ancestor(widget, "chat-bubble")?;
        let list = ancestor(widget, "conduit-timeline")?;
        Some(Self {
            list: list.downgrade(),
            origin: widget.downgrade(),
            start,
            anchor: None,
            blocks: BTreeMap::new(),
            dragging: true,
            active: false,
        })
    }

    pub(super) fn update(&mut self, window: &ConduitWindow, (x, y): (f64, f64)) {
        let Some(list) = self.list.upgrade().filter(|l| l.is_mapped()) else {
            return;
        };
        if self.anchor.is_none() {
            let Some(origin) = self.origin.upgrade() else {
                return;
            };
            if origin
                .compute_bounds(window)
                .is_some_and(|r| y >= r.y() as f64 && y < (r.y() + r.height()) as f64)
            {
                return;
            }
        }
        let mut closest = None;
        let mut distance = f64::INFINITY;
        let mut ordinals = std::collections::HashMap::new();
        visit(&list, false, &mut |w| {
            let Some(r) = w.compute_bounds(window) else {
                return;
            };
            let Some(row) = ancestor(w, "timeline-message-columns").and_then(|c| c.parent()) else {
                return;
            };
            let ts = row.widget_name().to_string();
            let ordinal = ordinals.entry(ts.clone()).or_insert(0usize);
            let key = (ts, *ordinal);
            *ordinal += 1;
            let block = self
                .blocks
                .entry(key.clone())
                .or_insert_with(|| Block::new(w));
            if block.widget.upgrade().as_ref() != Some(w) {
                *block = Block::new(w);
            }
            let at = |(px, py): (f64, f64)| {
                offset(
                    w,
                    &block.text,
                    (px - r.x() as f64).floor() as i32,
                    (py - r.y() as f64).floor() as i32,
                )
            };
            if self.anchor.is_none() && self.origin.upgrade().as_ref() == Some(w) {
                self.anchor = Some((key.clone(), at(self.start)));
            }
            let dy = y - r.y() as f64;
            let d = (-dy).max(dy - r.height() as f64).max(0.);
            if d < distance {
                distance = d;
                closest = Some((key, at((x, y))));
            }
        });
        let (Some(anchor), Some(end)) = (&self.anchor, closest) else {
            return;
        };
        let (lo, hi) = if anchor < &end {
            (anchor, &end)
        } else {
            (&end, anchor)
        };
        self.active = lo.0 != hi.0;
        for (key, block) in &mut self.blocks {
            let a = if key == &lo.0 { lo.1 } else { 0 };
            let b = if key == &hi.0 { hi.1 } else { block.text.len() };
            let selected = self.active
                && key >= &lo.0
                && key <= &hi.0
                && a < b
                && block.text.get(a..b).is_some();
            block.mark(selected.then_some((a, b)));
        }
        if self.active {
            self.clear_native();
        }
    }

    pub(super) fn edge_scroll(
        &self,
        window: &ConduitWindow,
        y: f64,
    ) -> Option<(gtk::Adjustment, f64)> {
        let list = self.list.upgrade()?;
        let scroller = list
            .ancestor(gtk::ScrolledWindow::static_type())?
            .downcast::<gtk::ScrolledWindow>()
            .ok()?;
        let r = scroller.compute_bounds(window)?;
        let top = r.y() as f64;
        let bottom = top + r.height() as f64;
        let step = if y < top + 16. {
            -12.
        } else if y > bottom - 16. {
            12.
        } else {
            return None;
        };
        Some((scroller.vadjustment(), step))
    }

    pub(super) fn clear_native(&self) {
        if let Some(w) = self.origin.upgrade() {
            if let Some(l) = w.downcast_ref::<gtk::Label>() {
                if l.selection_bounds().is_some() {
                    l.select_region(0, 0);
                }
            } else if let Some(v) = w.downcast_ref::<gtk::TextView>() {
                let b = v.buffer();
                if b.has_selection() {
                    b.place_cursor(&b.start_iter());
                }
            }
        }
    }

    pub(super) fn copy(&self, window: &ConduitWindow) -> bool {
        if !self.active || !self.list.upgrade().is_some_and(|w| w.is_mapped()) {
            return false;
        }
        let text = self
            .blocks
            .values()
            .filter_map(|block| {
                let (a, b) = block.marked?;
                block.text.get(a..b)
            })
            .collect::<Vec<_>>()
            .join("\n")
            .replace('\u{fffc}', "");
        if text.is_empty() {
            return false;
        }
        window.clipboard().set_text(&text);
        true
    }
}
