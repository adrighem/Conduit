//! Native GTK rendering of a [`MessageDocument`], the canonical message
//! content.
//!
//! Cached messages keep only the document (raw blocks and attachments are
//! discarded on save), so this is the single content path for the native
//! timeline; top-level files and reactions are rendered by the caller.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{glib, pango, Box, Button, CssProvider, Grid, Label, Orientation, Separator, Widget};

use crate::message_markup::MessageRenderContext;
use crate::rich_message::{
    MessageAccessory, MessageAttachment, MessageContextElement, MessageControl, MessageDocument,
    MessageField, MessageImage, MessageLinkedText, MessageNode, MessageQuote, RichInline,
    RichInlineStyle, RichTextNode,
};
use crate::timeline_media::{context_icon, fetchable_url, image_block, MediaSources};
use crate::timeline_message_widget::{
    cached_field_widget, cached_mrkdwn_widget, new_chip_wrap_box, register_timeline_css,
    render_text_content, MarkupStyle,
};

const ACCESSORY_IMAGE_SIZE: i32 = 72;
const QUOTE_AVATAR_SIZE: i32 = 20;

thread_local! {
    // Attachment accent colors already registered as CSS classes; GTK has no
    // inline styles, so each distinct normalized color gets one rule.
    static ACCENT_CLASSES: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
}

pub fn clear_document_accent_cache() {
    ACCENT_CLASSES.with(|seen| seen.borrow_mut().clear());
}

/// True when the document carries the message body itself. Attachments and
/// quote unfurls alone do not: Slack then shows `text` above them, while
/// block-based messages treat `text` as a notification fallback only.
pub(crate) fn document_replaces_text(document: &MessageDocument) -> bool {
    document
        .nodes()
        .iter()
        .any(|node| !matches!(node, MessageNode::Attachment(_) | MessageNode::Quote(_)))
}

pub(crate) fn table_widget(
    rows: &[Vec<String>],
    context: &MessageRenderContext,
    on_action: Option<&crate::timeline_message_widget::ActionHandler>,
) -> gtk::ScrolledWindow {
    register_timeline_css();
    let grid = Grid::new();
    grid.add_css_class("timeline-table");
    grid.set_halign(gtk::Align::Start);
    for (row_index, row) in rows.iter().enumerate() {
        for (column, cell) in row.iter().enumerate() {
            let text = if row_index == 0 && !cell.trim().is_empty() {
                format!("*{}*", cell.trim())
            } else {
                cell.clone()
            };
            let widget = cached_mrkdwn_widget(&text, MarkupStyle::Plain, context, on_action);
            widget.add_css_class("timeline-table-cell");
            // Wrapping cells make the grid's height depend on its width,
            // and the row then keeps height measured at a narrower width.
            // Cells stay on one line and the scroller absorbs overflow.
            if let Some(label) = widget.downcast_ref::<Label>() {
                label.set_wrap(false);
            } else if let Some(view) = widget.downcast_ref::<gtk::TextView>() {
                view.set_wrap_mode(gtk::WrapMode::None);
            }
            widget.set_valign(gtk::Align::Center);
            grid.attach(&widget, column as i32, row_index as i32, 1, 1);
        }
    }
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    scroller.set_propagate_natural_height(true);
    scroller.set_propagate_natural_width(true);
    scroller.set_child(Some(&grid));
    scroller
}

pub(crate) struct DocumentRenderer<'a> {
    context: &'a MessageRenderContext,
    sources: MediaSources<'a>,
    ts: &'a str,
    on_action: Option<&'a crate::timeline_message_widget::ActionHandler>,
    on_open_media: Option<&'a crate::timeline_message_widget::OpenMediaCallback>,
    next_media_slot: Cell<usize>,
}

impl<'a> DocumentRenderer<'a> {
    pub(crate) fn new(
        context: &'a MessageRenderContext,
        sources: MediaSources<'a>,
        ts: &'a str,
        on_action: Option<&'a crate::timeline_message_widget::ActionHandler>,
    ) -> Self {
        Self {
            context,
            sources,
            ts,
            on_action,
            on_open_media: None,
            next_media_slot: Cell::new(0),
        }
    }

