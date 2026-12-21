//! Native widgets for a [`CanvasDocument`].
//!
//! [`render_document`] is a pure function of the document: it builds a
//! widget tree and returns it with the image slots it created. It never
//! fetches or opens anything. Links go to the caller's handler, and images
//! wait as placeholders until the caller hands each key's texture to
//! [`CanvasRender::set_texture`].

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{glib, pango, Box, Label, Orientation, Separator, Widget};

use super::document::{CanvasDocument, CanvasImage, CanvasInline, CanvasNode};
use super::render_markup::{heading_class, inlines_to_pango, is_blank, split_at_images, Segment};
use crate::timeline_media::fit_image_size;
use crate::timeline_message_widget::{new_chip_wrap_box, register_timeline_css};

/// Called with the target of every clicked canvas link. The renderer opens
/// nothing itself; the caller routes Slack links and external URIs.
pub(crate) type LinkHandler = Rc<dyn Fn(&str)>;

/// Side of an inline image such as a custom emoji, as in a message.
const INLINE_IMAGE_SIZE: i32 = 20;
const BLANK_LINE_HEIGHT: i32 = 8;

/// A rendered canvas: the widget tree and the image slots inside it.
pub(crate) struct CanvasRender {
    root: Box,
    slots: Vec<ImageSlot>,
}

impl CanvasRender {
    /// The widget tree to place in the canvas view.
    pub(crate) fn root(&self) -> &Box {
        &self.root
    }

    /// Every distinct image source in reading order: the keys the caller
    /// should request as assets.
    pub(crate) fn image_keys(&self) -> Vec<String> {
        let mut seen: HashSet<&str> = HashSet::new();
        self.slots
            .iter()
            .filter(|slot| seen.insert(slot.key.as_str()))
            .map(|slot| slot.key.clone())
            .collect()
    }

    /// Shows `texture` in every slot waiting for `key`; returns how many.
    pub(crate) fn set_texture(&self, key: &str, texture: &gtk::gdk::Texture) -> usize {
        self.for_key(key, |slot| slot.set_texture(texture))
    }

    /// Marks every slot waiting for `key` as failed; returns how many.
    pub(crate) fn mark_failed(&self, key: &str) -> usize {
        self.for_key(key, ImageSlot::mark_failed)
    }

    fn for_key(&self, key: &str, apply: impl Fn(&ImageSlot)) -> usize {
        let mut count = 0;
        for slot in self.slots.iter().filter(|slot| slot.key == key) {
            apply(slot);
            count += 1;
        }
        count
    }
}

/// Builds the widgets of `document`. `on_link` receives clicked link targets.
pub(crate) fn render_document(document: &CanvasDocument, on_link: LinkHandler) -> CanvasRender {
    register_timeline_css();
    let renderer = Renderer {
        on_link,
        slots: RefCell::default(),
    };
    let root = Box::new(Orientation::Vertical, 8);
    for node in &document.nodes {
        renderer.node(node, &root, Flow::default());
    }
    CanvasRender {
        root,
        slots: renderer.slots.into_inner(),
    }
}

/// How the surroundings change a block's look.
#[derive(Clone, Copy, Default)]
pub(super) struct Flow {
    /// Table header cells read bold.
    pub(super) bold: bool,
    /// Table cell text wraps at a readable width instead of growing the table.
    pub(super) in_cell: bool,
}

/// Maximum label width inside a table cell, in characters.
const CELL_MAX_WIDTH_CHARS: i32 = 40;

pub(super) struct Renderer {
    on_link: LinkHandler,
    pub(super) slots: RefCell<Vec<ImageSlot>>,
}

impl Renderer {
    pub(super) fn node(&self, node: &CanvasNode, target: &Box, flow: Flow) {
        match node {
            CanvasNode::Heading {
                level,
                inlines,
                placeholder,
            } => self.heading(*level, inlines, *placeholder, flow, target),
            CanvasNode::Paragraph {
                inlines,
                placeholder,
            } => self.paragraph(inlines, *placeholder, flow, target),
            CanvasNode::BlankLine => {
                let spacer = Box::new(Orientation::Vertical, 0);
                spacer.set_height_request(BLANK_LINE_HEIGHT);
                target.append(&spacer);
            }
            CanvasNode::Divider => {
                let rule = Separator::new(Orientation::Horizontal);
                rule.set_margin_top(4);
                rule.set_margin_bottom(4);
                target.append(&rule);
            }
            CanvasNode::Quote(nodes) => self.quote(nodes, flow, target),
            CanvasNode::CodeBlock(code) => self.code_block(code, target),
            CanvasNode::Chip { kind, text } => self.chip(*kind, text, target),
            CanvasNode::List(list) => target.append(&self.list(list, flow)),
            CanvasNode::Image(image) => self.block_image(image, target),
            CanvasNode::Table(table) => self.table(table, target),
            CanvasNode::Truncated => self.truncated(target),
        }
    }

    fn heading(
        &self,
        level: u8,
        inlines: &[CanvasInline],
        placeholder: bool,
        flow: Flow,
        target: &Box,
    ) {
        let label = self.label(&inlines_to_pango(inlines, flow.bold), flow);
        label.add_css_class(heading_class(level));
        if placeholder {
            label.add_css_class("dim-label");
        }
        target.append(&label);
    }

    fn paragraph(&self, inlines: &[CanvasInline], placeholder: bool, flow: Flow, target: &Box) {
        if is_blank(inlines) {
            return;
        }
        let content = self.inline_content(inlines, flow);
        if placeholder {
            content.add_css_class("dim-label");
        }
        target.append(&content);
    }

