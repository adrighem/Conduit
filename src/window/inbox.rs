use super::*;

impl ConduitWindow {
    pub(super) fn setup_inbox(&self) {
        let imp = self.imp();
        let Some(container) = imp
            .sidebar_stack
            .child_by_name("conversations")
            .and_then(|w| w.downcast::<gtk::Box>().ok())
        else {
            return;
        };
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.set_homogeneous(true);
        for (slot, threads, tip) in [
            (&imp.inbox_unread, true, gettext("Unread thread replies")),
            (
                &imp.inbox_drafts,
                false,
                gettext("Local drafts and sent messages"),
            ),
        ] {
            let button = gtk::Button::new();
            button.set_tooltip_text(Some(&tip));
            button.add_css_class("flat");
            let weak = self.downgrade();
            button.connect_clicked(move |_| {
                if let Some(window) = weak.upgrade() {
                    window.show_inbox(threads)
                }
            });
            bar.append(&button);
            slot.set(button).ok();
        }
        container.prepend(&bar);
        self.refresh_draft_count();
        self.refresh_threads_badge();
    }

    pub(super) fn refresh_draft_count(&self) {
        let imp = self.imp();
        let Some(button) = imp.inbox_drafts.get() else {
            return;
        };
        let ws = imp.workspace_id.borrow();
        let count = imp
            .drafts
            .borrow()
            .workspace_entries(ws.as_deref().unwrap_or_default())
            .count();
        let label = gettext("Drafts & sent");
        let text = if count > 0 {
            format!("{label} · {count}")
        } else {
            label
        };
        if button.label().as_deref() != Some(text.as_str()) {
            button.set_label(&text);
        }
    }

    fn show_inbox(&self, threads: bool) {
        if !self.flush_current_drafts() {
            return;
        }
        let dialog = adw::Dialog::builder()
            .title(if threads {
                gettext("Unread threads")
            } else {
                gettext("Drafts & sent")
            })
            .content_width(460)
            .content_height(480)
            .build();
        let layout = adw::ToolbarView::new();
        layout.add_top_bar(&adw::HeaderBar::new());
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        for (channel, thread, preview) in self.inbox_items(threads) {
            let title = self.conversation_title(&channel);
            let name = if !threads && thread.is_some() {
                format!("{} · {}", title, gettext("Thread reply"))
            } else {
                title
            };
            let row = adw::ActionRow::builder()
                .use_markup(false)
                .title(name)
                .subtitle(preview)
                .subtitle_lines(2)
                .activatable(true)
                .build();
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let weak = self.downgrade();
            let popup = dialog.downgrade();
            row.connect_activated(move |_| {
                if let Some(d) = popup.upgrade() {
                    d.close();
                }
                if let Some(window) = weak.upgrade() {
                    if let Some(ts) = thread.as_deref() {
                        window.open_thread(&channel, ts);
                        window.imp().thread_entry.grab_focus();
                    } else {
                        window.select_conversation(&channel, &window.conversation_title(&channel));
                        window.imp().message_entry.grab_focus();
                    }
                }
            });
            list.append(&row);
        }
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        if list.first_child().is_some() {
            content.append(&list)
        } else {
            let empty = gtk::Label::new(Some(&if threads {
                gettext("No known unread replies")
            } else {
                gettext("No drafts in this workspace")
            }));
            empty.add_css_class("dim-label");
            content.append(&empty);
        }
        let more = gtk::Button::with_label(&if threads {
            gettext("All followed threads")
        } else {
            gettext("Search sent messages in Slack")
        });
        let weak = self.downgrade();
        let popup = dialog.downgrade();
        more.connect_clicked(move |_| {
            if let Some(d) = popup.upgrade() {
                d.close();
            }
            let Some(window) = weak.upgrade() else { return };
            if threads {
                window.show_threads();
                return;
            }
            let imp = window.imp();
            imp.updating_search_filters.set(true);
            for dropdown in [
                &imp.search_type_dropdown,
                &imp.search_from_dropdown,
                &imp.search_in_dropdown,
                &imp.search_date_dropdown,
            ] {
                dropdown.set_selected(0);
            }
            imp.updating_search_filters.set(false);
            window.focus_workspace_search();
            imp.message_search_entry.set_text("from:me");
            window.search_messages();
        });
        content.prepend(&more);
        layout.set_content(Some(
            &gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&content)
                .build(),
        ));
        dialog.set_child(Some(&layout));
        dialog.present(Some(self));
    }

    fn inbox_items(&self, threads: bool) -> Vec<(String, Option<String>, String)> {
        let imp = self.imp();
        if threads {
            let uid = imp.current_user_id.borrow();
            let catalog = imp.workspace.threads.borrow();
            let mut rows = catalog.inbox_unread(uid.as_deref()).collect::<Vec<_>>();
            rows.sort_by(|a, b| b.latest_reply.cmp(&a.latest_reply));
            return rows
                .into_iter()
                .map(|r| {
                    let summary = r
                        .root
                        .as_ref()
                        .map(|m| m.body_text())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| gettext("Open thread"));
                    (
                        r.key.channel_id.clone(),
                        Some(r.key.root_ts.clone()),
                        format!(
                            "{} · {}",
                            r.unread_reply_count().max(1),
                            summary.chars().take(180).collect::<String>()
                        ),
                    )
                })
                .collect();
        }
        let ws = imp.workspace_id.borrow();
        let mut rows = imp
            .drafts
            .borrow()
            .workspace_entries(ws.as_deref().unwrap_or_default())
            .map(|(id, ts, raw)| {
                let text = decode_rich_composer_draft(raw)
                    .map(|d| {
                        if d.text.trim().is_empty() {
                            gettext("Attachment")
                        } else {
                            d.text
                        }
                    })
                    .unwrap_or_else(|| raw.to_owned());
                (
                    id.to_owned(),
                    ts.map(str::to_owned),
                    text.chars().take(180).collect(),
                )
            })
            .collect::<Vec<_>>();
        rows.sort();
        rows
    }
}

