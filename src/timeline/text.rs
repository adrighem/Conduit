use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk::{glib, pango, Box, Button, Label, Orientation, TextView, Widget};
use sourceview5::prelude::*;

use crate::message_markup::{emoji_only_names, MessageRenderContext, INLINE_EMOJI_SIZE};
use crate::timeline::actions::{ActionHandler, TimelineAction};
use crate::timeline::cache::resolve_cached_asset_path;
use crate::timeline::reactions::{new_chip_wrap_box, resolve_reaction_emoji_widget};
use crate::timeline::row::{load_animated_or_static_picture, register_timeline_css};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineCustomEmoji {
    pub name: String,
    pub url: String,
}

pub fn extract_custom_emojis_and_prepare_markup(pango: &str) -> (String, Vec<InlineCustomEmoji>) {
    let mut result = String::with_capacity(pango.len());
    let mut emojis = Vec::new();
    let mut rest = pango;

    while let Some(start) = rest.find("<conduit-custom-emoji ") {
        result.push_str(&rest[..start]);
        let tag_rest = &rest[start..];
        if let Some(end) = tag_rest.find("/>") {
            let tag_content = &tag_rest[..end + 2];
            let name = extract_attr_value(tag_content, "name").unwrap_or_default();
            let url = extract_attr_value(tag_content, "url").unwrap_or_default();
            emojis.push(InlineCustomEmoji { name, url });
            result.push('\u{FFFC}');
            rest = &tag_rest[end + 2..];
        } else {
            result.push_str(&rest[..start + 22]);
            rest = &rest[start + 22..];
        }
    }
    result.push_str(rest);
    (result, emojis)
}

