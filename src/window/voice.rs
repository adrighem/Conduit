// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::process::{Child, Command, Stdio};
use std::time::Instant;

struct Recording {
    child: Option<Child>,
    path: Option<PathBuf>,
    stopping: Option<Instant>,
}

impl Recording {
    fn start() -> std::io::Result<Self> {
        let dir = config::upload_staging_dir();
        std::fs::create_dir_all(&dir)?;
        let path = dir.join(format!("voice-{}.mp3", glib::real_time()));
        let file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        let mut recording = Self {
            child: None,
            path: Some(path),
            stopping: None,
        };
        // Feed the private file directly. Neither the destination nor message text
        // is exposed to the encoder. Cap capture even if the UI stops responding.
        recording.child = Some(
            Command::new("ffmpeg")
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    "pulse",
                    "-i",
                    "default",
                    "-t",
                    "300",
                    "-ac",
                    "1",
                    "-ar",
                    "24000",
                    "-c:a",
                    "libmp3lame",
                    "-b:a",
                    "64k",
                    "-f",
                    "mp3",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(file)
                .stderr(Stdio::null())
                .spawn()?,
        );
        Ok(recording)
    }

    fn stop(&mut self) {
        if let Some(mut input) = self.child.as_mut().and_then(|c| c.stdin.take()) {
            let _ = input.write_all(b"q\n");
            self.stopping = Some(Instant::now());
        }
    }