    pub(crate) fn with_open_media(
        mut self,
        on_open_media: Option<&'a crate::timeline_message_widget::OpenMediaCallback>,
    ) -> Self {
        self.on_open_media = on_open_media;
        self
    }

    fn take_media_slot(&self) -> usize {
        let slot = self.next_media_slot.get();
        self.next_media_slot.set(slot + 1);
        slot
    }

    pub(crate) fn render(&self, nodes: &[MessageNode], target: &Box) {
        for node in nodes {
            self.render_node(node, target);
        }
    }

    fn render_node(&self, node: &MessageNode, target: &Box) {
        match node {
            MessageNode::Text(text) => {
                render_text_content(text, target, self.context, self.on_action)
            }
            MessageNode::Header(text) => target.append(&markup_label(&format!(
                "<span size=\"larger\" weight=\"bold\">{}</span>",
                glib::markup_escape_text(text)
            ))),
            MessageNode::Section {
                text,
                fields,
                accessory,
            } => self.render_section(text.as_deref(), fields, accessory.as_ref(), target),
            MessageNode::Context(elements) => target.append(&self.context_row(elements)),
            MessageNode::Divider => target.append(&Separator::new(Orientation::Horizontal)),
            MessageNode::Table(rows) => {
                target.append(&table_widget(rows, self.context, self.on_action))
            }
            MessageNode::Image(image) => target.append(&self.image(image)),
            MessageNode::Control(control) => {
                target.append(&self.controls_row(std::slice::from_ref(control)))
            }
            MessageNode::Actions(controls) => target.append(&self.controls_row(controls)),
            MessageNode::RichText(nodes) => {
                for node in nodes {
                    self.render_rich_text(node, target);
                }
            }
            MessageNode::Attachment(attachment) => self.render_attachment(attachment, target),
            MessageNode::Quote(quote) => target.append(&self.quote(quote)),
            MessageNode::Unsupported { fallback, .. } => {
                if let Some(fallback) = fallback.as_deref().filter(|text| !text.trim().is_empty()) {
                    let label = Label::new(Some(fallback));
                    label.add_css_class("dim-label");
                    label.set_wrap(true);
                    label.set_xalign(0.0);
                    target.append(&label);
                }
            }
        }
    }

    fn image(&self, image: &MessageImage) -> Widget {
        let slot = self.take_media_slot();
        image_block(image, &self.sources, self.ts, &format!("document:{slot}"))
    }

    fn mrkdwn_widget(&self, text: &str) -> Widget {
        cached_mrkdwn_widget(text, MarkupStyle::Plain, self.context, self.on_action)
    }

    fn render_section(
        &self,
        text: Option<&str>,
        fields: &[String],
        accessory: Option<&MessageAccessory>,
        target: &Box,
    ) {
        let row = Box::new(Orientation::Horizontal, 12);
        let body = Box::new(Orientation::Vertical, 4);
        body.set_hexpand(true);
        if let Some(text) = text.filter(|text| !text.trim().is_empty()) {
            render_text_content(text, &body, self.context, self.on_action);
        }
        if !fields.is_empty() {
            let widgets = fields
                .iter()
                .map(|field| self.mrkdwn_widget(field))
                .collect();
            body.append(&two_column_grid(widgets));
        }
        row.append(&body);
        match accessory {
            Some(MessageAccessory::Image(image)) => {
                let thumb = context_sized_image(image, &self.sources, ACCESSORY_IMAGE_SIZE);
                thumb.set_valign(gtk::Align::Start);
                row.append(&thumb);
            }
            Some(MessageAccessory::Control(control)) => {
                let button = self.control_button(control);
                button.set_valign(gtk::Align::Start);
                row.append(&button);
            }
            None => {}
        }
        target.append(&row);
    }

    fn context_row(&self, elements: &[MessageContextElement]) -> adw::WrapBox {
        let row = new_chip_wrap_box();
        for element in elements {
            match element {
                MessageContextElement::Image(image) => {
                    row.append(&context_icon(image, &self.sources))
                }
                MessageContextElement::Text(text) => {
                    let widget = cached_mrkdwn_widget(
                        text,
                        MarkupStyle::Small,
                        self.context,
                        self.on_action,
                    );
                    widget.add_css_class("dim-label");
                    widget.set_valign(gtk::Align::Center);
                    row.append(&widget);
                }
            }
        }
        row
    }

