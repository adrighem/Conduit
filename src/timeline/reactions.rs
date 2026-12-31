use std::path::{Path, PathBuf};

use adw::prelude::*;
use gtk::{glib, Box, Button, Image, Label, Orientation, Picture, Widget};

use super::actions::ToggleReactionCallback;
use super::cache::decode::{
    classify_glib_error, deferred_picture, DecodeError, DeferredPaintable, TextureSpec,
};
use super::cache::resolve_cached_asset_path;
use super::row::register_timeline_css;
use crate::message_markup::MessageRenderContext;
use crate::models::SlackMessage;

/// Compact reaction pills below message text.
pub const REACTION_EMOJI_SIZE: i32 = 16;
/// Emoji-only messages also set the largest shared decode size.
pub const JUMBO_EMOJI_SIZE: i32 = 32;
/// Emoji in the hover quick bar, next to 16px action icons.
pub const QUICK_BAR_EMOJI_SIZE: i32 = 20;

/// Themed symbolic icon (gresource) for every "Add reaction..." button.
pub const ADD_REACTION_ICON: &str = "reaction-add-symbolic";
/// Keep the add button aligned with the reaction glyphs.
pub const ADD_REACTION_ICON_SIZE: i32 = REACTION_EMOJI_SIZE;
/// Quick bar glyph size, matching its other action icons.
pub const QUICK_BAR_ADD_REACTION_ICON_SIZE: i32 = 16;

/// Wrapping row for chips and pills: natural-width children, 4px gaps.
pub fn new_chip_wrap_box() -> adw::WrapBox {
    adw::WrapBox::builder()
        .child_spacing(4)
        .line_spacing(4)
        .build()
}

/// Returns `(width, height)` scaled so the longest side equals `max`.
pub fn fit_within(width: i32, height: i32, max: i32) -> (i32, i32) {
    let longest = width.max(height).max(1);
    let scale = |side: i32| {
        ((side as i64 * max as i64 + longest as i64 / 2) / longest as i64).max(1) as i32
    };
    (scale(width), scale(height))
}

/// Scales `pixbuf` so its longest side is `size`, keeping the aspect ratio so
/// non-square custom emoji are not stretched.
pub fn scale_reaction_pixbuf(pixbuf: &gdk_pixbuf::Pixbuf, size: i32) -> gdk_pixbuf::Pixbuf {
    let (width, height) = fit_within(pixbuf.width(), pixbuf.height(), size);
    pixbuf
        .scale_simple(width, height, gdk_pixbuf::InterpType::Bilinear)
        .unwrap_or_else(|| pixbuf.clone())
}

/// Longest side up to which a PNG or JPEG reaction emoji is decoded by GTK in
/// process and scaled at render. Slack custom emoji are at most 128 px; larger
/// files take the pixbuf path, which caches only its 32 px result.
const IN_PROCESS_EMOJI_MAX_SIDE: u32 = 128;

/// `texture` as a paintable whose intrinsic size is its `size` fit, so layout
/// matches a pre-scaled emoji while GTK does the scaling when it snapshots.
/// Textures that already have that size are used as they are.
fn fit_reaction_texture(texture: gtk::gdk::Texture, size: i32) -> gtk::gdk::Paintable {
    if fit_within(texture.width(), texture.height(), size) == (texture.width(), texture.height()) {
        return texture.upcast();
    }
    DeferredPaintable::fitted(texture.upcast_ref(), size).upcast()
}

/// Decodes reaction emoji `bytes`, read from `path`, once for every emoji
/// size. Small PNG and JPEG go through GTK's own decoders, at the file's
/// size; everything else through gdk-pixbuf (glycin), scaled to
/// `JUMBO_EMOJI_SIZE` (the largest emoji size) here, so the GTK thread
/// never scales. Runs on a worker thread.
pub(crate) fn decode_reaction_bytes(
    bytes: Vec<u8>,
    path: &Path,
) -> Result<gtk::gdk::Texture, DecodeError> {
    use crate::image_header::ImageFormat;
    let in_process =
        matches!(
            crate::image_header::header(&mut std::io::Cursor::new(&bytes)),
            Some((ImageFormat::Png | ImageFormat::Jpeg, width, height))
                if width.max(height) <= IN_PROCESS_EMOJI_MAX_SIDE
        ) && !crate::image_header::needs_reorientation(&mut std::io::Cursor::new(&bytes));
    let bytes = glib::Bytes::from_owned(bytes);
    if in_process {
        return crate::debug::trace_image_decode(
            "texture",
            path,
            crate::debug::ImageLoader::Texture,
            || gtk::gdk::Texture::from_bytes(&bytes),
        )
        .map_err(|error| classify_glib_error(&error));
    }
    let scaled =
        crate::debug::trace_image_decode("pixbuf", path, crate::debug::ImageLoader::Pixbuf, || {
            let stream = gtk::gio::MemoryInputStream::from_bytes(&bytes);
            gdk_pixbuf::Pixbuf::from_stream(&stream, gtk::gio::Cancellable::NONE)
                .map(|pixbuf| scale_reaction_pixbuf(&upright(pixbuf), JUMBO_EMOJI_SIZE))
        })
        .map_err(|error| classify_glib_error(&error))?;
    Ok(memory_texture(&scaled))
}

