/* application.rs
 *
 * Copyright 2026 Vincent van Adrighem
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <https://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib::variant::{StaticVariantType, ToVariant};
use gtk::{gio, glib};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::rc::Rc;
use std::time::Duration;

use crate::attention_settings::{self, TermListKind};
use crate::auth::AppTokenStore;
use crate::config::{self, VERSION};
use crate::realtime::{RealtimePhase, RealtimeStatus, RealtimeTransport};
use crate::shortcuts::APP_SHORTCUTS;
use crate::slack_link::{parse_slack_uri, SlackUri};
use crate::ConduitWindow;

const OPEN_CONVERSATION_ACTION: &str = "app.open-conversation";
const OPEN_THREAD_ACTION: &str = "app.open-thread";
const ABOUT_ICON_NAME: &str = config::APPLICATION_ID;
const ABOUT_LOGO_SIZE: i32 = 192;
const NOTIFICATION_LIFETIME: Duration = Duration::from_secs(10);
const MAX_EXTERNAL_SLACK_URIS: usize = 16;
const PIPELINE_COUNTER_SAMPLE_INTERVAL_SECONDS: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RealtimePreferencePresentation {
    subtitle: &'static str,
    status_label: &'static str,
    icon_name: &'static str,
    status_css_class: Option<&'static str>,
    show_app_token_row: bool,
}

/// Keeps `dialog` open while `row` holds an app token that was not applied,
/// and asks whether to save or discard it when the user closes the dialog.
fn guard_unsaved_app_token(dialog: &adw::PreferencesDialog, row: &adw::PasswordEntryRow) {
    let weak_dialog = dialog.downgrade();
    row.connect_changed(move |row| {
        if let Some(dialog) = weak_dialog.upgrade() {
            dialog.set_can_close(row.text().trim().is_empty());
        }
    });
    let weak_row = row.downgrade();
    dialog.connect_close_attempt(move |dialog| {
        let alert = adw::AlertDialog::builder()
            .heading(gettext("Save app token?"))
            .body(gettext(
                "The Socket Mode app token you entered has not been saved.",
            ))
            .default_response("save")
            .close_response("cancel")
            .build();
        alert.add_response("cancel", &gettext("Cancel"));
        alert.add_response("discard", &gettext("Discard"));
        alert.add_response("save", &gettext("Save"));
        alert.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        alert.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        let weak_dialog = dialog.downgrade();
        let weak_row = weak_row.clone();
        alert.connect_response(None, move |_, response| {
            if let (Some(dialog), Some(row)) = (weak_dialog.upgrade(), weak_row.upgrade()) {
                resolve_unsaved_app_token(response, &dialog, &row);
            }
        });
        alert.present(Some(dialog));
    });
}

/// Acts on the answer to the unsaved app token question. Saving goes through
/// the row's own apply handler, which clears the row only when the keyring
/// accepted the token, so a failed save keeps the dialog open.
fn resolve_unsaved_app_token(
    response: &str,
    dialog: &adw::PreferencesDialog,
    row: &adw::PasswordEntryRow,
) {
    match response {
        "discard" => row.set_text(""),
        "save" => row.emit_by_name::<()>("apply", &[]),
        _ => return,
    }
    if row.text().trim().is_empty() {
        dialog.close();
    }
}

fn realtime_preference_presentation(status: RealtimeStatus) -> RealtimePreferencePresentation {
    let browser_session = status.transport == Some(RealtimeTransport::BrowserSession);
    let (subtitle, status_label, icon_name, status_css_class) = match status.phase {
        RealtimePhase::Online if browser_session => (
            "Online using XOXC/XOXD",
            "Online",
            "network-wired-symbolic",
            Some("success"),
        ),
        RealtimePhase::Connecting if browser_session => (
            "Connecting using XOXC/XOXD...",
            "Connecting",
            "network-wireless-acquiring-symbolic",
            None,
        ),
        RealtimePhase::Reconnecting if browser_session => (
            "XOXC/XOXD connection interrupted; retrying...",
            "Offline",
            "network-wired-offline-symbolic",
            Some("warning"),
        ),
        RealtimePhase::Online => (
            "Online using Socket Mode",
            "Online",
            "network-wired-symbolic",
            Some("success"),
        ),
        RealtimePhase::Connecting => (
            "Connecting using Socket Mode...",
            "Connecting",
            "network-wireless-acquiring-symbolic",
            None,
        ),
        RealtimePhase::Reconnecting => (
            "Socket Mode connection interrupted; retrying...",
            "Offline",
            "network-wired-offline-symbolic",
            Some("warning"),
        ),
        RealtimePhase::ConfigurationError => (
            "Realtime configuration could not be loaded",
            "Unavailable",
            "dialog-warning-symbolic",
            Some("warning"),
        ),
        RealtimePhase::NotConfigured => (
            "No realtime connection is configured",
            "Not configured",
            "network-wired-offline-symbolic",
            None,
        ),
    };

    RealtimePreferencePresentation {
        subtitle,
        status_label,
        icon_name,
        status_css_class,
        show_app_token_row: !browser_session,
    }
}

fn realtime_group_description(
    status: RealtimeStatus,
    configured_by_environment: bool,
    stored_token: bool,
) -> &'static str {
    if status.transport == Some(RealtimeTransport::BrowserSession) {
        "Uses the imported Slack browser session; no app token is needed."
    } else if status.phase == RealtimePhase::ConfigurationError {
        "Socket Mode configuration could not be loaded. Check the app token and keyring."
    } else if configured_by_environment {
        "Socket Mode is configured by the desktop environment."
    } else if stored_token {
        "Socket Mode is configured. Enter a new xapp- token to replace it."
    } else {
        "Enter an xapp- token with connections:write, then restart Conduit."
    }
}

struct RealtimePreferenceWidgets<'a> {
    group: &'a adw::PreferencesGroup,
    status_row: &'a adw::ActionRow,
    status_label: &'a gtk::Label,
    status_icon: &'a gtk::Image,
    app_token_row: &'a adw::PasswordEntryRow,
}

#[derive(Debug, Clone, Copy)]
struct RealtimePreferenceConfiguration {
    configured_by_environment: bool,
    stored_token: bool,
}

fn update_realtime_preferences(
    window: &ConduitWindow,
    widgets: RealtimePreferenceWidgets<'_>,
    configuration: RealtimePreferenceConfiguration,
) {
    let status = window.realtime_status();
    let presentation = realtime_preference_presentation(status);
    widgets
        .status_row
        .set_subtitle(&gettext(presentation.subtitle));
    widgets
        .status_label
        .set_label(&gettext(presentation.status_label));
    widgets
        .status_icon
        .set_icon_name(Some(presentation.icon_name));
    for class in ["success", "warning", "error"] {
        widgets.status_label.remove_css_class(class);
    }
    if let Some(class) = presentation.status_css_class {
        widgets.status_label.add_css_class(class);
    }
    widgets
        .app_token_row
        .set_visible(presentation.show_app_token_row);
    widgets
        .group
        .set_description(Some(&gettext(realtime_group_description(
            status,
            configuration.configured_by_environment,
            configuration.stored_token,
        ))));
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NotificationSwitchSpec {
    key: &'static str,
    title: &'static str,
    subtitle: &'static str,
}

const NOTIFICATION_SWITCHES: [NotificationSwitchSpec; 4] = [
    NotificationSwitchSpec {
        key: config::NOTIFICATIONS_ENABLED_V1_KEY,
        title: "Desktop notifications",
        subtitle: "Show notifications for messages relevant to you.",
    },
    NotificationSwitchSpec {
        key: config::NOTIFICATIONS_DIRECT_MESSAGES_V1_KEY,
        title: "Direct messages",
        subtitle: "Notify for one-to-one and group direct messages.",
    },
    NotificationSwitchSpec {
        key: config::NOTIFICATIONS_MENTIONS_AND_NAMES_V1_KEY,
        title: "Mentions and names",
        subtitle: "Notify for Slack mentions and your configured names or aliases.",
    },
    NotificationSwitchSpec {
        key: config::NOTIFICATIONS_THREAD_REPLIES_V1_KEY,
        title: "Thread replies",
        subtitle: "Notify for replies to threads you started, joined, or follow.",
    },
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct NotificationTermSpec {
    key: &'static str,
    title: &'static str,
    editor_body: &'static str,
    empty_subtitle: &'static str,
    singular_subtitle: &'static str,
    plural_subtitle: &'static str,
    kind: TermListKind,
}

const NOTIFICATION_TERM_LISTS: [NotificationTermSpec; 2] = [
    NotificationTermSpec {
        key: config::NOTIFICATIONS_NAMES_AND_ALIASES_V1_KEY,
        title: "Names and aliases",
        editor_body: "Enter one name or alias per line. A leading @ is optional.",
        empty_subtitle: "No names or aliases",
        singular_subtitle: "1 name or alias",
        plural_subtitle: "names or aliases",
        kind: TermListKind::Aliases,
    },
    NotificationTermSpec {
        key: config::NOTIFICATIONS_KEYWORDS_V1_KEY,
        title: "Keywords and phrases",
        editor_body: "Enter one keyword or phrase per line.",
        empty_subtitle: "No keywords or phrases",
        singular_subtitle: "1 keyword or phrase",
        plural_subtitle: "keywords or phrases",
        kind: TermListKind::Keywords,
    },
];

fn notification_term_subtitle(spec: NotificationTermSpec, count: usize) -> String {
    match count {
        0 => gettext(spec.empty_subtitle),
        1 => gettext(spec.singular_subtitle),
        count => format!("{count} {}", gettext(spec.plural_subtitle)),
    }
}

const MASTER_NOTIFICATION_DEPENDENCIES: &[&str] = &[config::NOTIFICATIONS_ENABLED_V1_KEY];
const NAME_NOTIFICATION_DEPENDENCIES: &[&str] = &[
    config::NOTIFICATIONS_ENABLED_V1_KEY,
    config::NOTIFICATIONS_MENTIONS_AND_NAMES_V1_KEY,
];

fn notification_term_count(settings: &gio::Settings, spec: NotificationTermSpec) -> usize {
    let preferences = attention_settings::load(settings);
    match spec.kind {
        TermListKind::Aliases => preferences.names_and_aliases.len(),
        TermListKind::Keywords => preferences.keywords.len(),
    }
}

fn update_notification_control_sensitivity(
    settings: &gio::Settings,
    control: &gtk::Widget,
    writable_key: &str,
    enabled_keys: &[&str],
) {
    control.set_sensitive(
        settings.is_writable(writable_key) && enabled_keys.iter().all(|key| settings.boolean(key)),
    );
}

fn bind_notification_control_sensitivity(
    settings: &gio::Settings,
    control: &gtk::Widget,
    writable_key: &'static str,
    enabled_keys: &'static [&'static str],
) {
    update_notification_control_sensitivity(settings, control, writable_key, enabled_keys);
    for enabled_key in enabled_keys {
        let weak_control = control.downgrade();
        settings.connect_changed(Some(enabled_key), move |settings, _| {
            if let Some(control) = weak_control.upgrade() {
                update_notification_control_sensitivity(
                    settings,
                    &control,
                    writable_key,
                    enabled_keys,
                );
            }
        });
    }
    let weak_control = control.downgrade();
    settings.connect_writable_changed(Some(writable_key), move |settings, _| {
        if let Some(control) = weak_control.upgrade() {
            update_notification_control_sensitivity(settings, &control, writable_key, enabled_keys);
        }
    });
}

const MIN_TEXT_SCALE: i32 = 70;
const MAX_TEXT_SCALE: i32 = 150;

fn change_text_scale(delta: i32) {
    adjust_text_scale(
        &gio::Settings::new(config::APPLICATION_ID),
        config::MESSAGE_TEXT_SCALE,
        delta,
    );
}

fn adjust_text_scale(settings: &gio::Settings, key: &str, delta: i32) {
    if delta == 0 {
        settings.reset(key);
        return;
    }
    let scale = settings.int(key);
    let next = (scale + delta).clamp(MIN_TEXT_SCALE, MAX_TEXT_SCALE);
    if next != scale && settings.set_int(key, next).is_err() {
        glib::g_warning!("conduit", "Could not save text size");
    }
}

fn text_size_row(settings: &gio::Settings, key: &'static str) -> adw::ActionRow {
    let interface = key == config::INTERFACE_TEXT_SCALE;
    let (title, subtitle) = if interface {
        (
            gettext("Interface font size"),
            gettext("Sidebar, menus and controls"),
        )
    } else {
        (
            gettext("Message text size"),
            gettext("Channels, direct messages and threads"),
        )
    };
    let row = adw::ActionRow::builder()
        .title(&title)
        .subtitle(subtitle)
        .build();
    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    controls.add_css_class("linked");
    controls.set_valign(gtk::Align::Center);
    let smaller = gtk::Button::from_icon_name("list-remove-symbolic");
    let reset = gtk::Button::new();
    let larger = gtk::Button::from_icon_name("list-add-symbolic");
    for (button, delta, label) in [
        (
            &smaller,
            -5,
            if interface {
                gettext("Decrease interface font size")
            } else {
                gettext("Decrease message text size")
            },
        ),
        (
            &reset,
            0,
            if interface {
                gettext("Reset interface font size to 100%")
            } else {
                gettext("Reset message text size to 100%")
            },
        ),
        (
            &larger,
            5,
            if interface {
                gettext("Increase interface font size")
            } else {
                gettext("Increase message text size")
            },
        ),
    ] {
        let settings = settings.clone();
        button.connect_clicked(move |_| adjust_text_scale(&settings, key, delta));
        button.set_tooltip_text(Some(&label));
        button.update_property(&[gtk::accessible::Property::Label(&label)]);
        controls.append(button);
    }
    reset.set_width_request(78);
    settings
        .bind(key, &reset, "label")
        .get_only()
        .mapping(|value, _| Some(format!("{}%", value.get::<i32>()?).to_value()))
        .build();
    for (button, limit) in [(&smaller, MIN_TEXT_SCALE), (&larger, MAX_TEXT_SCALE)] {
        settings
            .bind(key, button, "sensitive")
            .get_only()
            .mapping(move |value, _| Some((value.get::<i32>()? != limit).to_value()))
            .build();
    }
    row.add_suffix(&controls);
    row
}

fn notification_preferences_group(
    settings: &gio::Settings,
    window: &ConduitWindow,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Notifications"))
        .description(gettext(
            "Matching ignores case and accents, uses complete words or phrases, and keeps punctuation significant.",
        ))
        .build();

    let mut dependent_rows = Vec::<(gtk::Widget, &'static str, &'static [&'static str])>::new();
    for spec in NOTIFICATION_SWITCHES {
        let row = adw::SwitchRow::builder()
            .title(gettext(spec.title))
            .subtitle(gettext(spec.subtitle))
            .active(settings.boolean(spec.key))
            .build();
        let binding = settings.bind(spec.key, &row, "active");
        if spec.key == config::NOTIFICATIONS_ENABLED_V1_KEY {
            binding.build();
        } else {
            binding.no_sensitivity().build();
            dependent_rows.push((
                row.clone().upcast(),
                spec.key,
                MASTER_NOTIFICATION_DEPENDENCIES,
            ));
        }
        group.add(&row);
    }

    for spec in NOTIFICATION_TERM_LISTS {
        let count = notification_term_count(settings, spec);
        let row = adw::ActionRow::builder()
            .title(gettext(spec.title))
            .subtitle(notification_term_subtitle(spec, count))
            .build();
        let edit = gtk::Button::with_label(&gettext("Edit"));
        edit.set_valign(gtk::Align::Center);
        let edit_accessible_label = format!("{}: {}", gettext("Edit"), gettext(spec.title));
        edit.update_property(&[gtk::accessible::Property::Label(&edit_accessible_label)]);
        row.add_suffix(&edit);
        row.set_activatable_widget(Some(&edit));
        let enabled_keys = if spec.kind == TermListKind::Aliases {
            NAME_NOTIFICATION_DEPENDENCIES
        } else {
            MASTER_NOTIFICATION_DEPENDENCIES
        };
        dependent_rows.push((row.clone().upcast(), spec.key, enabled_keys));

        let weak_row = row.downgrade();
        settings.connect_changed(Some(spec.key), move |settings, _| {
            if let Some(row) = weak_row.upgrade() {
                row.set_subtitle(&notification_term_subtitle(
                    spec,
                    notification_term_count(settings, spec),
                ));
            }
        });
        let weak_settings = settings.downgrade();
        let weak_window = window.downgrade();
        edit.connect_clicked(move |_| {
            if let (Some(window), Some(settings)) = (weak_window.upgrade(), weak_settings.upgrade())
            {
                present_notification_term_editor(&window, &settings, spec);
            }
        });
        group.add(&row);
    }

    for (row, writable_key, enabled_keys) in dependent_rows {
        bind_notification_control_sensitivity(settings, &row, writable_key, enabled_keys);
    }
    group
}

fn present_notification_term_editor(
    window: &ConduitWindow,
    settings: &gio::Settings,
    spec: NotificationTermSpec,
) {
    let text_view = gtk::TextView::builder()
        .wrap_mode(gtk::WrapMode::WordChar)
        .accepts_tab(false)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build();
    let editor_accessible_label = gettext(spec.title);
    let editor_accessible_description = gettext(spec.editor_body);
    text_view.update_property(&[
        gtk::accessible::Property::Label(&editor_accessible_label),
        gtk::accessible::Property::Description(&editor_accessible_description),
    ]);
    let stored = settings
        .strv(spec.key)
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    text_view
        .buffer()
        .set_text(&attention_settings::format_term_lines(&stored));

    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(160)
        .max_content_height(320)
        .child(&text_view)
        .build();
    scrolled.add_css_class("card");
    let error = gtk::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    error.add_css_class("error");
    error.set_accessible_role(gtk::AccessibleRole::Alert);
    text_view.update_relation(&[gtk::accessible::Relation::ErrorMessage(&[
        error.upcast_ref()
    ])]);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&scrolled);
    content.append(&error);

    let dialog = adw::AlertDialog::builder()
        .heading(gettext(spec.title))
        .body(gettext(spec.editor_body))
        .extra_child(&content)
        .default_response("save")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", &gettext("Cancel"));
    dialog.add_response("save", &gettext("Save"));
    dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);

    update_notification_term_validation(&dialog, &error, &text_view, spec.kind);
    let weak_dialog = dialog.downgrade();
    let weak_error = error.downgrade();
    let weak_text_view = text_view.downgrade();
    text_view.buffer().connect_changed(move |buffer| {
        if let (Some(dialog), Some(error), Some(text_view)) = (
            weak_dialog.upgrade(),
            weak_error.upgrade(),
            weak_text_view.upgrade(),
        ) {
            debug_assert_eq!(buffer, &text_view.buffer());
            update_notification_term_validation(&dialog, &error, &text_view, spec.kind);
        }
    });

    let settings = settings.clone();
    let buffer = text_view.buffer();
    dialog.connect_response(Some("save"), move |_, _| {
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let Ok(terms) = attention_settings::parse_term_lines(&text, spec.kind) else {
            return;
        };
        if settings.set_strv(spec.key, terms).is_err() {
            crate::debug::log(
                "settings",
                "NotificationPreferenceSaveFailed reason=settings_write",
            );
        }
    });
    dialog.present(Some(window));
    text_view.grab_focus();
}

fn update_notification_term_validation(
    dialog: &adw::AlertDialog,
    error: &gtk::Label,
    text_view: &gtk::TextView,
    kind: TermListKind,
) {
    let buffer = text_view.buffer();
    let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
    match attention_settings::parse_term_lines(&text, kind) {
        Ok(_) => {
            error.set_visible(false);
            text_view.update_state(&[gtk::accessible::State::Invalid(
                gtk::AccessibleInvalidState::False,
            )]);
            dialog.set_response_enabled("save", true);
        }
        Err(problem) => {
            error.set_label(&gettext(problem.message()));
            error.set_visible(true);
            text_view.update_state(&[gtk::accessible::State::Invalid(
                gtk::AccessibleInvalidState::True,
            )]);
            dialog.set_response_enabled("save", false);
        }
    }
}

fn application_flags() -> gio::ApplicationFlags {
    gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::HANDLES_OPEN
}

fn parse_external_slack_uris<I>(values: I) -> Vec<SlackUri>
where
    I: IntoIterator<Item = String>,
{
    values
        .into_iter()
        .filter_map(|value| {
            let parsed = parse_slack_uri(&value);
            if value.starts_with("slack:") {
                crate::debug::log("links", &slack_uri_for_log(&value, parsed.is_ok()));
            }
            parsed.ok()
        })
        .take(MAX_EXTERNAL_SLACK_URIS)
        .collect()
}

/// Action and parameter names only: enough to learn undocumented link shapes.
fn slack_uri_for_log(value: &str, parsed: bool) -> String {
    let Ok(url) = url::Url::parse(value) else {
        return format!("slack_uri unparsable parsed={parsed}");
    };
    let keys = url
        .query_pairs()
        .map(|(key, _)| key.into_owned())
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "slack_uri action={} params={keys} parsed={parsed}",
        url.host_str().unwrap_or_default()
    )
}

fn command_line_slack_uris(arguments: Vec<OsString>) -> Vec<SlackUri> {
    parse_external_slack_uris(
        arguments
            .into_iter()
            .skip(1)
            .filter_map(|argument| argument.into_string().ok()),
    )
}

fn record_test_slack_uri_opened() {
    let Some(path) = std::env::var_os("CONDUIT_TEST_OPEN_SLACK_URI_FILE") else {
        return;
    };
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    let _ = writeln!(file, "opened");
}

fn resize_about_logo(dialog: &adw::AboutDialog) -> bool {
    let mut widgets = vec![dialog.clone().upcast::<gtk::Widget>()];
    while let Some(widget) = widgets.pop() {
        if let Ok(image) = widget.clone().downcast::<gtk::Image>() {
            if image.icon_name().as_deref() == Some(ABOUT_ICON_NAME) {
                image.set_pixel_size(ABOUT_LOGO_SIZE);
                return true;
            }
        }

        let mut child = widget.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            widgets.push(current);
        }
    }
    false
}

fn conversation_notification_id(workspace_id: &str, channel_id: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(workspace_id.as_bytes());
    digest.update([0]);
    digest.update(channel_id.as_bytes());
    format!("message:{:x}", digest.finalize())
}

fn huddle_notification_id(workspace_id: &str, call_id: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(workspace_id.as_bytes());
    digest.update([0]);
    digest.update(call_id.as_bytes());
    format!("huddle:{:x}", digest.finalize())
}

fn huddle_notification_content() -> (&'static str, &'static str) {
    ("Slack huddle available", "Open Conduit to view details.")
}

fn conversation_target_variant(workspace_id: &str, channel_id: &str) -> glib::Variant {
    (workspace_id, channel_id).to_variant()
}

fn conversation_target_from_variant(target: &glib::Variant) -> Option<(String, String)> {
    let (workspace_id, channel_id) = target.get::<(String, String)>()?;
    let workspace_id = workspace_id.trim();
    let channel_id = channel_id.trim();
    (!workspace_id.is_empty() && !channel_id.is_empty())
        .then(|| (workspace_id.to_string(), channel_id.to_string()))
}

fn thread_target_variant(workspace_id: &str, channel_id: &str, thread_ts: &str) -> glib::Variant {
    (workspace_id, channel_id, thread_ts).to_variant()
}

fn thread_target_from_variant(target: &glib::Variant) -> Option<(String, String, String)> {
    let (workspace_id, channel_id, thread_ts) = target.get::<(String, String, String)>()?;
    let workspace_id = workspace_id.trim();
    let channel_id = channel_id.trim();
    let thread_ts = thread_ts.trim();
    (!workspace_id.is_empty() && !channel_id.is_empty() && !thread_ts.is_empty()).then(|| {
        (
            workspace_id.to_string(),
            channel_id.to_string(),
            thread_ts.to_string(),
        )
    })
}

mod imp {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Debug, Default)]
    pub struct ConduitApplication {
        search_provider_registration: RefCell<Option<gio::RegistrationId>>,
        debug_enabled: Cell<bool>,
        pipeline_counter_sampler: RefCell<Option<glib::SourceId>>,
        notification_generations: RefCell<HashMap<String, u64>>,
        next_notification_generation: Cell<u64>,
    }

    impl ConduitApplication {
        pub(super) fn set_debug_enabled(&self, enabled: bool) {
            self.debug_enabled.set(enabled);
            if enabled {
                if self.pipeline_counter_sampler.borrow().is_some() {
                    return;
                }
                let weak_application = self.obj().downgrade();
                let mut baseline = crate::debug::pipeline_counter_snapshot();
                let source = glib::timeout_add_seconds_local(
                    PIPELINE_COUNTER_SAMPLE_INTERVAL_SECONDS,
                    move || {
                        let Some(application) = weak_application.upgrade() else {
                            return glib::ControlFlow::Break;
                        };
                        let imp = application.imp();
                        if !imp.debug_enabled() {
                            imp.pipeline_counter_sampler.borrow_mut().take();
                            return glib::ControlFlow::Break;
                        }
                        baseline = crate::debug::trace_pipeline_counter_sample(
                            baseline,
                            u64::from(PIPELINE_COUNTER_SAMPLE_INTERVAL_SECONDS),
                        );
                        glib::ControlFlow::Continue
                    },
                );
                self.pipeline_counter_sampler.replace(Some(source));
            } else if let Some(source) = self.pipeline_counter_sampler.borrow_mut().take() {
                source.remove();
            }
        }

        pub(super) fn debug_enabled(&self) -> bool {
            self.debug_enabled.get()
        }

        pub(super) fn register_notification(&self, id: &str) -> u64 {
            let generation = self.next_notification_generation.get().saturating_add(1);
            self.next_notification_generation.set(generation);
            self.notification_generations
                .borrow_mut()
                .insert(id.to_string(), generation);
            generation
        }

        pub(super) fn forget_notification_if_current(&self, id: &str, generation: u64) -> bool {
            let mut generations = self.notification_generations.borrow_mut();
            if generations.get(id) != Some(&generation) {
                return false;
            }
            generations.remove(id);
            true
        }

        pub(super) fn forget_notification(&self, id: &str) {
            self.notification_generations.borrow_mut().remove(id);
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConduitApplication {
        const NAME: &'static str = "ConduitApplication";
        type Type = super::ConduitApplication;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for ConduitApplication {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.setup_options();
            obj.setup_gactions();
        }
    }

    impl ApplicationImpl for ConduitApplication {
        fn dbus_register(
            &self,
            connection: &gio::DBusConnection,
            object_path: &str,
        ) -> Result<(), glib::Error> {
            self.parent_dbus_register(connection, object_path)?;
            let registration =
                crate::gnome_search_provider::register(connection, self.obj().as_ref())?;
            self.search_provider_registration
                .borrow_mut()
                .replace(registration);
            Ok(())
        }

        fn dbus_unregister(&self, connection: &gio::DBusConnection, object_path: &str) {
            if let Some(registration) = self.search_provider_registration.borrow_mut().take() {
                let _ = connection.unregister_object(registration);
            }
            self.parent_dbus_unregister(connection, object_path);
        }

        // We connect to the activate callback to create a window when the application
        // has been launched. Additionally, this callback notifies us when the user
        // tries to launch a "second instance" of the application. When they try
        // to do that, we'll just present any existing window.
        fn activate(&self) {
            let application = self.obj();
            crate::debug::set_enabled(self.debug_enabled());
            application.present_window(false, false);
        }

        fn command_line(&self, command_line: &gio::ApplicationCommandLine) -> glib::ExitCode {
            let application = self.obj();
            let options = command_line.options_dict();
            let connect = options.contains("connect");
            let debug = options.contains("debug");
            let debug_auth = debug || options.contains("debug-auth");
            crate::debug::set_enabled(debug);
            self.set_debug_enabled(debug);
            crate::debug::log("app", "debug logging enabled");
            application.present_slack_uris(
                connect,
                debug_auth,
                command_line_slack_uris(command_line.arguments()),
            );
            0.into()
        }

        fn open(&self, files: &[gio::File], _hint: &str) {
            let uris =
                parse_external_slack_uris(files.iter().map(|file| file.uri().as_str().to_string()));
            self.obj().present_slack_uris(false, false, uris);
        }

        fn shutdown(&self) {
            self.set_debug_enabled(false);
            self.obj().flush_active_window_state();
            self.parent_shutdown();
        }
    }

    impl GtkApplicationImpl for ConduitApplication {}
    impl AdwApplicationImpl for ConduitApplication {}
}

glib::wrapper! {
    pub struct ConduitApplication(ObjectSubclass<imp::ConduitApplication>)
        @extends gio::Application, gtk::Application, adw::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl ConduitApplication {
    pub fn new(application_id: &str) -> Self {
        glib::Object::builder()
            .property("application-id", application_id)
            .property("flags", application_flags())
            .property("resource-base-path", "/eu/vanadrighem/conduit")
            .build()
    }

    fn setup_gactions(&self) {
        let quit_action = gio::ActionEntry::builder("quit")
            .activate(move |app: &Self, _, _| app.quit())
            .build();
        let shortcuts_action = gio::ActionEntry::builder("shortcuts")
            .activate(move |app: &Self, _, _| app.show_shortcuts())
            .build();
        let preferences_action = gio::ActionEntry::builder("preferences")
            .activate(move |app: &Self, _, _| app.show_preferences())
            .build();
        let about_action = gio::ActionEntry::builder("about")
            .activate(move |app: &Self, _, _| app.show_about())
            .build();
        let open_conversation_action = gio::ActionEntry::builder("open-conversation")
            .parameter_type(Some(<(String, String)>::static_variant_type().as_ref()))
            .activate(move |app: &Self, _, target| {
                let Some((workspace_id, channel_id)) =
                    target.and_then(conversation_target_from_variant)
                else {
                    return;
                };
                app.present_conversation_target(workspace_id, channel_id);
            })
            .build();
        let open_thread_action = gio::ActionEntry::builder("open-thread")
            .parameter_type(Some(
                <(String, String, String)>::static_variant_type().as_ref(),
            ))
            .activate(move |app: &Self, _, target| {
                let Some((workspace_id, channel_id, thread_ts)) =
                    target.and_then(thread_target_from_variant)
                else {
                    return;
                };
                app.present_notification_target(workspace_id, channel_id, Some(thread_ts));
            })
            .build();
        self.add_action_entries([
            gio::ActionEntry::builder("smaller-text")
                .activate(|_: &Self, _, _| change_text_scale(-5))
                .build(),
            gio::ActionEntry::builder("larger-text")
                .activate(|_: &Self, _, _| change_text_scale(5))
                .build(),
            gio::ActionEntry::builder("reset-text")
                .activate(|_: &Self, _, _| change_text_scale(0))
                .build(),
            quit_action,
            shortcuts_action,
            preferences_action,
            about_action,
            open_conversation_action,
            open_thread_action,
        ]);
        for shortcut in APP_SHORTCUTS {
            self.set_accels_for_action(shortcut.action, shortcut.accelerators);
        }
    }

    fn setup_options(&self) {
        self.add_main_option(
            "connect",
            glib::Char::from(b'c'),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            "Open the Slack workspace connection flow",
            None,
        );
        self.add_main_option(
            "debug",
            glib::Char::from(b'd'),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            "Print renderer and Slack loading diagnostics to stderr",
            None,
        );
        self.add_main_option(
            "debug-auth",
            glib::Char::from(b'\0'),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            "Print Slack OAuth diagnostics to stderr",
            None,
        );
        self.add_main_option(
            "low-memory",
            glib::Char::from(b'\0'),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            "Enable low-memory mode for this launch",
            None,
        );
        self.add_main_option(
            "no-low-memory",
            glib::Char::from(b'\0'),
            glib::OptionFlags::NONE,
            glib::OptionArg::None,
            "Disable low-memory mode for this launch",
            None,
        );
    }

    fn present_window(&self, connect: bool, debug_auth: bool) -> ConduitWindow {
        self.configure_icon_theme();

        let window = self
            .active_window()
            .and_then(|window| window.downcast::<ConduitWindow>().ok())
            .unwrap_or_else(|| ConduitWindow::new(self));
        window.set_auth_debug(debug_auth);
        if connect {
            window.show_connect_requested();
        }
        window.present();
        window
    }

    fn present_slack_uris(&self, connect: bool, debug_auth: bool, uris: Vec<SlackUri>) {
        let window = self.present_window(connect, debug_auth);
        for uri in uris {
            if window.open_slack_uri(uri) {
                record_test_slack_uri_opened();
            }
        }
    }

    fn flush_active_window_state(&self) {
        if let Some(window) = self
            .active_window()
            .and_then(|window| window.downcast::<ConduitWindow>().ok())
        {
            window.flush_persistent_state();
        }
    }

    fn present_conversation_target(&self, workspace_id: String, channel_id: String) {
        self.present_notification_target(workspace_id, channel_id, None);
    }

    fn present_notification_target(
        &self,
        workspace_id: String,
        channel_id: String,
        thread_ts: Option<String>,
    ) {
        let window = self.present_window(false, false);
        if window.open_notification_target(
            workspace_id.clone(),
            channel_id.clone(),
            thread_ts.clone(),
        ) {
            if let Some(path) = std::env::var_os("CONDUIT_TEST_OPEN_TARGET_FILE") {
                let mut target = serde_json::json!({
                    "workspace_id": workspace_id,
                    "channel_id": channel_id,
                });
                if let Some(thread_ts) = thread_ts {
                    target["thread_ts"] = serde_json::Value::String(thread_ts);
                }
                let _ = std::fs::write(path, target.to_string());
            }
        }
    }

    pub(crate) fn send_conversation_notification(
        &self,
        workspace_id: &str,
        channel_id: &str,
        title: &str,
        body: &str,
        thread_ts: Option<&str>,
    ) {
        let notification = gio::Notification::new(title);
        notification.set_body(Some(body));
        notification.set_priority(gio::NotificationPriority::Normal);
        if let Some(thread_ts) = thread_ts {
            let target = thread_target_variant(workspace_id, channel_id, thread_ts);
            notification.set_default_action_and_target_value(OPEN_THREAD_ACTION, Some(&target));
        } else {
            let target = conversation_target_variant(workspace_id, channel_id);
            notification
                .set_default_action_and_target_value(OPEN_CONVERSATION_ACTION, Some(&target));
        }
        let id = conversation_notification_id(workspace_id, channel_id);
        let generation = self.imp().register_notification(&id);
        self.send_notification(Some(&id), &notification);

        let application = self.downgrade();
        glib::timeout_add_local_once(NOTIFICATION_LIFETIME, move || {
            let Some(application) = application.upgrade() else {
                return;
            };
            if application
                .imp()
                .forget_notification_if_current(&id, generation)
            {
                application.withdraw_notification(&id);
            }
        });
    }

    pub(crate) fn withdraw_conversation_notification(&self, workspace_id: &str, channel_id: &str) {
        let id = conversation_notification_id(workspace_id, channel_id);
        self.imp().forget_notification(&id);
        self.withdraw_notification(&id);
    }

    pub(crate) fn send_huddle_notification(
        &self,
        workspace_id: &str,
        channel_id: &str,
        call_id: &str,
    ) {
        let (title, body) = huddle_notification_content();
        let notification = gio::Notification::new(&gettext(title));
        notification.set_body(Some(&gettext(body)));
        notification.set_priority(gio::NotificationPriority::Normal);
        let target = conversation_target_variant(workspace_id, channel_id);
        notification.set_default_action_and_target_value(OPEN_CONVERSATION_ACTION, Some(&target));
        let id = huddle_notification_id(workspace_id, call_id);
        self.imp().register_notification(&id);
        self.send_notification(Some(&id), &notification);
    }

    pub(crate) fn withdraw_huddle_notification(&self, workspace_id: &str, call_id: &str) {
        let id = huddle_notification_id(workspace_id, call_id);
        self.imp().forget_notification(&id);
        self.withdraw_notification(&id);
    }

    fn configure_icon_theme(&self) {
        let Some(display) = gtk::gdk::Display::default() else {
            return;
        };

        let icon_theme = gtk::IconTheme::for_display(&display);
        icon_theme.add_resource_path("/eu/vanadrighem/conduit/icons");
        icon_theme.add_resource_path("/eu/vanadrighem/conduit/icons/hicolor");
    }

    fn show_shortcuts(&self) {
        let Some(window) = self.active_window() else {
            return;
        };
        let builder = gtk::Builder::from_resource("/eu/vanadrighem/conduit/shortcuts-dialog.ui");
        if let Some(dialog) = builder.object::<gtk::ShortcutsWindow>("shortcuts_dialog") {
            dialog.set_transient_for(Some(&window));
            dialog.present();
        }
    }

    fn show_preferences(&self) {
        let Some(window) = self
            .active_window()
            .and_then(|window| window.downcast::<ConduitWindow>().ok())
        else {
            return;
        };

        let settings = gio::Settings::new(config::APPLICATION_ID);
        let notifications_group = notification_preferences_group(&settings, &window);

        let realtime_row = adw::PasswordEntryRow::builder()
            .title("Socket Mode app token")
            .show_apply_button(true)
            .build();
        let configured_by_environment = config::slack_app_token().is_some();
        realtime_row.set_sensitive(!configured_by_environment);
        let stored_token = (window.realtime_status().transport
            != Some(RealtimeTransport::BrowserSession))
            && AppTokenStore.load().ok().flatten().is_some();
        let realtime_status_row = adw::ActionRow::builder().title("Connection").build();
        let realtime_status_label = gtk::Label::new(None);
        realtime_status_label.set_valign(gtk::Align::Center);
        let realtime_status_icon = gtk::Image::new();
        let realtime_status_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        realtime_status_box.set_valign(gtk::Align::Center);
        realtime_status_box.append(&realtime_status_label);
        realtime_status_box.append(&realtime_status_icon);
        realtime_status_row.add_suffix(&realtime_status_box);

        let realtime_group = adw::PreferencesGroup::builder()
            .title("Realtime updates")
            .build();
        realtime_group.add(&realtime_status_row);
        realtime_group.add(&realtime_row);
        update_realtime_preferences(
            &window,
            RealtimePreferenceWidgets {
                group: &realtime_group,
                status_row: &realtime_status_row,
                status_label: &realtime_status_label,
                status_icon: &realtime_status_icon,
                app_token_row: &realtime_row,
            },
            RealtimePreferenceConfiguration {
                configured_by_environment,
                stored_token,
            },
        );

        let sign_out_row = adw::ActionRow::builder()
            .title("Sign out")
            .subtitle("Remove the stored Slack session from this device.")
            .build();
        let sign_out_button = gtk::Button::with_label("Sign out");
        sign_out_button.add_css_class("destructive-action");
        sign_out_button.set_valign(gtk::Align::Center);
        sign_out_row.add_suffix(&sign_out_button);
        let account_group = adw::PreferencesGroup::builder().title("Account").build();
        account_group.add(&sign_out_row);

        let page = adw::PreferencesPage::builder()
            .title("Preferences")
            .icon_name("view-list-symbolic")
            .build();
        let reading = adw::PreferencesGroup::builder()
            .title(gettext("Reading"))
            .build();
        reading.add(&text_size_row(&settings, config::INTERFACE_TEXT_SCALE));
        reading.add(&text_size_row(&settings, config::MESSAGE_TEXT_SCALE));
        let preview = gtk::Label::builder()
            .label(gettext(
                "The new designs are ready. Can we review them together?",
            ))
            .wrap(true)
            .xalign(0.0)
            .margin_top(14)
            .margin_bottom(14)
            .margin_start(16)
            .margin_end(16)
            .build();
        preview.add_css_class("document");
        preview.add_css_class("message-size-preview");
        let sample = adw::PreferencesRow::builder()
            .child(&preview)
            .activatable(false)
            .selectable(false)
            .build();
        reading.add(&sample);

        page.add(&reading);
        page.add(&notifications_group);
        page.add(&realtime_group);
        page.add(&account_group);

        let dialog = adw::PreferencesDialog::builder()
            .title("Preferences")
            .build();
        let marker = config::low_memory_marker();
        let memory_group = adw::PreferencesGroup::builder()
            .title(gettext("Memory"))
            .build();
        let memory = adw::SwitchRow::builder()
            .title(gettext("Low-memory mode"))
            .subtitle(gettext(
                "Uses smaller caches and may slow scrolling. Takes effect on the next start.",
            ))
            .active(marker.is_file())
            .build();
        let weak_dialog = dialog.downgrade();
        memory.connect_active_notify(move |row| {
            if row.is_active() == marker.is_file() {
                return;
            }
            if let Err(error) = config::save_low_memory(&marker, row.is_active()) {
                row.set_active(marker.is_file());
                if let Some(dialog) = weak_dialog.upgrade() {
                    dialog.add_toast(adw::Toast::new(&error.to_string()));
                }
            }
        });
        memory_group.add(&memory);
        page.add(&memory_group);
        let realtime_group_for_status = realtime_group.clone();
        let realtime_status_row_for_status = realtime_status_row.clone();
        let realtime_status_label_for_status = realtime_status_label.clone();
        let realtime_status_icon_for_status = realtime_status_icon.clone();
        let realtime_row_for_status = realtime_row.clone();
        let status_handler = Rc::new(RefCell::new(Some(window.connect_realtime_status_changed(
            move |window| {
                update_realtime_preferences(
                    window,
                    RealtimePreferenceWidgets {
                        group: &realtime_group_for_status,
                        status_row: &realtime_status_row_for_status,
                        status_label: &realtime_status_label_for_status,
                        status_icon: &realtime_status_icon_for_status,
                        app_token_row: &realtime_row_for_status,
                    },
                    RealtimePreferenceConfiguration {
                        configured_by_environment,
                        stored_token,
                    },
                );
            },
        ))));
        let weak_status_window = window.downgrade();
        let status_handler_on_close = Rc::clone(&status_handler);
        dialog.connect_closed(move |_| {
            if let (Some(window), Some(handler)) = (
                weak_status_window.upgrade(),
                status_handler_on_close.borrow_mut().take(),
            ) {
                window.disconnect(handler);
            }
        });
        let weak_dialog = dialog.downgrade();
        realtime_row.connect_apply(move |row| {
            let result = AppTokenStore.save(row.text().as_str());
            let Some(dialog) = weak_dialog.upgrade() else {
                return;
            };
            match result {
                Ok(()) => {
                    row.set_text("");
                    dialog.add_toast(adw::Toast::new(
                        "App token saved. Restart Conduit to enable realtime updates.",
                    ));
                }
                Err(error) => dialog.add_toast(adw::Toast::new(&error.to_string())),
            }
        });
        guard_unsaved_app_token(&dialog, &realtime_row);
        let weak_dialog = dialog.downgrade();
        let weak_window = window.downgrade();
        sign_out_button.connect_clicked(move |_| {
            if let Some(dialog) = weak_dialog.upgrade() {
                // Signing out discards an app token that was not applied.
                dialog.force_close();
            }
            if let Some(window) = weak_window.upgrade() {
                let _ = gtk::prelude::WidgetExt::activate_action(&window, "win.sign-out", None);
            }
        });
        dialog.add(&page);
        dialog.present(Some(&window));
    }

    fn show_about(&self) {
        let Some(window) = self.active_window() else {
            return;
        };
        let about = adw::AboutDialog::builder()
            .application_name("Conduit")
            .application_icon(ABOUT_ICON_NAME)
            .developer_name("Vincent van Adrighem")
            .version(VERSION)
            .developers(vec!["Vincent van Adrighem"])
            // Translators: Replace "translator-credits" with your name/username, and optionally an email or URL.
            .translator_credits(gettext("translator-credits"))
            .copyright("© 2026 Vincent van Adrighem")
            .build();
        // The dialog's internal widget tree is populated when it is mapped.
        // Resizing the logo is cosmetic and must remain non-fatal if libadwaita
        // changes that private widget tree in a future release.
        about.connect_map(|dialog| {
            let _ = resize_about_logo(dialog);
        });

        about.present(Some(&window));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_controls_cover_every_attention_setting_once() {
        let control_keys = NOTIFICATION_SWITCHES
            .iter()
            .map(|spec| spec.key)
            .chain(NOTIFICATION_TERM_LISTS.iter().map(|spec| spec.key))
            .collect::<std::collections::HashSet<_>>();
        let attention_keys = attention_settings::ATTENTION_SETTINGS_KEYS
            .into_iter()
            .collect::<std::collections::HashSet<_>>();

        assert_eq!(control_keys, attention_keys);
        assert_eq!(
            NOTIFICATION_SWITCHES.len() + NOTIFICATION_TERM_LISTS.len(),
            attention_settings::ATTENTION_SETTINGS_KEYS.len()
        );
    }

    #[test]
    fn notification_term_subtitles_are_concise_for_empty_single_and_plural_lists() {
        let spec = NOTIFICATION_TERM_LISTS[1];

        assert_eq!(
            notification_term_subtitle(spec, 0),
            "No keywords or phrases"
        );
        assert_eq!(notification_term_subtitle(spec, 1), "1 keyword or phrase");
        assert_eq!(notification_term_subtitle(spec, 7), "7 keywords or phrases");
    }

    #[test]
    fn browser_session_realtime_status_hides_the_app_token_editor() {
        for phase in [
            RealtimePhase::Connecting,
            RealtimePhase::Online,
            RealtimePhase::Reconnecting,
        ] {
            let presentation = realtime_preference_presentation(RealtimeStatus {
                transport: Some(RealtimeTransport::BrowserSession),
                phase,
            });
            assert!(!presentation.show_app_token_row);
        }

        let online = realtime_preference_presentation(RealtimeStatus::online(
            RealtimeTransport::BrowserSession,
        ));
        assert_eq!(online.status_label, "Online");
        assert_eq!(online.subtitle, "Online using XOXC/XOXD");

        let reconnecting = realtime_preference_presentation(RealtimeStatus::reconnecting(
            RealtimeTransport::BrowserSession,
        ));
        assert_eq!(reconnecting.status_label, "Offline");
        assert!(reconnecting.subtitle.contains("retrying"));
    }

    #[test]
    fn socket_mode_and_unconfigured_realtime_keep_the_app_token_editor() {
        assert!(realtime_preference_presentation(RealtimeStatus::default()).show_app_token_row);
        assert!(
            realtime_preference_presentation(RealtimeStatus::online(RealtimeTransport::SocketMode))
                .show_app_token_row
        );
        assert!(
            realtime_group_description(RealtimeStatus::configuration_error(), true, false)
                .contains("could not be loaded")
        );
    }

    #[test]
    fn notification_ids_are_stable_scoped_and_opaque() {
        let id = conversation_notification_id("T123", "C123");

        assert_eq!(id, conversation_notification_id("T123", "C123"));
        assert_ne!(id, conversation_notification_id("T999", "C123"));
        assert_ne!(id, conversation_notification_id("T123", "C999"));
        assert!(id.starts_with("message:"));
        assert!(!id.contains("T123"));
        assert!(!id.contains("C123"));
    }

    #[test]
    fn huddle_notification_ids_and_content_do_not_expose_private_details() {
        let id = huddle_notification_id("T123:U123", "R456");
        let (title, body) = huddle_notification_content();

        assert_eq!(id, huddle_notification_id("T123:U123", "R456"));
        assert_ne!(id, huddle_notification_id("T123:U123", "R999"));
        assert!(id.starts_with("huddle:"));
        assert!(!id.contains("T123"));
        assert!(!id.contains("R456"));
        assert_eq!(title, "Slack huddle available");
        assert_eq!(body, "Open Conduit to view details.");
        assert!(!body.contains("participant"));
    }

    #[test]
    fn notification_expiry_does_not_withdraw_a_newer_replacement() {
        let state = imp::ConduitApplication::default();
        let first = state.register_notification("message:1");
        let second = state.register_notification("message:1");

        assert!(!state.forget_notification_if_current("message:1", first));
        assert!(state.forget_notification_if_current("message:1", second));
        assert!(!state.forget_notification_if_current("message:1", second));

        let manually_withdrawn = state.register_notification("message:2");
        state.forget_notification("message:2");
        assert!(!state.forget_notification_if_current("message:2", manually_withdrawn));
    }

    #[test]
    fn notification_action_targets_round_trip_and_reject_empty_parts() {
        let target = conversation_target_variant("T123", "C123");
        assert_eq!(
            conversation_target_from_variant(&target),
            Some(("T123".into(), "C123".into()))
        );

        assert_eq!(
            conversation_target_from_variant(&conversation_target_variant("", "C123")),
            None
        );
        assert_eq!(
            conversation_target_from_variant(&conversation_target_variant("T123", "  ")),
            None
        );

        let thread_target = thread_target_variant("T123", "C123", "1710000000.000100");
        assert_eq!(
            thread_target_from_variant(&thread_target),
            Some(("T123".into(), "C123".into(), "1710000000.000100".into()))
        );
        assert_eq!(
            thread_target_from_variant(&thread_target_variant("T123", "C123", "  ")),
            None
        );
    }

    #[test]
    fn command_line_extracts_only_valid_slack_uris() {
        let uris = command_line_slack_uris(vec![
            OsString::from("conduit"),
            OsString::from("--debug"),
            OsString::from("https://example.slack.com/archives/C456"),
            OsString::from("slack://channel?team=T123&id=C456"),
            OsString::from("slack://channel?team=T123"),
            OsString::from("slack://user?team=T123&id=U456"),
        ]);

        assert_eq!(
            uris,
            vec![
                crate::slack_link::parse_slack_uri("slack://channel?team=T123&id=C456").unwrap(),
                crate::slack_link::parse_slack_uri("slack://user?team=T123&id=U456").unwrap(),
            ]
        );
    }

    #[test]
    fn external_slack_uri_batches_are_bounded() {
        let arguments = std::iter::once(OsString::from("conduit"))
            .chain((0..20).map(|_| OsString::from("slack://open")))
            .collect();

        assert_eq!(
            command_line_slack_uris(arguments).len(),
            MAX_EXTERNAL_SLACK_URIS
        );
    }

    mod graphical {
        use super::*;
        use crate::timeline::tests::{pump, run_gtk_test, wait_for};

        /// A token row guarded like the one in Preferences. Its apply handler
        /// stands in for the keyring: it clears the row when the save works.
        fn guarded_token_row(save_works: bool) -> (adw::PreferencesDialog, adw::PasswordEntryRow) {
            let _ = adw::init();
            let window = gtk::Window::new();
            window.present();
            let dialog = adw::PreferencesDialog::new();
            let row = adw::PasswordEntryRow::builder()
                .show_apply_button(true)
                .build();
            row.connect_apply(move |row| {
                if save_works {
                    row.set_text("");
                }
            });
            guard_unsaved_app_token(&dialog, &row);
            dialog.present(Some(&window));
            pump(100);
            (dialog, row)
        }

        #[test]
        fn preferences_close_only_without_an_unsaved_app_token() {
            run_gtk_test(|| {
                let (dialog, row) = guarded_token_row(true);
                assert!(dialog.can_close());
                row.set_text("xapp-1-unsaved");
                assert!(!dialog.can_close());
                row.set_text("  ");
                assert!(dialog.can_close());
                row.set_text("");
                assert!(dialog.can_close());
            });
        }

        #[test]
        fn closing_preferences_with_an_unsaved_app_token_asks_first() {
            run_gtk_test(|| {
                let (dialog, row) = guarded_token_row(true);

                fn find_alert(widget: &gtk::Widget) -> Option<adw::AlertDialog> {
                    if let Some(alert) = widget.downcast_ref::<adw::AlertDialog>() {
                        return Some(alert.clone());
                    }
                    let mut child = widget.first_child();
                    while let Some(widget) = child {
                        if let Some(alert) = find_alert(&widget) {
                            return Some(alert);
                        }
                        child = widget.next_sibling();
                    }
                    None
                }
                // A dialog on a plain window is a window of its own.
                let alert = || {
                    gtk::Window::list_toplevels()
                        .into_iter()
                        .filter_map(|toplevel| toplevel.downcast::<gtk::Widget>().ok())
                        .find_map(|toplevel| find_alert(&toplevel))
                };

                row.set_text("xapp-1-unsaved");
                dialog.close();
                wait_for(2000, "the save question", String::new, || alert().is_some());
                assert!(dialog.is_mapped());

                let question = alert().expect("save question");
                question.emit_by_name::<()>("response", &[&"discard"]);
                wait_for(2000, "preferences to close", String::new, || {
                    !dialog.is_mapped()
                });
                assert_eq!(row.text(), "");
            });
        }

        #[test]
        fn unsaved_app_token_answers_save_discard_or_keep_editing() {
            run_gtk_test(|| {
                let (dialog, row) = guarded_token_row(true);
                row.set_text("xapp-1-unsaved");
                resolve_unsaved_app_token("cancel", &dialog, &row);
                assert_eq!(row.text(), "xapp-1-unsaved");
                assert!(!dialog.can_close());

                resolve_unsaved_app_token("discard", &dialog, &row);
                assert_eq!(row.text(), "");
                assert!(dialog.can_close());

                let (dialog, row) = guarded_token_row(true);
                row.set_text("xapp-1-unsaved");
                resolve_unsaved_app_token("save", &dialog, &row);
                assert_eq!(row.text(), "");
                assert!(dialog.can_close());

                // A save the keyring refused keeps the token and the dialog.
                let (dialog, row) = guarded_token_row(false);
                row.set_text("xapp-1-unsaved");
                resolve_unsaved_app_token("save", &dialog, &row);
                assert_eq!(row.text(), "xapp-1-unsaved");
                assert!(!dialog.can_close());
            });
        }
    }
}

#[cfg(test)]
mod graphical {
    use super::*;
    use crate::timeline::tests::run_gtk_test;

    #[test]
    fn interface_scale_is_independent_and_resettable() {
        run_gtk_test(|| {
            adw::init().unwrap();
            let settings = crate::window::load_application_settings();
            let ui = config::INTERFACE_TEXT_SCALE;
            let messages = config::MESSAGE_TEXT_SCALE;
            adjust_text_scale(&settings, messages, -10);
            assert_eq!(settings.int(ui), 100);
            adjust_text_scale(&settings, ui, -5);
            assert_eq!(settings.int(ui), 95);
            adjust_text_scale(&settings, ui, -100);
            assert_eq!(settings.int(ui), MIN_TEXT_SCALE);
            adjust_text_scale(&settings, ui, 100);
            assert_eq!(settings.int(ui), MAX_TEXT_SCALE);
            adjust_text_scale(&settings, ui, 0);
            assert_eq!(settings.int(ui), 100);
            assert_eq!(settings.int(messages), 90);
        });
    }
}