    fn render_rich_text(&self, node: &RichTextNode, target: &Box) {
        match node {
            RichTextNode::Paragraph(inlines) => {
                render_text_content(
                    &inlines_to_mrkdwn(inlines),
                    target,
                    self.context,
                    self.on_action,
                );
            }
            RichTextNode::Preformatted(inlines) => {
                let frame = Box::new(Orientation::Vertical, 0);
                frame.add_css_class("code-block");
                frame.add_css_class("monospace");
                let plain = inlines_plain_text(inlines);
                let label = markup_label(&glib::markup_escape_text(&plain));
                // Keep aligned text sent by the composer intact on narrow displays.
                if plain.contains('|')
                    && crate::chat_markdown::table(&plain.lines().collect::<Vec<_>>()).is_some()
                {
                    label.set_wrap(false);
                    let scroller = gtk::ScrolledWindow::new();
                    scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
                    scroller.set_propagate_natural_height(true);
                    scroller.set_propagate_natural_width(true);
                    scroller.set_child(Some(&label));
                    frame.append(&scroller);
                } else {
                    frame.append(&label);
                }
                target.append(&frame);
            }
            RichTextNode::Quote(inlines) => {
                register_timeline_css();
                let quote = Box::new(Orientation::Vertical, 0);
                quote.add_css_class("blockquote");
                quote.append(&self.mrkdwn_widget(&inlines_to_mrkdwn(inlines)));
                target.append(&quote);
            }
            RichTextNode::List { ordered, items } => {
                let list = Box::new(Orientation::Vertical, 2);
                for (index, item) in items.iter().enumerate() {
                    let prefix = if *ordered {
                        format!("{}. ", index + 1)
                    } else {
                        "\u{2022} ".to_string()
                    };
                    list.append(
                        &self.mrkdwn_widget(&format!("{prefix}{}", inlines_to_mrkdwn(item))),
                    );
                }
                target.append(&list);
            }
        }
    }

    fn render_attachment(&self, attachment: &MessageAttachment, target: &Box) {
        register_timeline_css();
        if let Some(pretext) = attachment.pretext.as_deref() {
            render_text_content(pretext, target, self.context, self.on_action);
        }
        let card = Box::new(Orientation::Vertical, 4);
        card.add_css_class("timeline-attachment");
        if let Some(class) = attachment.color.as_deref().and_then(accent_class) {
            card.add_css_class(&class);
        }
        if let Some(author) = attachment.author.as_ref() {
            card.append(&self.linked_label(author, "small", false));
        }
        if let Some(title) = attachment.title.as_ref() {
            card.append(&self.linked_label(title, "medium", true));
        }
        if let Some(text) = attachment.text.as_deref() {
            render_text_content(text, &card, self.context, self.on_action);
        }
        if !attachment.fields.is_empty() {
            let widgets = attachment
                .fields
                .iter()
                .map(|field| self.field(field))
                .collect();
            card.append(&two_column_grid(widgets));
        }
        let has_text = attachment.author.is_some()
            || attachment.title.is_some()
            || attachment.text.is_some()
            || !attachment.fields.is_empty();
        if !has_text {
            if let Some(fallback) = attachment.fallback.as_deref() {
                render_text_content(fallback, &card, self.context, self.on_action);
            }
        }
        // Unfurl previews on the linked site's own host are never fetched
        // (privacy allowlist); the card's title and text already describe
        // the link, so omit the image instead of an "Image: ..." line.
        if let Some(image) = attachment
            .image
            .as_ref()
            .filter(|image| fetchable_url(image).is_some())
        {
            card.append(&self.image(image));
        }
        if !attachment.actions.is_empty() {
            card.append(&self.controls_row(&attachment.actions));
        }
        if attachment.footer.is_some() || attachment.footer_icon.is_some() {
            card.append(&self.attachment_footer(attachment));
        }
        target.append(&card);
    }

