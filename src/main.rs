/* main.rs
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

mod activity;
mod animated_image;
mod application;
mod asset_server;
mod attention;
mod attention_metrics;
mod attention_settings;
mod auth;
mod author_menu;
mod canvas;
mod channel_details;
mod channel_details_dialog;
mod client_counts;
mod composer;
mod config;
mod conversation_catalog;
mod day_label;
mod debug;
mod drafts;
mod emoji;
mod emoji_picker_window;
mod gnome_search_provider;
mod heap;
mod http_client;
mod huddles;
mod image_header;
mod image_metadata;
mod image_proxy;
mod message_handoff;
mod message_markup;
mod message_timestamp;
mod models;
mod picker_views;
mod profile_dialog;
mod realtime;
mod rendering;
mod rich_message;
mod rich_message_normalize;
mod runtime;
mod runtime_mailbox;
mod search;
mod secondary_views;
mod services;
mod shortcuts;
mod sidebar;
mod sidebar_widgets;
mod slack;
mod slack_link;
mod slack_message_wire;
mod socket_mode;
mod status_dialog;
mod store;
mod sync_scheduler;
mod thread_catalog;
mod thread_pane;
pub mod timeline;
mod timeline_document_widget;
mod timeline_media;
pub mod timeline_message_widget;
mod unread_ledger;
mod window;
mod workspace_pipeline;
mod workspace_state;

use self::application::ConduitApplication;
use self::window::ConduitWindow;

use config::{APPLICATION_ID, GETTEXT_PACKAGE, LOCALEDIR, PKGDATADIR};
use gettextrs::{bind_textdomain_codeset, bindtextdomain, setlocale, textdomain, LocaleCategory};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::path::{Path, PathBuf};

fn main() -> glib::ExitCode {
    // Before GTK initializes or any thread starts: both read these once.
    let low_memory = std::env::args_os()
        .skip(1)
        .take_while(|argument| argument != "--")
        .any(|argument| argument == "--low-memory")
        || heap::auto_low_memory();
    if low_memory && std::env::var_os("GSK_RENDERER").is_none() {
        // The GPU renderers keep driver state and a second copy of every
        // texture; Cairo draws slower but holds neither.
        std::env::set_var("GSK_RENDERER", "cairo");
    }
    heap::configure(low_memory);
    http_client::ensure_tls_crypto_provider();

    if let Err(error) = debug::init() {
        eprintln!("Failed to initialize diagnostics: {error}");
    }

    // Set up gettext translations
    let _ = setlocale(LocaleCategory::LcAll, "");
    let time_locale = setlocale(LocaleCategory::LcTime, "");
    message_timestamp::initialize_time_format_locale(time_locale.as_deref());
    bindtextdomain(GETTEXT_PACKAGE, LOCALEDIR).expect("Unable to bind the text domain");
    bind_textdomain_codeset(GETTEXT_PACKAGE, "UTF-8")
        .expect("Unable to set the text domain encoding");
    textdomain(GETTEXT_PACKAGE).expect("Unable to switch to the text domain");

    // Load resources
    let resources = gio::Resource::load(resource_path()).expect("Could not load resources");
    gio::resources_register(&resources);

    // Create a new GtkApplication. The application manages our main loop,
    // application windows, integration with the window manager/compositor, and
    // desktop features such as file opening and single-instance applications.
    let app = ConduitApplication::new(APPLICATION_ID);

    // Run the application. This function will block until the application
    // exits. Upon return, we have our exit code to return to the shell. (This
    // is the code you see when you do `echo $?` after running a command in a
    // terminal.
    app.run()
}

fn resource_path() -> PathBuf {
    let installed_resource = PathBuf::from(PKGDATADIR).join("conduit.gresource");
    let executable = std::env::current_exe().ok();
    resource_candidates(
        std::env::var_os("CONDUIT_RESOURCE_PATH").map(PathBuf::from),
        Path::new(PKGDATADIR),
        executable.as_deref(),
    )
    .into_iter()
    .find(|path| path.exists())
    .unwrap_or(installed_resource)
}

fn resource_candidates(
    explicit: Option<PathBuf>,
    package_data_dir: &Path,
    executable: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(path) = explicit {
        candidates.push(path);
    }
    if let Some(parent) = executable.and_then(Path::parent) {
        candidates.push(parent.join("conduit.gresource"));
    }
    candidates.push(package_data_dir.join("conduit.gresource"));
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn executable_local_resource_precedes_installed_resource() {
        let candidates = resource_candidates(
            None,
            Path::new("/installed/share/conduit"),
            Some(Path::new("/workspace/_build/src/conduit")),
        );

        assert_eq!(
            candidates,
            vec![
                PathBuf::from("/workspace/_build/src/conduit.gresource"),
                PathBuf::from("/installed/share/conduit/conduit.gresource"),
            ]
        );
    }
}
