use super::*;

fn tab(tab_id: &str, label: &str, file_id: &str) -> CanvasTab {
    CanvasTab {
        tab_id: tab_id.to_string(),
        label: label.to_string(),
        file_id: file_id.to_string(),
    }
}

fn two_tabs() -> Vec<CanvasTab> {
    vec![tab("Tab1", "Plan", "F1"), tab("Tab2", "", "F2")]
}

#[test]
fn selection_positions_follow_the_strip() {
    let tabs = two_tabs();
    assert_eq!(CanvasTabSelection::Messages.position(&tabs), Some(0));
    assert_eq!(CanvasTabSelection::of(&tabs[1]).position(&tabs), Some(2));
    assert_eq!(
        CanvasTabSelection::at(1, &tabs),
        CanvasTabSelection::of(&tabs[0])
    );
    assert_eq!(
        CanvasTabSelection::at(9, &tabs),
        CanvasTabSelection::Messages
    );
    // A tab that moved to another file is a different tab.
    let moved = CanvasTabSelection::Canvas {
        tab_id: "Tab1".to_string(),
        file_id: "F9".to_string(),
    };
    assert_eq!(moved.position(&tabs), None);
}

#[test]
fn cycling_wraps_around_messages() {
    let tabs = two_tabs();
    let messages = CanvasTabSelection::Messages;
    let first = CanvasTabSelection::of(&tabs[0]);
    let last = CanvasTabSelection::of(&tabs[1]);
    assert_eq!(messages.cycled(&tabs, true), first);
    assert_eq!(last.cycled(&tabs, true), messages);
    assert_eq!(messages.cycled(&tabs, false), last);
    assert_eq!(first.cycled(&tabs, false), messages);
}

#[test]
fn toggle_names_round_trip() {
    for position in 0..4 {
        assert_eq!(toggle_position(&toggle_name(position)), Some(position));
    }
    assert_eq!(toggle_position("canvas-x"), None);
    assert_eq!(toggle_position("other"), None);
}

#[test]
fn tab_label_prefers_slacks_label_then_the_title_then_canvas() {
    let mut titles = HashMap::new();
    assert_eq!(tab_label(&tab("T", "  ", "F"), &titles), gettext("Canvas"));
    assert_eq!(tab_label(&tab("T", "Plan", "F"), &titles), "Plan");
    titles.insert("F".to_string(), "Strategy".to_string());
    assert_eq!(tab_label(&tab("T", "  ", "F"), &titles), "Strategy");
    assert_eq!(tab_label(&tab("T", "Plan", "F"), &titles), "Plan");
    assert_eq!(tab_label(&tab("T", "", "G"), &titles), gettext("Canvas"));
}

#[test]
fn fallback_canvas_url_uses_the_workspace_docs_path() {
    assert_eq!(
        fallback_canvas_url("https://acme.slack.com/", "T1", "F1"),
        "https://acme.slack.com/docs/T1/F1"
    );
}

mod graphical {
    use super::*;
    use crate::models::SlackMessage;
    use crate::runtime::{OperationContext, RuntimeEventMeta};
    use crate::timeline::row::{TIMELINE_DAY_SEPARATOR_BUILDS, TIMELINE_MESSAGE_ROW_BUILDS};
    use crate::timeline::tests::{pump, pump_until, run_gtk_test, try_pump_until};
    use crate::window::tests::graphical::ensure_test_window_resources;

    pub(super) const CANVAS_HTML: &str = "<div class=\"quip-canvas-content\">\
        <h1 id=\"temp:C:a\">Plan</h1>\
        <p id=\"temp:C:b\" class=\"line\">First step</p></div>";