    fn attachment_footer(&self, attachment: &MessageAttachment) -> Box {
        let row = Box::new(Orientation::Horizontal, 4);
        if let Some(icon) = attachment.footer_icon.as_deref() {
            let image = MessageImage::new(Some(icon.to_string()), "", None);
            row.append(&context_icon(&image, &self.sources));
        }
        if let Some(footer) = attachment.footer.as_deref() {
            let widget =
                cached_mrkdwn_widget(footer, MarkupStyle::Small, self.context, self.on_action);
            widget.add_css_class("dim-label");
            row.append(&widget);
        }
        row
    }

    fn field(&self, field: &MessageField) -> Widget {
        cached_field_widget(
            field.title.as_deref(),
            field.value.as_deref(),
            self.context,
            self.on_action,
        )
    }

    fn quote(&self, quote: &MessageQuote) -> Box {
        register_timeline_css();
        let card = Box::new(Orientation::Vertical, 4);
        card.add_css_class("timeline-attachment");

        let header = Box::new(Orientation::Horizontal, 6);
        let avatar_url = quote
            .author_id
            .as_deref()
            .and_then(|user_id| self.context.user_avatar_urls.get(user_id))
            .map(String::as_str)
            .or(quote.author_icon.as_deref());
        if let Some(url) = avatar_url {
            let image = MessageImage::new(Some(url.to_string()), "", None);
            header.append(&context_sized_image(
                &image,
                &self.sources,
                QUOTE_AVATAR_SIZE,
            ));
        }
        let author = quote
            .author_id
            .as_deref()
            .and_then(|user_id| self.context.user_names.get(user_id))
            .map(String::as_str)
            .or(quote.author_name.as_deref())
            .unwrap_or("Unknown");
        let mut header_markup = format!("<b>{}</b>", glib::markup_escape_text(author));
        let channel_id = quote.channel_id.as_deref();
        let channel = channel_id.and_then(|id| self.context.conversation_titles.get(id));
        // A known title wins: the user may have joined since the lookup.
        let is_inaccessible = channel.is_none()
            && channel_id.is_some_and(|id| self.context.inaccessible_conversation_ids.contains(id));
        if let Some(channel) = channel {
            header_markup.push_str(&format!(
                " <span size=\"small\">in #{}</span>",
                glib::markup_escape_text(channel.trim_start_matches('#'))
            ));
        }
        header.append(&self.link_label(&header_markup));
        card.append(&header);
        if is_inaccessible {
            let label = markup_label(&format!(
                "<span size=\"small\">{}</span>",
                glib::markup_escape_text(&gettext("From a private conversation"))
            ));
            label.add_css_class("dim-label");
            card.append(&label);
        }

        self.render(&quote.body, &card);

        let mut quote_files = quote
            .files
            .iter()
            .filter(|file| !crate::models::SlackMessage::nodes_render_file(&quote.body, file))
            .peekable();
        if quote_files.peek().is_some() {
            let slot = self.take_media_slot();
            crate::timeline::row::render_files(
                quote_files,
                &card,
                self.sources.resolve,
                self.on_open_media,
                self.on_action,
                self.ts,
                &format!("quote:{slot}:file"),
            );
        }

        // The footer only links to the source, which would fail to open here.
        if let Some(footer) = quote.footer.as_deref().filter(|_| !is_inaccessible) {
            let markup = match quote
                .permalink_url
                .as_deref()
                .filter(|url| is_http_url(url))
            {
                Some(url) => format!(
                    "<span size=\"small\"><a href=\"{}\">{}</a></span>",
                    glib::markup_escape_text(url),
                    glib::markup_escape_text(footer)
                ),
                None => format!(
                    "<span size=\"small\">{}</span>",
                    glib::markup_escape_text(footer)
                ),
            };
            let label = self.link_label(&markup);
            label.add_css_class("dim-label");
            card.append(&label);
        }
        card
    }
}