/// `pixbuf` turned as its EXIF orientation asks. Neither GTK's loaders nor
/// gdk-pixbuf apply it while decoding; the pixbuf only carries the tag.
pub(crate) fn upright(pixbuf: gdk_pixbuf::Pixbuf) -> gdk_pixbuf::Pixbuf {
    pixbuf.apply_embedded_orientation().unwrap_or(pixbuf)
}

/// `pixbuf`'s pixels as a `gdk::MemoryTexture`, which unlike the pixbuf may
/// leave the worker thread that made it.
pub(crate) fn memory_texture(pixbuf: &gdk_pixbuf::Pixbuf) -> gtk::gdk::Texture {
    let format = if pixbuf.has_alpha() {
        gtk::gdk::MemoryFormat::R8g8b8a8
    } else {
        gtk::gdk::MemoryFormat::R8g8b8
    };
    let stride = usize::try_from(pixbuf.rowstride()).unwrap_or(0);
    gtk::gdk::MemoryTexture::new(
        pixbuf.width(),
        pixbuf.height(),
        format,
        &pixbuf.read_pixel_bytes(),
        stride,
    )
    .upcast()
}

/// Custom emoji image whose longest side is `size` pixels.
pub fn load_custom_emoji_picture(path: &Path, size: i32) -> Widget {
    let pic = if let Some(player) = crate::animated_image::existing_player(path, size) {
        DeferredPaintable::picture_for(&DeferredPaintable::fitted(&player, size))
    } else if let Some(texture) = TextureSpec::Reaction.cached(path) {
        Picture::for_paintable(&fit_reaction_texture(texture, size))
    } else {
        // Loaded off the GTK thread once mapped, in the `size` slot: as an
        // animation played for that size when the header allows one, else
        // as a still shared by every size.
        deferred_picture(path, TextureSpec::Reaction, size, Some(size))
    };
    pic.set_size_request(size, size);
    // Centered so a roomier parent (a quick bar button) cannot stretch it.
    pic.set_halign(gtk::Align::Center);
    pic.set_valign(gtk::Align::Center);
    pic.set_can_shrink(true);
    pic.set_content_fit(gtk::ContentFit::Contain);
    pic.add_css_class("reaction-emoji-image");
    pic.upcast::<Widget>()
}

/// Add-reaction icon for the quick bar and reaction pills: a symbolic icon
/// at `icon_size`, boxed to the `emoji_size` of the emoji next to it.
pub fn load_add_reaction_widget(icon_size: i32, emoji_size: i32) -> Widget {
    let icon = Image::from_icon_name(ADD_REACTION_ICON);
    icon.set_pixel_size(icon_size);
    icon.set_size_request(emoji_size, emoji_size);
    icon.upcast::<Widget>()
}

/// Unicode emoji label whose glyph spans about `size` pixels, like a custom
/// emoji image of the same size.
fn unicode_emoji_label(text: &str, size: i32) -> Widget {
    let label = Label::new(Some(text));
    let attrs = gtk::pango::AttrList::new();
    attrs.insert(gtk::pango::AttrSize::new_size_absolute(
        crate::message_markup::emoji_font_px(size) * gtk::pango::SCALE,
    ));
    label.set_attributes(Some(&attrs));
    label.add_css_class("reaction-emoji-unicode");
    label.upcast()
}

/// Emoji widget for `clean_name` (falling back to `raw_name`) at `size` px.
pub fn resolve_reaction_emoji_widget(
    clean_name: &str,
    raw_name: &str,
    context: &MessageRenderContext,
    emoji_catalog: &crate::emoji::EmojiCatalog,
    size: i32,
) -> Widget {
    match emoji_catalog
        .resolve(clean_name)
        .or_else(|| emoji_catalog.resolve(raw_name))
    {
        Some(crate::emoji::EmojiValue::Unicode(ch)) => unicode_emoji_label(ch, size),
        Some(crate::emoji::EmojiValue::CustomImage(ref url)) => {
            if let Some(path) = crate::emoji_picker_window::resolve_custom_emoji_cached_file(url)
                .or_else(|| resolve_cached_asset_path(url, context))
            {
                load_custom_emoji_picture(&path, size)
            } else {
                let bin = adw::Bin::new();
                bin.set_size_request(size, size);
                bin.set_halign(gtk::Align::Center);
                bin.set_valign(gtk::Align::Center);
                let icon = Image::from_icon_name("image-missing-symbolic");
                icon.set_pixel_size(size);
                icon.add_css_class("reaction-emoji-image");
                bin.set_child(Some(&icon));

                let bin_weak = bin.downgrade();
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
                crate::emoji_picker_window::request_custom_emoji_file(url, move |path| {
                    let _ = tx.send(path);
                });
                glib::spawn_future_local(async move {
                    let Some(path) = rx.recv().await else {
                        return;
                    };
                    if let Some(bin) = bin_weak.upgrade() {
                        let pic = load_custom_emoji_picture(&path, size);
                        bin.set_child(Some(&pic));
                    }
                });

                bin.upcast()
            }
        }
        None => {
            if let Some(unicode) = emojis::get(clean_name).or_else(|| emojis::get(raw_name)) {
                unicode_emoji_label(unicode.as_str(), size)
            } else if !clean_name.is_ascii() {
                unicode_emoji_label(clean_name, size)
            } else {
                let icon = Image::from_icon_name("image-missing-symbolic");
                icon.set_pixel_size(size);
                icon.add_css_class("reaction-emoji-image");
                icon.upcast()
            }
        }
    }
}