    pub(super) fn conversation(id: &str, name: &str, tabs: serde_json::Value) -> SlackConversation {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": name,
            "is_channel": true,
            "properties": {"tabs": tabs},
        }))
        .expect("test conversation")
    }

    pub(super) fn canvas_tab_json(id: &str, label: &str, file_id: &str) -> serde_json::Value {
        serde_json::json!({
            "id": id, "type": "canvas", "label": label,
            "data": {"file_id": file_id},
        })
    }

    pub(super) fn planning() -> SlackConversation {
        conversation(
            "C1",
            "planning",
            serde_json::json!([
                canvas_tab_json("Tab1", "Roadmap", "F1"),
                {"id": "Tab9", "type": "files", "label": "Files"},
                canvas_tab_json("Tab2", "", "F2"),
            ]),
        )
    }

    pub(super) fn plain() -> SlackConversation {
        conversation("C2", "random", serde_json::json!([]))
    }

    pub(super) struct Fixture {
        pub(super) window: ConduitWindow,
        pub(super) session: crate::runtime::SessionId,
    }

    /// `count` messages, newest first, one minute apart.
    pub(super) fn history(count: usize) -> Vec<SlackMessage> {
        (0..count)
            .rev()
            .map(|index| SlackMessage {
                ts: format!("{}.000100", 1_700_000_000 + index * 60),
                user: Some("UTEST".to_string()),
                text: Some(format!("message {index} with a little text to render")),
                ..Default::default()
            })
            .collect()
    }

    impl Fixture {
        pub(super) fn new(conversations: Vec<SlackConversation>) -> Self {
            Self::with_messages(conversations, 0)
        }

        /// A window whose every conversation holds `messages` messages.
        pub(super) fn with_messages(
            conversations: Vec<SlackConversation>,
            messages: usize,
        ) -> Self {
            crate::http_client::ensure_tls_crypto_provider();
            ensure_test_window_resources();
            let _ = adw::init();
            sourceview5::init();
            let window = glib::Object::new::<ConduitWindow>();
            let session = window
                .imp()
                .request_coordinator
                .borrow_mut()
                .begin_session(&RuntimeCommand::LoadStoredToken)
                .session;
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::ConnectRequested);
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::Authenticated);
            window.show_workspace(crate::models::AuthInfo {
                team: Some("Test Workspace".to_string()),
                user: Some("Test User".to_string()),
                user_id: Some("UTEST".to_string()),
                ..Default::default()
            });
            let ids = conversations
                .iter()
                .map(|conversation| conversation.id.clone())
                .collect::<Vec<_>>();
            window.populate_conversations(conversations);
            for id in &ids {
                window.imp().workspace.view.borrow_mut().apply_history(
                    id,
                    history(messages),
                    false,
                    None,
                    false,
                    false,
                );
            }
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::SyncCompleted);
            window.set_default_size(1100, 760);
            window.present();
            let fixture = Self { window, session };
            fixture.settle();
            fixture
        }

        pub(super) fn imp(&self) -> &imp::ConduitWindow {
            self.window.imp()
        }

        pub(super) fn settle(&self) {
            pump_until(5000, || {
                self.imp().pending_ui_invalidations.borrow().is_empty()
            });
            pump(20);
        }

        pub(super) fn select(&self, channel_id: &str) {
            self.window.select_conversation(channel_id, channel_id);
            self.settle();
        }

        /// `(file_id, force)` of every `LoadCanvas` sent since the last call.
        pub(super) fn canvas_loads(&self) -> Vec<(String, bool)> {
            self.imp()
                .test_runtime
                .borrow()
                .as_ref()
                .expect("inert test runtime")
                .take_interactive_commands()
                .into_iter()
                .filter_map(|command| match command {
                    RuntimeCommand::LoadCanvas { file_id, force } => Some((file_id, force)),
                    _ => None,
                })
                .collect()
        }

        pub(super) fn timeline(&self) -> crate::timeline_message_widget::NativeTimelineView {
            self.imp()
                .native_timeline_view
                .borrow()
                .clone()
                .expect("main timeline")
        }

        /// Timeline widgets built and main re-renders so far, once the
        /// timeline's own lazy layout has stopped building rows.
        pub(super) fn timeline_work(&self) -> (usize, usize) {
            let mut work = self.timeline_work_now();
            loop {
                pump(150);
                let next = self.timeline_work_now();
                if next == work {
                    return work;
                }
                work = next;
            }
        }

        pub(super) fn timeline_work_now(&self) -> (usize, usize) {
            (
                TIMELINE_MESSAGE_ROW_BUILDS.with(std::cell::Cell::get)
                    + TIMELINE_DAY_SEPARATOR_BUILDS.with(std::cell::Cell::get),
                self.imp().main_message_rerenders.get(),
            )
        }

        /// The `LoadCanvas` commands sent once the first one shows up.
        pub(super) fn wait_for_canvas_loads(&self) -> Vec<(String, bool)> {
            let mut loads = Vec::new();
            try_pump_until(3000, || {
                loads.extend(self.canvas_loads());
                !loads.is_empty()
            });
            loads
        }

        pub(super) fn toggle_labels(&self) -> Vec<String> {
            let bar = self.imp().conversation_tab_bar.get();
            (0..bar.n_toggles())
                .filter_map(|index| bar.toggle(index))
                .map(|toggle| toggle.label().unwrap_or_default().to_string())
                .collect()
        }

        pub(super) fn activate(&self, position: usize) {
            self.imp()
                .conversation_tab_bar
                .set_active_name(Some(&toggle_name(position)));
            self.settle();
        }

        pub(super) fn visible_page(&self) -> String {
            self.imp()
                .conversation_view_stack
                .visible_child_name()
                .unwrap_or_default()
                .to_string()
        }

        pub(super) fn send(&self, kind: RuntimeEventKind) {
            let meta = RuntimeEventMeta {
                session: self.session,
                request: None,
                context: kind.operation_context(&OperationContext::new(
                    RuntimeOperation::Canvas,
                    RuntimeTarget::Workspace,
                )),
            };
            self.window
                .handle_runtime_event(RuntimeEvent { meta, kind }, 0);
            self.settle();
        }

        pub(super) fn loaded(&self, file_id: &str, document: &Arc<CanvasDocument>) {
            self.send(RuntimeEventKind::CanvasLoaded {
                file_id: file_id.to_string(),
                title: "Roadmap".to_string(),
                permalink: Some("https://acme.slack.com/docs/T1/F1".to_string()),
                edited: Some(1),
                document: document.clone(),
            });
        }

        pub(super) fn patch_conversation(&self, conversation: SlackConversation) {
            use crate::workspace_pipeline::WorkspaceChange;
            let revision = self.imp().workspace.workspace_patch_revision().successor();
            let patch = WorkspacePatch::new(
                revision,
                vec![WorkspaceChange::ConversationMetadataUpsert(conversation)],
            )
            .expect("conversation patch");
            self.send(RuntimeEventKind::WorkspacePatch(patch));
        }

        pub(super) fn focus_in(&self, widget: &impl IsA<gtk::Widget>) -> bool {
            gtk::prelude::GtkWindowExt::focus(&self.window)
                .is_some_and(|focus| &focus == widget.upcast_ref() || focus.is_ancestor(widget))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.window.destroy();
            pump(20);
        }
    }

    pub(super) fn document() -> Arc<CanvasDocument> {
        Arc::new(crate::canvas::convert(CANVAS_HTML))
    }

    #[test]
    fn conversation_without_canvas_tabs_hides_the_strip_and_loads_nothing() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![plain()]);
            fixture.select("C2");
            assert!(!fixture.imp().conversation_tab_bar.is_visible());
            assert_eq!(fixture.visible_page(), "messages");
            assert!(fixture.canvas_loads().is_empty());
            // The cycling shortcut is off, so the composer keeps its keys.
            let next = fixture
                .window
                .lookup_action(NEXT_TAB_ACTION)
                .expect("next tab action");
            assert!(!next.is_enabled());
        });
    }

    #[test]
    fn canvas_tabs_show_after_messages_in_slack_order() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            assert!(fixture.imp().conversation_tab_bar.is_visible());
            assert_eq!(
                fixture.toggle_labels(),
                vec![
                    gettext("Messages"),
                    "Roadmap".to_string(),
                    gettext("Canvas")
                ]
            );
            assert_eq!(
                fixture.imp().conversation_tab_bar.active_name().as_deref(),
                Some(MESSAGES_TOGGLE)
            );
            // Selecting a conversation never loads a canvas.
            assert!(fixture.canvas_loads().is_empty());
        });
    }

    #[test]
    fn canvas_tab_hides_the_composer_and_keeps_the_thread_pane_and_draft() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            fixture
                .imp()
                .message_entry
                .buffer()
                .set_text("half a thought");
            fixture.imp().thread_split.set_show_sidebar(true);
            fixture.settle();
            fixture.canvas_loads();

            fixture.activate(1);
            assert_eq!(fixture.visible_page(), "canvas");
            assert!(!fixture.imp().message_composer.is_mapped());
            assert!(fixture.imp().thread_split.shows_sidebar());
            assert!(fixture.imp().thread_entry.is_mapped());
            assert!(fixture.imp().thread_entry.is_sensitive());
            assert_eq!(fixture.canvas_loads(), vec![("F1".to_string(), false)]);
            assert!(fixture.focus_in(&fixture.imp().conversation_tab_bar.get()));
            let view = fixture.window.canvas_view().expect("canvas view");
            assert_eq!(view.status_title(), gettext("Loading Canvas"));

            fixture.loaded("F1", &document());
            assert_eq!(
                fixture
                    .imp()
                    .canvas_state_stack
                    .visible_child_name()
                    .as_deref(),
                Some("document")
            );
            assert_eq!(fixture.imp().canvas_title.label(), "Roadmap");

            fixture.activate(0);
            assert_eq!(fixture.visible_page(), "messages");
            assert!(fixture.imp().message_composer.is_mapped());
            assert!(fixture.imp().thread_split.shows_sidebar());
            let buffer = fixture.imp().message_entry.buffer();
            let draft = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            assert_eq!(draft, "half a thought");
            assert!(fixture.focus_in(&fixture.imp().message_entry.get()));
        });
    }

    #[test]
    fn conversation_switch_resets_to_messages() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning(), plain()]);
            fixture.select("C1");
            fixture.activate(2);
            assert_eq!(fixture.visible_page(), "canvas");

            fixture.select("C2");
            assert_eq!(fixture.visible_page(), "messages");
            assert_eq!(
                fixture.window.canvas_tab_selection(),
                CanvasTabSelection::Messages
            );
            assert!(!fixture.imp().conversation_tab_bar.is_visible());

            fixture.select("C1");
            assert_eq!(fixture.visible_page(), "messages");
            assert!(fixture.imp().conversation_tab_bar.is_visible());
        });
    }

    #[test]
    fn removing_the_active_tab_falls_back_to_messages() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            fixture.activate(2);
            assert!(fixture.window.canvas_tab_selection().shows_file("F2"));

            fixture.patch_conversation(conversation(
                "C1",
                "planning",
                serde_json::json!([canvas_tab_json("Tab1", "Roadmap", "F1")]),
            ));
            assert_eq!(
                fixture.window.canvas_tab_selection(),
                CanvasTabSelection::Messages
            );
            assert_eq!(fixture.visible_page(), "messages");
            assert_eq!(
                fixture.toggle_labels(),
                vec![gettext("Messages"), "Roadmap".to_string()]
            );
        });
    }

    #[test]
    fn events_for_a_hidden_canvas_change_nothing() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            fixture.activate(1);
            fixture.loaded("F1", &document());
            fixture.canvas_loads();
            let view = fixture.window.canvas_view().expect("canvas view");
            let generation = view.generation();

            fixture.send(RuntimeEventKind::CanvasStale {
                file_id: "F2".to_string(),
            });
            fixture.loaded("F2", &document());
            fixture.send(RuntimeEventKind::CanvasFailed {
                file_id: "F2".to_string(),
                error: CanvasError::Network,
            });
            assert!(fixture.canvas_loads().is_empty());
            assert_eq!(view.generation(), generation);
            assert_eq!(view.shown_file_id().as_deref(), Some("F1"));
            assert_eq!(
                fixture
                    .imp()
                    .canvas_state_stack
                    .visible_child_name()
                    .as_deref(),
                Some("document")
            );

            // A stale event for the visible canvas reloads it once the edits
            // settle.
            fixture.send(RuntimeEventKind::CanvasStale {
                file_id: "F1".to_string(),
            });
            assert_eq!(
                fixture.wait_for_canvas_loads(),
                vec![("F1".to_string(), false)]
            );
        });
    }

    #[test]
    fn failures_show_retry_and_reload_forces_a_refetch() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            fixture.activate(1);
            fixture.canvas_loads();
            fixture.send(RuntimeEventKind::CanvasFailed {
                file_id: "F1".to_string(),
                error: CanvasError::NoAccess,
            });
            let view = fixture.window.canvas_view().expect("canvas view");
            assert_eq!(view.status_title(), gettext("No Access"));

            fixture.imp().canvas_reload_button.emit_clicked();
            fixture.settle();
            assert_eq!(fixture.canvas_loads(), vec![("F1".to_string(), true)]);
        });
    }

    #[test]
    fn perf_guard_reselecting_loaded_canvas_tab_builds_zero_widgets() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            let document = document();
            fixture.activate(1);
            fixture.loaded("F1", &document);
            let view = fixture.window.canvas_view().expect("canvas view");
            let root = view.shown_root().expect("rendered canvas");
            let generation = view.generation();
            fixture.canvas_loads();

            fixture.activate(0);
            fixture.activate(1);
            // The kept tree shows at once, no loading state in between.
            assert_eq!(
                fixture
                    .imp()
                    .canvas_state_stack
                    .visible_child_name()
                    .as_deref(),
                Some("document")
            );
            // The runtime cache answers with the same document.
            assert_eq!(fixture.canvas_loads(), vec![("F1".to_string(), false)]);
            fixture.loaded("F1", &document);

            assert_eq!(view.generation(), generation, "no canvas rebuild");
            assert_eq!(view.shown_root().as_ref(), Some(&root));
            assert_eq!(
                fixture.imp().canvas_document_box.first_child().as_ref(),
                Some(root.upcast_ref::<gtk::Widget>())
            );
        });
    }
}

#[path = "canvas_tabs_fresh_tests.rs"]
mod fresh;
#[path = "canvas_tabs_polish_tests.rs"]
mod polish;