/// Converts rich-text inlines back to Slack mrkdwn so they share the plain
/// text pipeline (`mrkdwn_to_pango`) with `text`-only messages.
pub(crate) fn inlines_to_mrkdwn(inlines: &[RichInline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            RichInline::Text { text, style } => styled(&escape_mrkdwn(text), *style),
            RichInline::Link { url, label, style } => {
                styled(&format!("<{url}|{}>", escape_mrkdwn(label)), *style)
            }
            RichInline::User(user_id) => format!("<@{user_id}>"),
            RichInline::UserGroup(group_id) => format!("<!subteam^{group_id}>"),
            RichInline::Broadcast(range) => format!("<!{range}>"),
            RichInline::Channel(channel_id) => format!("<#{channel_id}>"),
            RichInline::Emoji(name) => format!(":{name}:"),
        })
        .collect()
}

fn inlines_plain_text(inlines: &[RichInline]) -> String {
    inlines
        .iter()
        .map(|inline| match inline {
            RichInline::Text { text, .. } => text.clone(),
            RichInline::Link { label, .. } => label.clone(),
            RichInline::User(user_id) | RichInline::UserGroup(user_id) => format!("@{user_id}"),
            RichInline::Broadcast(range) => format!("@{range}"),
            RichInline::Channel(channel_id) => format!("#{channel_id}"),
            RichInline::Emoji(name) => format!(":{name}:"),
        })
        .collect()
}

/// Slack escapes these three characters in mrkdwn; rich-text inlines carry
/// them raw, so they must be escaped before reuse as mrkdwn.
fn escape_mrkdwn(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Wraps `text` in mrkdwn style markers. Markers must hug non-space
/// characters, so surrounding whitespace stays outside them.
fn styled(text: &str, style: RichInlineStyle) -> String {
    let core = text.trim();
    if core.is_empty() {
        return text.to_string();
    }
    let leading = &text[..text.len() - text.trim_start().len()];
    let trailing = &text[text.trim_end().len()..];
    let mut core = core.to_string();
    for (enabled, marker) in [
        (style.code, "`"),
        (style.bold, "*"),
        (style.italic, "_"),
        (style.strike, "~"),
    ] {
        if enabled {
            core = format!("{marker}{core}{marker}");
        }
    }
    format!("{leading}{core}{trailing}")
}

fn is_http_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
}

fn markup_label(markup: &str) -> Label {
    let label = Label::new(None);
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_selectable(true);
    label.set_focus_on_click(false);
    label.set_xalign(0.0);
    label.set_markup(markup);
    label
}

fn two_column_grid(widgets: Vec<Widget>) -> Grid {
    let grid = Grid::new();
    grid.set_column_spacing(12);
    grid.set_row_spacing(4);
    for (index, widget) in widgets.iter().enumerate() {
        grid.attach(widget, (index % 2) as i32, (index / 2) as i32, 1, 1);
    }
    grid
}

impl<'a> DocumentRenderer<'a> {
    /// A label whose links go through the timeline action handler, so Slack
    /// message permalinks open in Conduit instead of the browser.
    fn link_label(&self, markup: &str) -> Label {
        let label = markup_label(markup);
        crate::timeline_message_widget::attach_label_links(&label, self.context, self.on_action);
        label
    }

    fn linked_label(&self, linked: &MessageLinkedText, size: &str, bold: bool) -> Label {
        let text = glib::markup_escape_text(&linked.text);
        let text = if bold {
            format!("<b>{text}</b>")
        } else {
            text.to_string()
        };
        let text = match linked.url.as_deref().filter(|url| is_http_url(url)) {
            Some(url) => format!("<a href=\"{}\">{text}</a>", glib::markup_escape_text(url)),
            None => text,
        };
        self.link_label(&format!("<span size=\"{size}\">{text}</span>"))
    }

    fn controls_row(&self, controls: &[MessageControl]) -> adw::WrapBox {
        let row = adw::WrapBox::builder()
            .child_spacing(6)
            .line_spacing(6)
            .build();
        for control in controls {
            row.append(&self.control_button(control));
        }
        row
    }