pub fn build_reactions_widget(
    message: &SlackMessage,
    context: &MessageRenderContext,
    on_toggle_reaction: Option<&ToggleReactionCallback>,
) -> Option<adw::WrapBox> {
    let reactions = message.reactions.as_deref().filter(|r| !r.is_empty())?;
    register_timeline_css();
    let wrap_box = new_chip_wrap_box();
    wrap_box.add_css_class("reaction-row");

    let emoji_catalog = crate::emoji::EmojiCatalog::new(&context.custom_emojis);

    for r in reactions {
        let raw_name = r.name.as_deref().unwrap_or("reaction");
        let count = r.count.unwrap_or(1);
        let clean_name = raw_name.trim_matches(':');

        let emoji_widget = resolve_reaction_emoji_widget(
            clean_name,
            raw_name,
            context,
            &emoji_catalog,
            REACTION_EMOJI_SIZE,
        );

        let has_self = if let Some(ref my_id) = context.current_user_id {
            r.users.as_ref().is_some_and(|users| users.contains(my_id))
        } else {
            false
        };

        let box_widget = Box::new(Orientation::Horizontal, 3);
        box_widget.append(&emoji_widget);

        let label = Label::new(Some(&count.to_string()));
        box_widget.append(&label);

        let pill_button = Button::new();
        pill_button.set_focus_on_click(false);
        pill_button.set_child(Some(&box_widget));
        pill_button.add_css_class("reaction-pill");
        pill_button.add_css_class("flat");
        if has_self {
            pill_button.add_css_class("reaction-pill-active");
        }

        if let Some(cb) = on_toggle_reaction {
            let cb = cb.clone();
            let message_ts = message.ts.clone();
            let clean_name_str = clean_name.to_string();
            pill_button.connect_clicked(move |_| {
                cb(message_ts.clone(), clean_name_str.clone(), !has_self);
            });
        }

        let tooltip_text = if let Some(users) = &r.users {
            let reactor_names: Vec<&str> = users
                .iter()
                .filter_map(|user_id| context.user_names.get(user_id).map(|s| s.as_str()))
                .collect();
            if !reactor_names.is_empty() {
                format!(":{clean_name}: reacted by {}", reactor_names.join(", "))
            } else {
                format!(":{clean_name}:")
            }
        } else {
            format!(":{clean_name}:")
        };
        pill_button.set_tooltip_text(Some(&tooltip_text));

        pill_button.set_halign(gtk::Align::Start);
        pill_button.set_valign(gtk::Align::Center);
        wrap_box.append(&pill_button);
    }

    let add_pic = load_add_reaction_widget(ADD_REACTION_ICON_SIZE, REACTION_EMOJI_SIZE);
    let add_btn = Button::new();
    add_btn.set_focus_on_click(false);
    add_btn.set_child(Some(&add_pic));
    add_btn.add_css_class("reaction-pill");
    add_btn.add_css_class("flat");
    add_btn.set_tooltip_text(Some("Add reaction..."));
    add_btn.set_halign(gtk::Align::Start);
    add_btn.set_valign(gtk::Align::Center);

    if let Some(cb) = on_toggle_reaction {
        let weak_add_btn = add_btn.downgrade();
        let custom_emojis = context.custom_emojis.clone();
        let message_ts = message.ts.clone();
        let cb = cb.clone();

        add_btn.connect_clicked(move |_| {
            let Some(btn) = weak_add_btn.upgrade() else {
                return;
            };
            let cb = cb.clone();
            let message_ts = message_ts.clone();
            let picker = crate::emoji_picker_window::EmojiPickerWindow::new(
                &btn,
                &custom_emojis,
                move |selected_name| {
                    let clean = selected_name.trim().trim_matches(':');
                    if !clean.is_empty() {
                        cb(message_ts.clone(), clean.to_string(), true);
                    }
                },
            );
            picker.present();
        });
    }

    wrap_box.append(&add_btn);

    Some(wrap_box)
}