fn unescape_xml_attribute(val: &str) -> String {
    val.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn extract_attr_value(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    Some(unescape_xml_attribute(&tag[start..end]))
}

fn create_inline_emoji_widget(emoji: &InlineCustomEmoji, context: &MessageRenderContext) -> Widget {
    let local_path = crate::emoji_picker_window::resolve_custom_emoji_cached_file(&emoji.url)
        .or_else(|| resolve_cached_asset_path(&emoji.url, context));

    if let Some(path) = local_path {
        let widget = load_animated_or_static_picture(
            &path,
            INLINE_EMOJI_SIZE,
            INLINE_EMOJI_SIZE,
            gtk::ContentFit::Contain,
        );
        widget.set_valign(gtk::Align::Center);
        widget.set_tooltip_text(Some(&format!(":{}:", emoji.name)));
        widget
    } else {
        let bin = adw::Bin::new();
        bin.set_valign(gtk::Align::Center);
        bin.set_tooltip_text(Some(&format!(":{}:", emoji.name)));
        let label = Label::new(Some(&format!(":{}:", emoji.name)));
        label.set_selectable(false);
        bin.set_child(Some(&label));

        let bin_weak = bin.downgrade();
        let emoji_name = emoji.name.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
        crate::emoji_picker_window::request_custom_emoji_file(&emoji.url, move |path| {
            let _ = tx.send(path);
        });
        glib::spawn_future_local(async move {
            let Some(path) = rx.recv().await else {
                return;
            };
            if let Some(bin) = bin_weak.upgrade() {
                let pic = load_animated_or_static_picture(
                    &path,
                    INLINE_EMOJI_SIZE,
                    INLINE_EMOJI_SIZE,
                    gtk::ContentFit::Contain,
                );
                pic.set_valign(gtk::Align::Center);
                pic.set_tooltip_text(Some(&format!(":{}:", emoji_name)));
                bin.set_child(Some(&pic));
            }
        });

        bin.upcast::<Widget>()
    }
}

/// A link extracted from Pango markup, as a char range of the visible text.
#[derive(Debug, PartialEq)]
pub struct MarkupLink {
    pub start: i32,
    pub end: i32,
    pub href: String,
}

/// Removes `<a href>` tags, which are only valid in GtkLabel markup, and returns the
/// links as char ranges into the text that results from parsing the stripped markup.
pub fn strip_anchor_tags(markup: &str) -> (String, Vec<MarkupLink>) {
    let mut out = String::with_capacity(markup.len());
    let mut links = Vec::new();
    let mut offset = 0i32;
    let mut open: Option<(i32, String)> = None;
    let mut rest = markup;

    while let Some(pos) = rest.find(['<', '&']) {
        let (text, tail) = rest.split_at(pos);
        out.push_str(text);
        offset += text.chars().count() as i32;
        if tail.starts_with('&') {
            let len = tail.find(';').map_or(1, |i| i + 1);
            out.push_str(&tail[..len]);
            offset += 1;
            rest = &tail[len..];
            continue;
        }
        let Some(close) = tail.find('>') else {
            out.push_str(tail);
            rest = "";
            break;
        };
        let tag = &tail[..=close];
        if tag.starts_with("<a ") || tag == "<a>" {
            let href = extract_attr_value(tag, "href").unwrap_or_default();
            open = Some((offset, href));
        } else if tag == "</a>" {
            if let Some((start, href)) = open.take() {
                if !href.is_empty() && offset > start {
                    links.push(MarkupLink {
                        start,
                        end: offset,
                        href,
                    });
                }
            }
        } else {
            out.push_str(tag);
        }
        rest = &tail[close + 1..];
    }
    out.push_str(rest);
    (out, links)
}

/// The action for a clicked non-user link: user group members or open URL.
fn link_action(href: &str) -> TimelineAction {
    match href.strip_prefix(crate::message_markup::USER_GROUP_URL_PREFIX) {
        Some(group_id) => TimelineAction::ShowUserGroup(group_id.to_string()),
        None => TimelineAction::OpenLink(href.to_string()),
    }
}

pub(super) fn label_click_rect(
    label: &Label,
    click: Option<(f64, f64)>,
) -> Option<gtk::gdk::Rectangle> {
    let (x, y) = click?;
    let x_px = x.round() as i32;
    let y_px = y.round() as i32;
    let (lx, ly) = label.layout_offsets();
    let px = (x_px - lx).saturating_mul(pango::SCALE);
    let py = (y_px - ly).saturating_mul(pango::SCALE);
    let layout = label.layout();
    let (inside, index, _) = layout.xy_to_index(px, py);
    if inside {
        let pos = layout.index_to_pos(index);
        let rect_y = ly + pos.y() / pango::SCALE;
        let rect_h = (pos.height() / pango::SCALE).max(1);
        return Some(gtk::gdk::Rectangle::new(x_px, rect_y, 1, rect_h));
    }
    Some(gtk::gdk::Rectangle::new(x_px, y_px, 1, 1))
}

pub(crate) fn attach_label_links(
    label: &Label,
    context: &MessageRenderContext,
    on_action: Option<&ActionHandler>,
) {
    let last_click: Rc<std::cell::Cell<Option<(f64, f64)>>> = Rc::new(std::cell::Cell::new(None));
    {
        let last_click = last_click.clone();
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.connect_released(move |_, _, x, y| {
            last_click.set(Some((x, y)));
            let last_click = last_click.clone();
            glib::idle_add_local_once(move || {
                last_click.set(None);
            });
        });
        label.add_controller(click);
    }

    let current_user_id = context.current_user_id.clone();
    let on_action = on_action.cloned();
    label.connect_activate_link(move |label, uri| {
        let pointing_to = label_click_rect(label, last_click.take());
        if let Some(user_id) = uri.strip_prefix("conduit-user://") {
            if let Some(on_action) = on_action.as_ref() {
                crate::author_menu::show_user_mention_popover(
                    label,
                    user_id,
                    current_user_id.as_deref(),
                    on_action.clone(),
                    pointing_to,
                );
            }
            glib::Propagation::Stop
        } else if let Some(channel_id) = uri.strip_prefix(crate::message_markup::CHANNEL_URL_PREFIX)
        {
            if let Some(on_action) = on_action.as_ref() {
                crate::author_menu::show_channel_mention_popover(
                    label,
                    channel_id,
                    on_action.clone(),
                    pointing_to,
                );
            }
            glib::Propagation::Stop
        } else if let Some(on_action) = on_action.as_ref() {
            on_action(link_action(uri));
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
}

/// Underlines link ranges in a TextView buffer and opens them on click.
fn attach_text_view_links(
    view: &TextView,
    links: &[MarkupLink],
    context: &MessageRenderContext,
    on_action: Option<&ActionHandler>,
) {
    if links.is_empty() {
        return;
    }
    let buffer = view.buffer();
    let mut hrefs = Vec::with_capacity(links.len());
    for (index, link) in links.iter().enumerate() {
        let name = format!("conduit-link-{index}");
        let tag = gtk::TextTag::builder()
            .name(name.as_str())
            .underline(pango::Underline::Single)
            .build();
        buffer.tag_table().add(&tag);
        buffer.apply_tag(
            &tag,
            &buffer.iter_at_offset(link.start),
            &buffer.iter_at_offset(link.end),
        );
        hrefs.push((name, link.href.clone()));
    }
    let click = gtk::GestureClick::new();
    let current_user_id = context.current_user_id.clone();
    let on_action = on_action.cloned();
    // Resolve view from gesture: capturing view form strong cycle and leak view.
    click.connect_released(move |gesture, _, x, y| {
        let Some(click_view) = gesture.widget().and_downcast::<TextView>() else {
            return;
        };
        let (bx, by) =
            click_view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let Some(iter) = click_view.iter_at_location(bx, by) else {
            return;
        };
        for tag in iter.tags() {
            let Some(tag_name) = tag.name() else { continue };
            if let Some((_, href)) = hrefs.iter().find(|(n, _)| n.as_str() == tag_name.as_str()) {
                if let Some(user_id) = href.strip_prefix("conduit-user://") {
                    if let Some(on_action) = on_action.as_ref() {
                        let rect = gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1);
                        crate::author_menu::show_user_mention_popover(
                            &click_view,
                            user_id,
                            current_user_id.as_deref(),
                            on_action.clone(),
                            Some(rect),
                        );
                    }
                } else if let Some(channel_id) =
                    href.strip_prefix(crate::message_markup::CHANNEL_URL_PREFIX)
                {
                    if let Some(on_action) = on_action.as_ref() {
                        let rect = gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1);
                        crate::author_menu::show_channel_mention_popover(
                            &click_view,
                            channel_id,
                            on_action.clone(),
                            Some(rect),
                        );
                    }
                } else if let Some(on_action) = on_action.as_ref() {
                    on_action(link_action(href));
                } else {
                    let _ = gtk::gio::AppInfo::launch_default_for_uri(
                        href,
                        None::<&gtk::gio::AppLaunchContext>,
                    );
                }
                break;
            }
        }
    });
    view.add_controller(click);
}

/// Pango markup ready to show, with what a `TextView` needs prepared up
/// front when it holds inline custom emoji. Pure, so it is cached per text.
#[derive(Debug)]
pub(crate) struct TextMarkup {
    pango: String,
    inline: Option<InlineMarkup>,
}

/// Markup with the custom emoji replaced by U+FFFC and the links taken out,
/// the emoji in order and the link ranges.
#[derive(Debug)]
struct InlineMarkup {
    markup: String,
    emojis: Vec<InlineCustomEmoji>,
    links: Vec<MarkupLink>,
}

impl TextMarkup {
    pub(crate) fn new(pango: String) -> Self {
        let inline = pango.contains("<conduit-custom-emoji ").then(|| {
            let (markup, emojis) = extract_custom_emojis_and_prepare_markup(&pango);
            let (markup, links) = strip_anchor_tags(&markup);
            InlineMarkup {
                markup,
                emojis,
                links,
            }
        });
        Self { pango, inline }
    }
}

#[cfg(test)]
pub(crate) fn create_message_text_widget(
    pango: &str,
    context: &MessageRenderContext,
    on_action: Option<&ActionHandler>,
) -> Widget {
    text_markup_widget(&TextMarkup::new(pango.to_string()), context, on_action)
}

/// The widget showing `markup`: a selectable label, or a `TextView` when it
/// holds inline custom emoji. A label cannot host the emoji pictures, and a
/// row of labels and pictures would break wrapping and selection across
/// them, so emoji keep the `TextView`.
fn text_markup_widget(
    markup: &TextMarkup,
    context: &MessageRenderContext,
    on_action: Option<&ActionHandler>,
) -> Widget {
    let Some(inline) = markup.inline.as_ref() else {
        let label = Label::new(None);
        label.set_wrap(true);
        label.set_wrap_mode(pango::WrapMode::WordChar);
        label.set_selectable(true);
        label.set_focus_on_click(false);
        label.set_xalign(0.0);
        // libadwaita's document font (family, size, line height) for reading content.
        label.add_css_class("document");
        label.set_markup(&markup.pango);
        attach_label_links(&label, context, on_action);
        return label.upcast::<Widget>();
    };

    let view = TextView::new();
    view.set_editable(false);
    view.set_cursor_visible(false);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.add_css_class("timeline-text-view");
    view.add_css_class("document");
    register_timeline_css();

    let buffer = view.buffer();
    let mut iter = buffer.start_iter();
    buffer.insert_markup(&mut iter, &inline.markup);
    attach_text_view_links(&view, &inline.links, context, on_action);

    let mut search_iter = buffer.start_iter();
    for emoji in &inline.emojis {
        if let Some((start_match, end_match)) =
            search_iter.forward_search("\u{FFFC}", gtk::TextSearchFlags::empty(), None)
        {
            let mut del_start = start_match;
            let mut del_end = end_match;
            buffer.delete(&mut del_start, &mut del_end);
            let anchor = buffer.create_child_anchor(&mut del_start);
            let emoji_widget = create_inline_emoji_widget(emoji, context);
            view.add_child_at_anchor(&emoji_widget, &anchor);
            search_iter = del_start;
        } else {
            break;
        }
    }

    view.upcast::<Widget>()
}

#[derive(Debug, PartialEq)]
pub enum TextSegment {
    CodeBlock { lang: Option<String>, code: String },
    Quote(String),
    Normal(String),
}

pub fn parse_text_segments(input: &str) -> Vec<TextSegment> {
    let mut segments = Vec::new();
    let mut remaining = input;

    while !remaining.is_empty() {
        if let Some(fence_start) = remaining.find("```") {
            let before = &remaining[..fence_start];
            if !before.is_empty() {
                parse_quotes_and_normal(before, &mut segments);
            }
            let after_fence = &remaining[fence_start + 3..];
            if let Some(fence_end) = after_fence.find("```") {
                let code_content = &after_fence[..fence_end];
                let (lang, code) = if let Some((first_line, rest)) = code_content.split_once('\n') {
                    let first_line_trimmed = first_line.trim();
                    if !first_line_trimmed.is_empty() && !first_line_trimmed.contains(' ') {
                        (Some(first_line_trimmed.to_string()), rest)
                    } else {
                        (None, code_content)
                    }
                } else {
                    (None, code_content)
                };
                segments.push(TextSegment::CodeBlock {
                    lang,
                    code: code.trim_matches('\n').to_string(),
                });
                remaining = &after_fence[fence_end + 3..];
            } else {
                segments.push(TextSegment::CodeBlock {
                    lang: None,
                    code: after_fence.trim_matches('\n').to_string(),
                });
                break;
            }
        } else {
            parse_quotes_and_normal(remaining, &mut segments);
            break;
        }
    }

    segments
}

fn parse_quotes_and_normal(text: &str, segments: &mut Vec<TextSegment>) {
    if let Some(triple_idx) = text.find(">>>") {
        let before = &text[..triple_idx];
        if !before.is_empty() {
            parse_line_by_line_quotes(before, segments);
        }
        let quote_content = &text[triple_idx + 3..];
        let cleaned_quote = quote_content.trim_start_matches('\n').to_string();
        if !cleaned_quote.is_empty() {
            segments.push(TextSegment::Quote(cleaned_quote));
        }
        return;
    }

    parse_line_by_line_quotes(text, segments);
}

fn parse_line_by_line_quotes(text: &str, segments: &mut Vec<TextSegment>) {
    let mut normal_acc = String::new();
    let mut quote_acc = String::new();

    for line in text.lines() {
        if let Some(stripped) = line.strip_prefix("> ") {
            if !normal_acc.is_empty() {
                segments.push(TextSegment::Normal(normal_acc.clone()));
                normal_acc.clear();
            }
            if !quote_acc.is_empty() {
                quote_acc.push('\n');
            }
            quote_acc.push_str(stripped);
        } else if line == ">" {
            if !normal_acc.is_empty() {
                segments.push(TextSegment::Normal(normal_acc.clone()));
                normal_acc.clear();
            }
            if !quote_acc.is_empty() {
                quote_acc.push('\n');
            }
        } else {
            if !quote_acc.is_empty() {
                segments.push(TextSegment::Quote(quote_acc.clone()));
                quote_acc.clear();
            }
            if !normal_acc.is_empty() {
                normal_acc.push('\n');
            }
            normal_acc.push_str(line);
        }
    }

    if !quote_acc.is_empty() {
        segments.push(TextSegment::Quote(quote_acc));
    }
    if !normal_acc.is_empty() {
        segments.push(TextSegment::Normal(normal_acc));
    }
}

fn resolve_sourceview_language(lang: &str) -> Option<sourceview5::Language> {
    let lower = lang.trim().to_ascii_lowercase();
    let normalized = match lower.as_str() {
        "rs" => "rust",
        "js" => "javascript",
        "ts" => "typescript",
        "py" => "python",
        "sh" | "bash" => "sh",
        "yml" | "yaml" => "yaml",
        "json" => "json",
        "html" => "html",
        "css" => "css",
        "sql" => "sql",
        "md" => "markdown",
        _ => lower.as_str(),
    };
    let mgr = sourceview5::LanguageManager::default();
    mgr.language(normalized).or_else(|| {
        if normalized == "javascript" {
            mgr.language("js")
        } else if normalized == "js" {
            mgr.language("javascript")
        } else {
            None
        }
    })
}

fn resolve_sourceview_style_scheme() -> Option<sourceview5::StyleScheme> {
    let mgr = sourceview5::StyleSchemeManager::default();
    let is_dark = adw::StyleManager::default().is_dark();
    let preferred = if is_dark { "Adwaita-dark" } else { "Adwaita" };
    let fallback = if is_dark { "classic-dark" } else { "classic" };
    mgr.scheme(preferred).or_else(|| mgr.scheme(fallback))
}

thread_local! {
    static CODE_BUFFERS: RefCell<Vec<glib::WeakRef<sourceview5::Buffer>>> =
        const { RefCell::new(Vec::new()) };
    static CODE_DARK_LISTENER_INSTALLED: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

fn refresh_tracked_code_buffers() {
    let scheme = resolve_sourceview_style_scheme();
    CODE_BUFFERS.with(|buffers| {
        buffers.borrow_mut().retain(|weak| {
            let Some(buffer) = weak.upgrade() else {
                return false;
            };
            buffer.set_style_scheme(scheme.as_ref());
            true
        });
    });
}

fn track_code_buffer_style_scheme(buffer: &sourceview5::Buffer) {
    let install_listener = CODE_DARK_LISTENER_INSTALLED.with(|installed| !installed.replace(true));
    if install_listener {
        adw::StyleManager::default().connect_dark_notify(|_| {
            refresh_tracked_code_buffers();
        });
    }
    CODE_BUFFERS.with(|buffers| {
        let mut list = buffers.borrow_mut();
        if list.len() >= 64 {
            list.retain(|weak| weak.upgrade().is_some());
        }
        list.push(buffer.downgrade());
    });
}

fn build_code_view_inner(code: &str, lang: Option<&str>, track_theme: bool) -> sourceview5::View {
    let buffer = sourceview5::Buffer::new(None);
    buffer.set_text(code);

    if let Some(lang_str) = lang {
        if let Some(language) = resolve_sourceview_language(lang_str) {
            buffer.set_language(Some(&language));
        }
    }

    if let Some(scheme) = resolve_sourceview_style_scheme() {
        buffer.set_style_scheme(Some(&scheme));
    }
    if track_theme {
        track_code_buffer_style_scheme(&buffer);
    }

    let view = sourceview5::View::with_buffer(&buffer);
    view.set_editable(false);
    view.set_cursor_visible(false);
    view.set_monospace(true);
    view.set_show_line_numbers(code.lines().count() > 1);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view
}

fn build_code_view(code: &str, lang: Option<&str>) -> sourceview5::View {
    build_code_view_inner(code, lang, true)
}

/// Width GtkTextView keeps after each line for the cursor (its
/// `SPACE_FOR_CURSOR`), so its text wraps that much earlier than a label.
const TEXT_VIEW_CURSOR_SPACE: i32 = 1;

/// Horizontal space a code view keeps beside its text: (start, end). The
/// start holds the line number gutter, whose width depends on the digits
/// of the line count, so one probe view per digit count measures it.
fn code_view_text_insets(line_count: usize) -> (i32, i32) {
    thread_local! {
        static INSETS: std::cell::RefCell<std::collections::HashMap<usize, (i32, i32)>> =
            std::cell::RefCell::default();
    }
    let digits = if line_count > 1 {
        line_count.to_string().len()
    } else {
        0
    };
    INSETS.with(|insets| {
        *insets.borrow_mut().entry(digits).or_insert_with(|| {
            let probe_lines = if digits == 0 {
                1
            } else {
                10usize.pow(digits as u32 - 1).max(2)
            };
            let view = build_code_view_inner(&"\n".repeat(probe_lines - 1), None, false);
            let gutter = sourceview5::prelude::ViewExt::gutter(&view, gtk::TextWindowType::Left);
            let gutter_width = if view.shows_line_numbers() {
                gutter.measure(Orientation::Horizontal, -1).1
            } else {
                0
            };
            (
                gutter_width + view.left_margin(),
                view.right_margin() + TEXT_VIEW_CURSOR_SPACE,
            )
        })
    })
}

/// The plain monospace text a code block shows until its highlighted view
/// replaces it, inset like the view's text so it wraps to the same height.
fn code_placeholder(code: &str) -> Label {
    let label = Label::new(Some(code));
    label.set_wrap(true);
    label.set_wrap_mode(pango::WrapMode::WordChar);
    label.set_selectable(true);
    label.set_focus_on_click(false);
    label.set_xalign(0.0);
    label.add_css_class("monospace");
    let (start, end) = code_view_text_insets(code.lines().count());
    label.set_margin_start(start);
    label.set_margin_end(end);
    // A TextView rounds each line to whole pixels; a label rounds only its
    // total, so without this a long block drifts by a fraction per line.
    let line_height = label.pango_context().metrics(None, None).height();
    let attrs = pango::AttrList::new();
    attrs.insert(pango::AttrInt::new_line_height_absolute(
        pango::units_from_double(pango::units_to_double(line_height).round()),
    ));
    label.set_attributes(Some(&attrs));
    label
}

/// Swaps `placeholder` for the highlighted source view at idle priority,
/// after the first frame that maps it. A source view per block was the
/// costliest part of a row bind; rows that never show skip it, and a row
/// that unmaps into the pool before idle stays a cheap placeholder until it
/// actually stays mapped.
fn upgrade_code_block_when_mapped(placeholder: &Label, code: &str, lang: Option<&str>) {
    let code = code.to_string();
    let lang = lang.map(str::to_string);
    let scheduled = Rc::new(std::cell::Cell::new(false));
    placeholder.connect_map(move |placeholder| {
        if scheduled.replace(true) {
            return;
        }
        let weak = placeholder.downgrade();
        let scheduled = scheduled.clone();
        let code = code.clone();
        let lang = lang.clone();
        glib::idle_add_local_once(move || {
            let Some(placeholder) = weak.upgrade() else {
                return;
            };
            if !placeholder.is_mapped() {
                scheduled.set(false);
                return;
            }
            let Some(container) = placeholder.parent().and_downcast::<Box>() else {
                return;
            };
            #[cfg(test)]
            CODE_VIEW_BUILDS.with(|builds| builds.set(builds.get() + 1));
            let view = build_code_view(&code, lang.as_deref());
            container.insert_child_after(&view, Some(&placeholder));
            container.remove(&placeholder);
        });
    });
}

pub fn build_code_block_widget(code: &str, lang: Option<&str>) -> Widget {
    register_timeline_css();
    let line_count = code.lines().count();
    let placeholder = code_placeholder(code);
    upgrade_code_block_when_mapped(&placeholder, code, lang);

    let container = Box::new(Orientation::Vertical, 4);
    container.add_css_class("code-block");
    container.add_css_class("monospace");

    let is_multi_line = line_count > 1;
    if lang.is_some() || is_multi_line {
        let header = Box::new(Orientation::Horizontal, 8);
        header.add_css_class("code-block-header");

        let badge_text = lang.unwrap_or("");
        let badge_label = Label::new(Some(badge_text));
        badge_label.add_css_class("code-block-lang");
        badge_label.add_css_class("dim-label");
        badge_label.set_halign(gtk::Align::Start);
        badge_label.set_hexpand(true);
        header.append(&badge_label);

        let copy_button = Button::from_icon_name("edit-copy-symbolic");
        copy_button.add_css_class("flat");
        copy_button.add_css_class("code-block-copy");
        copy_button.set_tooltip_text(Some("Copy code"));
        copy_button.set_valign(gtk::Align::Center);
        let code_owned = code.to_string();
        copy_button.connect_clicked(move |btn| {
            if let Some(display) = gtk::gdk::Display::default() {
                display.clipboard().set_text(&code_owned);
            } else {
                btn.clipboard().set_text(&code_owned);
            }
        });
        header.append(&copy_button);

        container.append(&header);
    }

    container.append(&placeholder);
    container.upcast::<Widget>()
}

/// An emoji-only message: its emoji at reaction size, as Slack does.
fn build_jumbo_emoji_row(names: &[String], context: &MessageRenderContext) -> Widget {
    let catalog = crate::emoji::EmojiCatalog::new(&context.custom_emojis);
    let row = new_chip_wrap_box();
    row.add_css_class("jumbo-emoji");
    for name in names {
        let widget = resolve_reaction_emoji_widget(
            name,
            name,
            context,
            &catalog,
            crate::timeline::reactions::REACTION_EMOJI_SIZE,
        );
        widget.set_tooltip_text(Some(&format!(":{name}:")));
        row.append(&widget);
    }
    row.upcast()
}

/// One block of a message text, parsed and turned into markup: everything a
/// row bind needs before it builds widgets.
#[derive(Debug)]
pub(crate) enum TextBlock {
    /// An emoji-only message, shown large.
    Jumbo(Vec<String>),
    Code {
        lang: Option<String>,
        code: String,
    },
    Quote(TextMarkup),
    Normal(TextMarkup),
    Table(crate::chat_markdown::Rows),
}

/// Parses `text` into blocks and converts each to markup. Pure in `text`
/// and the context fields [`MarkupStamp`] holds.
fn text_blocks(text: &str, context: &MessageRenderContext) -> Vec<TextBlock> {
    #[cfg(test)]
    TEXT_BLOCK_BUILDS.with(|builds| builds.set(builds.get() + 1));
    if let Some(names) = emoji_only_names(text, context) {
        return vec![TextBlock::Jumbo(names)];
    }
    let mut blocks = Vec::new();
    for segment in parse_text_segments(text) {
        match segment {
            TextSegment::CodeBlock { lang, code } => blocks.push(TextBlock::Code { lang, code }),
            TextSegment::Quote(quote_text) => {
                let pango = crate::message_markup::mrkdwn_to_pango(&quote_text, context);
                blocks.push(TextBlock::Quote(TextMarkup::new(format!("<i>{pango}</i>"))));
            }
            TextSegment::Normal(text) => {
                let lines: Vec<_> = text.split('\n').collect();
                let mut i = 0;
                let mut normal = Vec::new();
                let flush = |normal: &mut Vec<String>, blocks: &mut Vec<TextBlock>| {
                    let text = normal.join("\n");
                    normal.clear();
                    if !text.trim().is_empty() {
                        blocks.push(TextBlock::Normal(TextMarkup::new(
                            crate::message_markup::mrkdwn_to_pango(&text, context),
                        )));
                    }
                };
                while i < lines.len() {
                    if let Some((mut rows, count)) = crate::chat_markdown::table(&lines[i..]) {
                        flush(&mut normal, &mut blocks);
                        for cell in rows.iter_mut().flatten() {
                            *cell = crate::chat_markdown::display(cell);
                        }
                        blocks.push(TextBlock::Table(rows));
                        i += count;
                    } else {
                        normal.push(crate::chat_markdown::display(lines[i]));
                        i += 1;
                    }
                }
                flush(&mut normal, &mut blocks);
            }
        }
    }
    blocks
}

/// The context `mrkdwn_to_pango` and `emoji_only_names` read: user names,
/// channel titles and privacy, user group names and custom emoji. Add a
/// field here when markup starts reading another one. The window reuses
/// each `Arc` until its source changes, so comparing pointers tells whether
/// cached markup is still current; statuses, avatars and the like change
/// often and do not drop the cache.
struct MarkupStamp {
    user_names: Arc<HashMap<String, String>>,
    conversation_titles: Arc<HashMap<String, String>>,
    private_conversation_ids: Arc<HashSet<String>>,
    user_group_names: Arc<HashMap<String, String>>,
    custom_emojis: Arc<HashMap<String, String>>,
}

impl MarkupStamp {
    fn of(context: &MessageRenderContext) -> Self {
        Self {
            user_names: context.user_names.clone(),
            conversation_titles: context.conversation_titles.clone(),
            private_conversation_ids: context.private_conversation_ids.clone(),
            user_group_names: context.user_group_names.clone(),
            custom_emojis: context.custom_emojis.clone(),
        }
    }

    fn matches(&self, context: &MessageRenderContext) -> bool {
        Arc::ptr_eq(&self.user_names, &context.user_names)
            && Arc::ptr_eq(&self.conversation_titles, &context.conversation_titles)
            && Arc::ptr_eq(
                &self.private_conversation_ids,
                &context.private_conversation_ids,
            )
            && Arc::ptr_eq(&self.user_group_names, &context.user_group_names)
            && Arc::ptr_eq(&self.custom_emojis, &context.custom_emojis)
    }
}

/// Texts whose blocks are kept: a few screens of rows in both panes.
const MAX_TEXT_MODELS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MarkupStyle {
    Plain,
    Small,
    Italic,
}

impl MarkupStyle {
    fn wrap(self, pango: String) -> String {
        match self {
            Self::Plain => pango,
            Self::Small => format!("<span size=\"small\">{pango}</span>"),
            Self::Italic => format!("<i>{pango}</i>"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MarkupCacheKey {
    Styled(MarkupStyle, String),
    Field {
        title: Option<String>,
        value: Option<String>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum MarkupProbe<'a> {
    Styled(MarkupStyle, &'a str),
    Field {
        title: Option<&'a str>,
        value: Option<&'a str>,
    },
}

impl MarkupProbe<'_> {
    fn into_owned_key(self) -> MarkupCacheKey {
        match self {
            Self::Styled(style, text) => MarkupCacheKey::Styled(style, text.to_string()),
            Self::Field { title, value } => MarkupCacheKey::Field {
                title: title.map(str::to_string),
                value: value.map(str::to_string),
            },
        }
    }
}

trait LookupMarkupKey {
    fn as_probe(&self) -> MarkupProbe<'_>;
}

impl LookupMarkupKey for MarkupCacheKey {
    fn as_probe(&self) -> MarkupProbe<'_> {
        match self {
            Self::Styled(style, text) => MarkupProbe::Styled(*style, text.as_str()),
            Self::Field { title, value } => MarkupProbe::Field {
                title: title.as_deref(),
                value: value.as_deref(),
            },
        }
    }
}

impl LookupMarkupKey for MarkupProbe<'_> {
    fn as_probe(&self) -> MarkupProbe<'_> {
        *self
    }
}

impl<'a> std::borrow::Borrow<dyn LookupMarkupKey + 'a> for MarkupCacheKey {
    fn borrow(&self) -> &(dyn LookupMarkupKey + 'a) {
        self
    }
}

impl PartialEq for dyn LookupMarkupKey + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.as_probe() == other.as_probe()
    }
}

impl Eq for dyn LookupMarkupKey + '_ {}

impl std::hash::Hash for dyn LookupMarkupKey + '_ {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_probe().hash(state);
    }
}

/// Recently rendered texts' blocks and standalone markup fragments, for the
/// context in `stamp`.
struct TextModelCache {
    stamp: Option<MarkupStamp>,
    /// Blocks and when each text was last used.
    entries: super::cache::BoundedLru<String, Rc<[TextBlock]>>,
    /// Standalone mrkdwn fragments (document sections, context rows, fields,
    /// footers, system messages) and when each was last used.
    markups: super::cache::BoundedLru<MarkupCacheKey, Rc<TextMarkup>>,
}

impl Default for TextModelCache {
    fn default() -> Self {
        Self {
            stamp: None,
            entries: super::cache::BoundedLru::new(MAX_TEXT_MODELS),
            markups: super::cache::BoundedLru::new(MAX_TEXT_MODELS),
        }
    }
}

impl TextModelCache {
    fn ensure_stamp(&mut self, context: &MessageRenderContext) {
        if !self
            .stamp
            .as_ref()
            .is_some_and(|stamp| stamp.matches(context))
        {
            self.entries.clear();
            self.markups.clear();
            self.stamp = Some(MarkupStamp::of(context));
        }
    }

    fn blocks(&mut self, text: &str, context: &MessageRenderContext) -> Rc<[TextBlock]> {
        self.ensure_stamp(context);
        if let Some(blocks) = self.entries.get(text) {
            return blocks.clone();
        }
        let blocks: Rc<[TextBlock]> = text_blocks(text, context).into();
        self.entries.insert(text.to_string(), blocks.clone());
        blocks
    }

    fn markup(
        &mut self,
        probe: MarkupProbe<'_>,
        context: &MessageRenderContext,
        build: impl FnOnce() -> TextMarkup,
    ) -> Rc<TextMarkup> {
        self.ensure_stamp(context);
        if let Some(markup) = self.markups.get(&probe as &dyn LookupMarkupKey) {
            return markup.clone();
        }
        #[cfg(test)]
        TEXT_MARKUP_BUILDS.with(|builds| builds.set(builds.get() + 1));
        let markup = Rc::new(build());
        self.markups.insert(probe.into_owned_key(), markup.clone());
        markup
    }
}

thread_local! {
    static TEXT_MODELS: RefCell<TextModelCache> = RefCell::default();
}

pub(crate) fn clear_text_model_cache() {
    TEXT_MODELS.with(|models| *models.borrow_mut() = TextModelCache::default());
}

#[cfg(test)]
thread_local! {
    /// Texts parsed into blocks on this thread.
    pub(crate) static TEXT_BLOCK_BUILDS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// Standalone mrkdwn fragments converted to markup on this thread.
    pub(crate) static TEXT_MARKUP_BUILDS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// Highlighted `sourceview5::View` code blocks built on idle.
    pub(crate) static CODE_VIEW_BUILDS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// The blocks of `text` under `context`, parsed once and reused while the
/// context's markup inputs stay the same.
pub(crate) fn cached_text_blocks(text: &str, context: &MessageRenderContext) -> Rc<[TextBlock]> {
    TEXT_MODELS.with(|models| models.borrow_mut().blocks(text, context))
}

pub(crate) fn cached_mrkdwn_widget(
    text: &str,
    style: MarkupStyle,
    context: &MessageRenderContext,
    on_action: Option<&ActionHandler>,
) -> Widget {
    let markup = TEXT_MODELS.with(|models| {
        models
            .borrow_mut()
            .markup(MarkupProbe::Styled(style, text), context, || {
                let pango = crate::message_markup::mrkdwn_to_pango(text, context);
                TextMarkup::new(style.wrap(pango))
            })
    });
    text_markup_widget(&markup, context, on_action)
}

pub(crate) fn cached_field_widget(
    title: Option<&str>,
    value: Option<&str>,
    context: &MessageRenderContext,
    on_action: Option<&ActionHandler>,
) -> Widget {
    let markup = TEXT_MODELS.with(|models| {
        models
            .borrow_mut()
            .markup(MarkupProbe::Field { title, value }, context, || {
                let value =
                    value.map(|value| crate::message_markup::mrkdwn_to_pango(value, context));
                let pango = match (title, value) {
                    (Some(title), Some(value)) => {
                        format!("<b>{}</b>\n{value}", glib::markup_escape_text(title))
                    }
                    (Some(title), None) => format!("<b>{}</b>", glib::markup_escape_text(title)),
                    (None, Some(value)) => value,
                    (None, None) => String::new(),
                };
                TextMarkup::new(pango)
            })
    });
    text_markup_widget(&markup, context, on_action)
}

pub(crate) fn render_text_content(
    text: &str,
    target_box: &Box,
    context: &MessageRenderContext,
    on_action: Option<&ActionHandler>,
) {
    for block in cached_text_blocks(text, context).iter() {
        match block {
            TextBlock::Table(rows) => target_box.append(
                &crate::timeline_document_widget::table_widget(rows, context, on_action),
            ),
            TextBlock::Jumbo(names) => target_box.append(&build_jumbo_emoji_row(names, context)),
            TextBlock::Code { lang, code } => {
                target_box.append(&build_code_block_widget(code, lang.as_deref()));
            }
            TextBlock::Quote(markup) => {
                register_timeline_css();
                let quote_box = Box::new(Orientation::Vertical, 0);
                quote_box.add_css_class("blockquote");
                quote_box.append(&text_markup_widget(markup, context, on_action));
                target_box.append(&quote_box);
            }
            TextBlock::Normal(markup) => {
                target_box.append(&text_markup_widget(markup, context, on_action));
            }
        }
    }
}

#[cfg(test)]
mod model_tests {
    use super::*;

    fn builds() -> usize {
        TEXT_BLOCK_BUILDS.with(std::cell::Cell::get)
    }

    #[test]
    fn perf_guard_rebinding_a_message_parses_its_markup_once() {
        let context = crate::timeline::tests::test_context();
        let text = "hello *world* <https://example.com|link>\n> quoted\n```code```";
        let before = builds();
        let first = cached_text_blocks(text, &context);
        for _ in 0..5 {
            let again = cached_text_blocks(text, &context);
            assert!(Rc::ptr_eq(&first, &again));
        }
        assert_eq!(builds() - before, 1, "only the first bind parses");
        assert_eq!(first.len(), 3);
    }

    #[test]
    fn markup_inputs_changing_parses_again() {
        let mut context = crate::timeline::tests::test_context();
        let text = "hi <@U1>";
        let before = builds();
        cached_text_blocks(text, &context);
        // A per-render field is not a markup input.
        context.last_read = Some("1.0".into());
        cached_text_blocks(text, &context);
        // Nor are statuses, which change often.
        context.user_statuses = Arc::default();
        cached_text_blocks(text, &context);
        assert_eq!(builds() - before, 1);
        let mut names = HashMap::new();
        names.insert("U1".to_string(), "Ada".to_string());
        context.user_names = Arc::new(names);
        let blocks = cached_text_blocks(text, &context);
        assert_eq!(builds() - before, 2, "new user names render again");
        let TextBlock::Normal(markup) = &blocks[0] else {
            panic!("a text block");
        };
        assert!(markup.pango.contains("Ada"));
    }

    #[test]
    fn least_recently_used_texts_are_evicted() {
        let context = crate::timeline::tests::test_context();
        let mut cache = TextModelCache::default();
        for index in 0..=MAX_TEXT_MODELS {
            cache.blocks(&format!("text {index}"), &context);
            // Keep the first text in use.
            cache.blocks("text 0", &context);
        }
        assert_eq!(cache.entries.len(), MAX_TEXT_MODELS);
        assert!(cache.entries.contains_key("text 0"));
        assert!(!cache.entries.contains_key("text 1"));
    }
}