    fn control_button(&self, control: &MessageControl) -> Button {
        // Display only: the click path uses the control key or URL, never the label.
        let label = crate::emoji::EmojiCatalog::new(&self.context.custom_emojis)
            .shortcodes_to_unicode(control.label());
        let button = if control.is_call() {
            let content = adw::ButtonContent::builder()
                .icon_name("call-start-symbolic")
                .label(&label)
                .build();
            let button = Button::builder().child(&content).build();
            button.add_css_class("suggested-action");
            button
        } else {
            Button::with_label(&label)
        };
        button.set_focus_on_click(false);
        if let Some(url) = control.url().filter(|url| is_http_url(url)) {
            let url = url.to_string();
            button.set_tooltip_text(Some(&url));
            let on_action = self.on_action.cloned();
            button.connect_clicked(move |_| {
                if let Some(on_action) = on_action.as_ref() {
                    on_action(crate::timeline_message_widget::TimelineAction::OpenLink(
                        url.clone(),
                    ));
                } else if let Err(error) = gtk::gio::AppInfo::launch_default_for_uri(
                    &url,
                    None::<&gtk::gio::AppLaunchContext>,
                ) {
                    crate::debug::log(
                        "timeline",
                        &format!(
                            "ControlLaunchFailed url={} error={error}",
                            crate::debug::url_for_log(&url)
                        ),
                    );
                }
            });
        } else if let Some(key) = control.key() {
            if let Some(on_action) = self.on_action {
                let on_action = on_action.clone();
                let ts = self.ts.to_string();
                let confirmation = control.confirmation.clone();
                button.set_sensitive(true);
                button.connect_clicked(move |button| {
                    if let Some(conf) = confirmation.as_ref() {
                        let heading = conf.title.as_deref().unwrap_or("Confirm Action");
                        let body = conf
                            .text
                            .as_deref()
                            .unwrap_or("Are you sure you want to proceed?");
                        let confirm_label = conf.confirm_label.as_deref().unwrap_or("Confirm");
                        let deny_label = conf.deny_label.as_deref().unwrap_or("Cancel");

                        let dialog = adw::AlertDialog::new(Some(heading), Some(body));
                        dialog.add_response("cancel", deny_label);
                        dialog.add_response("confirm", confirm_label);
                        if conf.destructive {
                            dialog.set_response_appearance(
                                "confirm",
                                adw::ResponseAppearance::Destructive,
                            );
                            dialog.set_default_response(Some("cancel"));
                        } else {
                            dialog.set_default_response(Some("confirm"));
                        }
                        dialog.set_close_response("cancel");

                        let button_target = button.clone();
                        let on_action = on_action.clone();
                        let ts = ts.clone();
                        dialog.connect_response(Some("confirm"), move |_, _| {
                            // Pending until the action completes or fails; the row is
                            // then re-rendered with fresh, enabled controls.
                            button_target.set_sensitive(false);
                            (on_action)(
                                crate::timeline_message_widget::TimelineAction::ExecuteControlAction {
                                    ts: ts.clone(),
                                    key,
                                },
                            );
                        });
                        dialog.present(Some(button));
                    } else {
                        // Pending until the action completes or fails; the row is
                        // then re-rendered with fresh, enabled controls.
                        button.set_sensitive(false);
                        (on_action)(
                            crate::timeline_message_widget::TimelineAction::ExecuteControlAction {
                                ts: ts.clone(),
                                key,
                            },
                        );
                    }
                });
            } else {
                button.set_sensitive(false);
            }
        } else {
            button.set_sensitive(false);
            button.set_tooltip_text(Some("Open this message in Slack to use this action"));
        }
        button
    }
}

/// A small square image (section accessory, quote avatar): the cached asset
/// when present, otherwise the context-icon placeholder at the same size.
fn context_sized_image(image: &MessageImage, sources: &MediaSources<'_>, size: i32) -> Widget {
    let widget = context_icon(image, sources);
    widget.set_size_request(size, size);
    if let Ok(picture) = widget.clone().downcast::<gtk::Picture>() {
        picture.set_content_fit(gtk::ContentFit::Cover);
        picture.add_css_class("timeline-media-image");
        picture.set_overflow(gtk::Overflow::Hidden);
    }
    widget
}