    /// `inlines` as one label, or as a wrapping row of labels and image slots
    /// when the text holds inline images (a label cannot host a picture).
    pub(super) fn inline_content(&self, inlines: &[CanvasInline], flow: Flow) -> Widget {
        let segments = split_at_images(inlines);
        if !segments
            .iter()
            .any(|segment| matches!(segment, Segment::Image { .. }))
        {
            return self
                .label(&inlines_to_pango(inlines, flow.bold), flow)
                .upcast();
        }
        let row = new_chip_wrap_box();
        for segment in segments {
            match segment {
                Segment::Text(runs) => {
                    row.append(&self.label(&inlines_to_pango(runs, flow.bold), flow));
                }
                Segment::Image { src, alt } => row.append(&self.inline_image(src, alt)),
            }
        }
        row.upcast()
    }

    /// A selectable, wrapping label whose links go to the caller.
    pub(super) fn label(&self, markup: &str, flow: Flow) -> Label {
        let label = Label::new(None);
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_selectable(true);
        label.set_focus_on_click(false);
        label.set_xalign(0.0);
        // libadwaita's document font (family, size, line height).
        label.add_css_class("document");
        if flow.in_cell {
            label.set_max_width_chars(CELL_MAX_WIDTH_CHARS);
        }
        label.set_markup(markup);
        let on_link = self.on_link.clone();
        label.connect_activate_link(move |_, uri| {
            on_link(uri);
            glib::Propagation::Stop
        });
        label
    }

    fn block_image(&self, image: &CanvasImage, target: &Box) {
        let declared = image.width.zip(image.height);
        let (width, height) = declared
            .map(|(width, height)| fit_image_size(width, height))
            .unwrap_or_else(|| fit_image_size(0, 0));
        let picture = gtk::Picture::new();
        picture.set_can_shrink(true);
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_halign(gtk::Align::Start);
        picture.set_size_request(width, height);
        picture.add_css_class("timeline-media-placeholder");
        let icon = gtk::Image::from_icon_name("image-x-generic-symbolic");
        icon.set_pixel_size(32);
        icon.add_css_class("dim-label");
        icon.set_can_target(false);
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&picture));
        overlay.add_overlay(&icon);
        // The clamp keeps oversized assets at the fitted width; the picture's
        // height-for-width then follows its aspect ratio.
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(width);
        clamp.set_tightening_threshold(width);
        clamp.set_halign(gtk::Align::Start);
        clamp.set_child(Some(&overlay));
        if !image.caption.is_empty() {
            clamp.set_tooltip_text(Some(&image.caption));
        }
        self.slots.borrow_mut().push(ImageSlot {
            key: image.src.clone(),
            widget: SlotWidget::Block {
                picture,
                clamp: clamp.clone(),
                icon,
                size_known: declared.is_some(),
            },
        });

        let block = Box::new(Orientation::Vertical, 4);
        block.set_halign(gtk::Align::Start);
        block.append(&clamp);
        if !image.caption.is_empty() {
            let caption = Label::new(Some(&image.caption));
            caption.set_wrap(true);
            caption.set_xalign(0.0);
            caption.add_css_class("caption");
            caption.add_css_class("dim-label");
            block.append(&caption);
        }
        target.append(&block);
    }

    fn inline_image(&self, src: &str, alt: &str) -> gtk::Image {
        let image = gtk::Image::from_icon_name("image-x-generic-symbolic");
        image.set_pixel_size(INLINE_IMAGE_SIZE);
        image.set_valign(gtk::Align::Center);
        image.add_css_class("dim-label");
        if !alt.is_empty() {
            image.set_tooltip_text(Some(alt));
        }
        self.slots.borrow_mut().push(ImageSlot {
            key: src.to_string(),
            widget: SlotWidget::Inline(image.clone()),
        });
        image
    }
}

/// One image in the tree, waiting for its texture.
pub(super) struct ImageSlot {
    key: String,
    widget: SlotWidget,
}

enum SlotWidget {
    Block {
        picture: gtk::Picture,
        clamp: adw::Clamp,
        icon: gtk::Image,
        /// Slack declared a size; otherwise the texture decides.
        size_known: bool,
    },
    Inline(gtk::Image),
}

impl ImageSlot {
    fn set_texture(&self, texture: &gtk::gdk::Texture) {
        match &self.widget {
            SlotWidget::Block {
                picture,
                clamp,
                icon,
                size_known,
            } => {
                picture.set_paintable(Some(texture));
                picture.set_size_request(-1, -1);
                picture.remove_css_class("timeline-media-placeholder");
                picture.add_css_class("timeline-media-image");
                picture.set_overflow(gtk::Overflow::Hidden);
                icon.set_visible(false);
                if !size_known {
                    let (width, _) = fit_image_size(
                        u32::try_from(texture.width()).unwrap_or(0),
                        u32::try_from(texture.height()).unwrap_or(0),
                    );
                    clamp.set_maximum_size(width);
                    clamp.set_tightening_threshold(width);
                }
            }
            SlotWidget::Inline(image) => {
                image.set_paintable(Some(texture));
                image.set_pixel_size(INLINE_IMAGE_SIZE);
                image.remove_css_class("dim-label");
            }
        }
    }

    fn mark_failed(&self) {
        match &self.widget {
            SlotWidget::Block { icon, .. } => icon.set_icon_name(Some("image-missing-symbolic")),
            SlotWidget::Inline(image) => image.set_icon_name(Some("image-missing-symbolic")),
        }
    }
}