#[cfg(test)]
mod graphical {
    use super::*;
    use crate::timeline::tests::run_gtk_test;
    #[test]
    fn inbox_scopes_drafts_and_surfaces_orphan_replies() {
        run_gtk_test(|| {
            let w = crate::window::media_popout::tests::graphical::test_window();
            let imp = w.imp();
            imp.workspace_id.replace(Some("workspace".into()));
            for (ws, ts) in [
                ("workspace", None),
                ("workspace", Some("1.0")),
                ("other", None),
            ] {
                imp.drafts
                    .borrow_mut()
                    .upsert(DraftKey::new(ws, "C1", ts), "test <draft>");
            }
            w.refresh_draft_count();
            assert!(imp
                .inbox_drafts
                .get()
                .unwrap()
                .label()
                .unwrap()
                .ends_with("2"));
            let items = w.inbox_items(false);
            assert_eq!(items.len(), 2);
            assert_eq!(items[1].1.as_deref(), Some("1.0"));
            imp.workspace.threads.borrow_mut().observe_history(
                "C1",
                &[
                    SlackMessage {
                        ts: "2.0".into(),
                        thread_ts: Some("1.0".into()),
                        user: Some("UTEST".into()),
                        ..Default::default()
                    },
                    SlackMessage {
                        ts: "3.0".into(),
                        thread_ts: Some("1.0".into()),
                        user: Some("UOTHER".into()),
                        ..Default::default()
                    },
                ],
            );
            w.refresh_threads_badge();
            assert_eq!(w.inbox_items(true).len(), 1);
            assert!(imp
                .inbox_unread
                .get()
                .unwrap()
                .has_css_class("suggested-action"));
            w.show_inbox(true);
            w.destroy();
        })
    }
}