/// CSS class carrying an attachment's accent color as its left border.
/// `color` is pre-normalized to `#rgb`/`#rrggbb` by the document normalizer;
/// anything else is rejected rather than injected into CSS.
fn accent_class(color: &str) -> Option<String> {
    let hex = color.strip_prefix('#')?;
    if !matches!(hex.len(), 3 | 6) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let class = format!("attachment-accent-{}", hex.to_ascii_lowercase());
    let newly_seen = ACCENT_CLASSES.with(|seen| seen.borrow_mut().insert(class.clone()));
    if newly_seen && gtk::is_initialized_main_thread() {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = CssProvider::new();
            provider.load_from_string(&format!(
                ".{class} {{ border-left-color: #{}; }}",
                hex.to_ascii_lowercase()
            ));
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );
        }
    }
    Some(class)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str, style: RichInlineStyle) -> RichInline {
        RichInline::Text {
            text: value.to_string(),
            style,
        }
    }

    #[test]
    fn inlines_become_escaped_mrkdwn_with_tight_style_markers() {
        let bold = RichInlineStyle {
            bold: true,
            ..RichInlineStyle::default()
        };
        let inlines = vec![
            text("Rich text ", bold),
            text("a < b & c", RichInlineStyle::default()),
            RichInline::Link {
                url: "https://example.com".to_string(),
                label: "click".to_string(),
                style: RichInlineStyle::default(),
            },
            RichInline::User("U123".to_string()),
            RichInline::Channel("C123".to_string()),
            RichInline::Emoji("wave".to_string()),
        ];

        assert_eq!(
            inlines_to_mrkdwn(&inlines),
            "*Rich text* a &lt; b &amp; c<https://example.com|click><@U123><#C123>:wave:"
        );
    }

    #[test]
    fn accent_class_rejects_values_that_are_not_hex_colors() {
        assert_eq!(
            accent_class("#2EB67D").as_deref(),
            Some("attachment-accent-2eb67d")
        );
        assert_eq!(accent_class("red; } * { color: red"), None);
        assert_eq!(accent_class("#12345"), None);
    }

    #[test]
    fn attachments_alone_do_not_replace_message_text() {
        let quote_only = MessageDocument::new(
            vec![MessageNode::Attachment(std::boxed::Box::new(
                MessageAttachment {
                    color: None,
                    pretext: None,
                    author: None,
                    title: None,
                    text: Some("Unfurl".to_string()),
                    fallback: None,
                    fields: Vec::new(),
                    image: None,
                    actions: Vec::new(),
                    footer: None,
                    footer_icon: None,
                },
            ))],
            None,
        );
        let image = MessageDocument::new(
            vec![MessageNode::Image(MessageImage::new(None, "GIF", None))],
            None,
        );

        assert!(!document_replaces_text(&quote_only));
        assert!(document_replaces_text(&image));
    }

    #[test]
    fn clear_document_accent_cache_empties_registered_classes() {
        assert_eq!(
            accent_class("#112233").as_deref(),
            Some("attachment-accent-112233")
        );
        assert!(ACCENT_CLASSES.with(|seen| seen.borrow().contains("attachment-accent-112233")));

        clear_document_accent_cache();
        assert!(ACCENT_CLASSES.with(|seen| seen.borrow().is_empty()));
    }

    /// Tests that create GTK widgets. They run only when
    /// `CONDUIT_GRAPHICAL_TESTS` is set (see `run_gtk_test`).
    mod graphical {
        use super::*;

        #[test]
        fn button_labels_show_unicode_emoji_but_keep_the_control_key() {
            crate::timeline::tests::run_gtk_test(|| {
                let context = MessageRenderContext::default();
                let sources = MediaSources {
                    resolve: &|_| None,
                    is_failed: &|_| false,
                };
                let renderer = DocumentRenderer::new(&context, sources, "123.456", None);
                let control = MessageControl::new(":mag_right: View alert", None);
                let button = renderer.control_button(&control);
                assert_eq!(
                    button.label().as_deref(),
                    Some("\u{1f50e} View alert"),
                    "label shows the glyph"
                );
                assert_eq!(
                    control.label(),
                    ":mag_right: View alert",
                    "model keeps the shortcode"
                );
            });
        }

        #[test]
        fn call_button_has_suggested_action() {
            crate::timeline::tests::run_gtk_test(|| {
                let context = MessageRenderContext::default();
                let sources = MediaSources {
                    resolve: &|_| None,
                    is_failed: &|_| false,
                };
                let renderer = DocumentRenderer::new(&context, sources, "123.456", None);

                let call_control =
                    MessageControl::call("Join Huddle", Some("https://slack.com".into()));
                let button = renderer.control_button(&call_control);
                assert!(button.has_css_class("suggested-action"));

                let regular_control = MessageControl::new("Regular", None);
                let regular_button = renderer.control_button(&regular_control);
                assert!(!regular_button.has_css_class("suggested-action"));
            });
        }

        #[test]
        fn quote_from_an_inaccessible_conversation_is_labelled_and_has_no_link() {
            crate::timeline::tests::run_gtk_test(|| {
                let quote = MessageNode::Quote(std::boxed::Box::new(MessageQuote {
                    author_name: Some("Alice".to_string()),
                    author_icon: None,
                    author_id: None,
                    channel_id: Some("C9".to_string()),
                    message_ts: Some("1710000019.000100".to_string()),
                    thread_ts: None,
                    permalink_url: Some("https://x.slack.com/archives/C9/p1".to_string()),
                    footer: Some("Slack conversation".to_string()),
                    is_reply: false,
                    body: vec![MessageNode::Text("secret plans".to_string())],
                    files: Vec::new(),
                }));
                let labels = |context: &MessageRenderContext| {
                    let sources = MediaSources {
                        resolve: &|_| None,
                        is_failed: &|_| false,
                    };
                    let root = Box::new(Orientation::Vertical, 4);
                    DocumentRenderer::new(context, sources, "1710000020.000100", None)
                        .render(std::slice::from_ref(&quote), &root);
                    crate::timeline::tests::descendants(root.upcast_ref())
                        .iter()
                        .filter_map(|widget| widget.downcast_ref::<Label>())
                        .map(|label| label.label().to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                };

                // Not looked up yet: no raw id, and the link stays.
                let mut context = MessageRenderContext::default();
                let pending = labels(&context);
                assert!(!pending.contains("#C9"), "{pending}");
                assert!(pending.contains("<a href="), "{pending}");
                assert!(!pending.contains("From a private"), "{pending}");

                context.inaccessible_conversation_ids =
                    std::sync::Arc::new(HashSet::from(["C9".to_string()]));
                let private = labels(&context);
                assert!(private.contains("From a private conversation"), "{private}");
                assert!(private.contains("secret plans"), "{private}");
                assert!(!private.contains("<a href="), "{private}");

                // Joined later: the known title wins.
                context.conversation_titles = std::sync::Arc::new(std::collections::HashMap::from(
                    [("C9".to_string(), "#ops".to_string())],
                ));
                let joined = labels(&context);
                assert!(joined.contains("in #ops"), "{joined}");
                assert!(joined.contains("<a href="), "{joined}");
                assert!(!joined.contains("From a private"), "{joined}");
            });
        }

        #[test]
        fn standalone_document_renderer_renders_quote_files_inside_quote_card() {
            crate::timeline::tests::run_gtk_test(|| {
                let context = MessageRenderContext::default();
                let sources = MediaSources {
                    resolve: &|_| None,
                    is_failed: &|_| false,
                };
                let renderer = DocumentRenderer::new(&context, sources, "1710000020.000100", None);
                let root = Box::new(Orientation::Vertical, 4);
                let quote = MessageNode::Quote(std::boxed::Box::new(MessageQuote {
                    author_name: Some("Alice".to_string()),
                    author_icon: None,
                    author_id: None,
                    channel_id: None,
                    message_ts: Some("1710000019.000100".to_string()),
                    thread_ts: None,
                    permalink_url: None,
                    footer: Some("Shared in DM".to_string()),
                    is_reply: false,
                    body: Vec::new(),
                    files: vec![crate::models::SlackFile {
                        id: Some("F_DOC".to_string()),
                        name: Some("runbook.pdf".to_string()),
                        title: Some("Incident Runbook".to_string()),
                        mimetype: Some("application/pdf".to_string()),
                        size: Some(2048),
                        ..Default::default()
                    }],
                }));
                renderer.render(&[quote], &root);

                let widgets = crate::timeline::tests::descendants(root.upcast_ref());
                assert!(
                    widgets.iter().any(|w| w.has_css_class("file-card")),
                    "quote card should render its attached file card without optional callback"
                );
            });
        }
    }
}