    fn poll(&mut self) -> Option<bool> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => {
                self.child.take();
                Some(
                    status.success()
                        && self
                            .path
                            .as_ref()
                            .is_some_and(|p| p.metadata().is_ok_and(|m| m.len() > 1024)),
                )
            }
            Ok(None)
                if self
                    .stopping
                    .is_none_or(|t| t.elapsed() < Duration::from_secs(3)) =>
            {
                None
            }
            _ => Some(false),
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

// Keep media decoding out of the GTK process. Some platform runtimes
// abort in GStreamer decodebin3 when opening short voice recordings.
struct Playback(Option<Child>);

impl Drop for Playback {
    fn drop(&mut self) {
        let Some(mut child) = self.0.take() else {
            return;
        };
        let _ = child.kill();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

pub(super) fn preview_button(path: &Path) -> gtk::Button {
    let playback = Rc::new(RefCell::new(None::<Playback>));
    let path = path.to_owned();
    let button = gtk::Button::with_label(&gettext("Play recording"));
    let on_hide = playback.clone();
    button.connect_unmap(move |button| {
        on_hide.borrow_mut().take();
        button.set_label(&gettext("Play recording"));
    });
    button.connect_clicked(move |button| {
        if playback.borrow_mut().take().is_some() {
            button.set_label(&gettext("Play recording"));
            return;
        }
        let Ok(child) = Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-re", "-i"])
            .arg(&path)
            .args(["-f", "pulse", "default"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            button.set_label(&gettext("Playback unavailable"));
            return;
        };
        let pid = child.id();
        playback.replace(Some(Playback(Some(child))));
        button.set_label(&gettext("Stop playback"));
        let weak = button.downgrade();
        let state = playback.clone();
        glib::timeout_add_local(Duration::from_millis(150), move || {
            let Some(button) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let mut slot = state.borrow_mut();
            let Some(child) = slot
                .as_mut()
                .and_then(|p| p.0.as_mut())
                .filter(|c| c.id() == pid)
            else {
                return glib::ControlFlow::Break;
            };
            match child.try_wait() {
                Ok(None) => glib::ControlFlow::Continue,
                result => {
                    slot.take();
                    button.set_label(&if matches!(result, Ok(Some(status)) if status.success()) {
                        gettext("Play recording")
                    } else {
                        gettext("Playback unavailable · Try again")
                    });
                    glib::ControlFlow::Break
                }
            }
        });
    });
    button
}

impl ConduitWindow {
    pub(super) fn setup_voice_actions(&self) {
        self.connect_widget(
            &self.imp().start_huddle_button.get(),
            Self::conversation_huddle,
        );
        for target in COMPOSER_TARGETS {
            let upload = self.composer_upload_button(target);
            let Some(row) = upload.parent().and_downcast::<gtk::Box>() else {
                continue;
            };
            let mic = gtk::Button::from_icon_name("audio-input-microphone-symbolic");
            mic.add_css_class("flat");
            mic.add_css_class("composer-action");
            mic.set_tooltip_text(Some(&gettext("Record a voice message")));
            upload
                .bind_property("sensitive", &mic, "sensitive")
                .sync_create()
                .build();
            row.insert_child_after(&mic, Some(&upload));
            self.connect_widget(&mic, move |window| window.record_voice(target));
        }
    }

    pub(super) fn conversation_huddle(&self) {
        let Some(channel) = self.visible_channel_id() else {
            return;
        };
        let team = self
            .imp()
            .workspace_team_id
            .borrow()
            .clone()
            .unwrap_or_default();
        let Ok(url) = crate::huddles::fallback::conversation_huddle_url(&team, &channel) else {
            self.set_status(&gettext(
                "Cannot identify the Slack workspace or conversation.",
            ));
            return;
        };
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Start or join a huddle"))
            .body(format!(
                "{}\n{}",
                self.conversation_title(&channel),
                gettext("Slack opens in your browser and handles the call.")
            ))
            .body_use_markup(false)
            .build();
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("copy", &gettext("Copy link"));
        dialog.add_response("open", &gettext("Open in Slack"));
        dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        let weak = self.downgrade();
        dialog.connect_response(None, move |_, action| {
            let Some(window) = weak.upgrade() else {
                return;
            };
            match action {
                "open" => window.launch_external_uri(&url, |w, result| {
                    if let ExternalLaunch::Failed(_) = result {
                        w.set_status(&gettext(
                            "Could not open Slack. Try copying the huddle link.",
                        ));
                    }
                }),
                "copy" => {
                    window.clipboard().set_text(&url);
                    window.set_status(&gettext("Huddle link copied"));
                }
                _ => {}
            }
        });
        dialog.present(Some(self));
    }

    pub(super) fn record_voice(&self, target: ComposerTarget) {
        let Some(key) = self.composer_draft_key(target) else {
            return;
        };
        if self.imp().voice_cancel.borrow().is_some()
            || self.visible_dialog().is_some()
            || self.message_edit_is_active()
            || !self.composer_upload_button(target).is_sensitive()
        {
            return;
        }
        if self.composer_attachments(target).borrow().len() >= MAX_COMPOSER_ATTACHMENTS {
            self.set_status(&gettext("A message can contain up to 10 attachments."));
            return;
        }
        let Ok(recording) = Recording::start() else {
            self.set_status(&gettext(
                "Could not start recording. Check FFmpeg and available storage.",
            ));
            return;
        };
        let Some(toolbar) = self
            .composer_upload_button(target)
            .parent()
            .and_downcast::<gtk::Box>()
        else {
            return;
        };
        let Some(card) = toolbar.parent().and_downcast::<gtk::Box>() else {
            return;
        };
        let state = Rc::new(RefCell::new(Some(recording)));
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        strip.add_css_class("voice-strip");
        let discard = gtk::Button::from_icon_name("user-trash-symbolic");
        discard.add_css_class("flat");
        discard.set_tooltip_text(Some(&gettext("Discard recording (Esc)")));
        let timer = gtk::Label::new(Some("00:00 / 05:00"));
        timer.add_css_class("numeric");
        let progress = gtk::ProgressBar::new();
        progress.set_hexpand(true);
        progress.set_valign(gtk::Align::Center);
        let done = gtk::Button::from_icon_name("object-select-symbolic");
        done.add_css_class("suggested-action");
        done.add_css_class("circular");
        done.set_tooltip_text(Some(&gettext("Stop and attach recording")));
        strip.append(&discard);
        strip.append(&timer);
        strip.append(&progress);
        strip.append(&done);
        card.insert_child_after(&strip, Some(&toolbar));
        toolbar.set_visible(false);
        self.imp()
            .voice_cancel
            .replace(Some((target, discard.clone())));
        self.composer_text_view(target).grab_focus();

        let capture = state.clone();
        discard.connect_clicked(move |_| {
            capture.borrow_mut().take();
        });
        let capture = state.clone();
        done.connect_clicked(move |button| {
            if let Some(r) = capture.borrow_mut().as_mut() {
                r.stop();
            }
            button.set_sensitive(false);
        });
        let weak = self.downgrade();
        let started = Instant::now();
        glib::timeout_add_local(Duration::from_millis(150), move || {
            let Some(w) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let mut slot = state.borrow_mut();
            let current = w.composer_draft_key(target).as_ref() == Some(&key)
                && strip.is_mapped()
                && w.message_edit_target() != Some(target);
            let mut clip = None;
            if let Some(r) = slot.as_mut().filter(|_| current) {
                let seconds = started.elapsed().as_secs().min(300);
                timer.set_text(&format!("{:02}:{:02} / 05:00", seconds / 60, seconds % 60));
                progress.set_fraction(seconds as f64 / 300.);
                if seconds >= 300 {
                    r.stop();
                }
                match r.poll() {
                    None => return glib::ControlFlow::Continue,
                    Some(true) => clip = r.path.take(),
                    Some(false) => w.set_status(&gettext(
                        "Check microphone access and record at least one second.",
                    )),
                }
            }
            slot.take();
            w.imp().voice_cancel.take();
            card.remove(&strip);
            toolbar.set_visible(true);
            if let Some(path) = clip {
                w.stage_composer_attachment(target, path, true);
            } else if !current {
                w.set_status(&gettext("Conversation changed. Recording discarded."));
            }
            glib::ControlFlow::Break
        });
    }
}
