//! Graphical tests of tab names and canvas freshness, on the fixture of
//! `canvas_tabs_tests`. A test window is never active, so the poll tests
//! switch the window's active state through `canvas_window_active_override`
//! and `notify("is-active")`.

mod graphical {
    use super::super::graphical::{document, plain, planning, Fixture};
    use super::super::*;
    use crate::timeline::tests::{pump, run_gtk_test};

    /// The file ids of every `LoadCanvasTitles` sent since the last call.
    /// Takes (and drops) the interactive commands first: an earlier durable
    /// action there holds back the background lane, as in the real runtime.
    fn title_requests(fixture: &Fixture) -> Vec<Vec<String>> {
        let runtime = fixture.imp().test_runtime.borrow();
        let runtime = runtime.as_ref().expect("inert test runtime");
        runtime.take_interactive_commands();
        runtime
            .take_background_commands()
            .into_iter()
            .filter_map(|command| match command {
                RuntimeCommand::LoadCanvasTitles { file_ids } => Some(file_ids),
                _ => None,
            })
            .collect()
    }

    fn set_window_active(fixture: &Fixture, active: bool) {
        fixture.imp().canvas_window_active_override.set(active);
        fixture.window.notify("is-active");
    }

    fn poll_running(fixture: &Fixture) -> bool {
        fixture.imp().canvas_poll_timer.borrow().is_some()
    }

    #[test]
    fn unlabeled_tabs_show_canvas_then_their_title_without_a_rebuild() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            // Only the unlabeled tab (F2) is asked about, once.
            assert_eq!(title_requests(&fixture), vec![vec!["F2".to_string()]]);
            assert_eq!(
                fixture.toggle_labels(),
                vec![
                    gettext("Messages"),
                    "Roadmap".to_string(),
                    gettext("Canvas")
                ]
            );
            let bar = fixture.imp().conversation_tab_bar.get();
            let toggle = bar.toggle(2).expect("second canvas toggle");
            let syncs = fixture.imp().canvas_tab_syncs.get();
            let rerenders = fixture.imp().main_message_rerenders.get();

            // A title never overrides Slack's own label.
            fixture.send(RuntimeEventKind::CanvasTitles {
                titles: vec![
                    ("F1".to_string(), "Ignored".to_string()),
                    ("F2".to_string(), "Strategy".to_string()),
                ],
            });
            assert_eq!(
                fixture.toggle_labels(),
                vec![
                    gettext("Messages"),
                    "Roadmap".to_string(),
                    "Strategy".to_string()
                ]
            );
            assert_eq!(bar.toggle(2).as_ref(), Some(&toggle), "renamed in place");
            assert_eq!(
                toggle.tooltip().as_str(),
                gettext("Canvas: {label}").replace("{label}", "Strategy")
            );
            assert_eq!(fixture.imp().canvas_tab_syncs.get(), syncs, "no strip sync");
            assert_eq!(fixture.imp().main_message_rerenders.get(), rerenders);

            // Back on the conversation: the known title asks nothing again,
            // and the rebuilt strip uses it.
            fixture.select("C1");
            assert!(title_requests(&fixture).is_empty());

            // A full load refreshes the title.
            fixture.activate(2);
            fixture.send(RuntimeEventKind::CanvasLoaded {
                file_id: "F2".to_string(),
                title: "Handbook".to_string(),
                permalink: None,
                edited: Some(1),
                document: document(),
            });
            assert_eq!(fixture.toggle_labels()[2], "Handbook");
        });
    }

    #[test]
    fn rebuilt_strip_and_workspace_reset_follow_the_known_titles() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning(), plain()]);
            fixture.select("C1");
            title_requests(&fixture);
            fixture.send(RuntimeEventKind::CanvasTitles {
                titles: vec![("F2".to_string(), "Strategy".to_string())],
            });
            fixture.select("C2");
            fixture.select("C1");
            assert_eq!(fixture.toggle_labels()[2], "Strategy");
            assert!(title_requests(&fixture).is_empty());

            fixture.window.clear_canvas_tabs();
            assert!(fixture.imp().canvas_titles.borrow().is_empty());
            assert!(fixture.imp().canvas_titles_requested.borrow().is_empty());
        });
    }

    #[test]
    fn canvas_poll_revalidates_while_visible_and_active_and_stops_elsewhere() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning(), plain()]);
            fixture.select("C1");
            set_window_active(&fixture, true);
            fixture.activate(1);
            assert_eq!(fixture.canvas_loads(), vec![("F1".to_string(), false)]);
            assert!(poll_running(&fixture));

            // Each interval asks again, without forcing a refetch.
            for _ in 0..2 {
                assert_eq!(
                    fixture.wait_for_canvas_loads(),
                    vec![("F1".to_string(), false)]
                );
            }

            // Messages stops it.
            fixture.activate(0);
            assert!(!poll_running(&fixture));
            pump(600);
            assert!(fixture.canvas_loads().is_empty());

            // A conversation switch stops it.
            fixture.activate(1);
            fixture.canvas_loads();
            assert!(poll_running(&fixture));
            fixture.select("C2");
            assert!(!poll_running(&fixture));
            pump(600);
            assert!(fixture.canvas_loads().is_empty());

            // So does switching from one canvas to another: the timer
            // follows the tab that is up.
            fixture.select("C1");
            fixture.activate(1);
            fixture.activate(2);
            fixture.canvas_loads();
            assert_eq!(
                fixture.wait_for_canvas_loads(),
                vec![("F2".to_string(), false)]
            );
        });
    }

    #[test]
    fn canvas_poll_pauses_while_the_window_is_inactive_and_catches_up() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            set_window_active(&fixture, true);
            fixture.activate(1);
            fixture.canvas_loads();

            // Away: no timer, no requests.
            set_window_active(&fixture, false);
            assert!(!poll_running(&fixture));
            pump(600);
            assert!(fixture.canvas_loads().is_empty());

            // Back after more than an interval: revalidates at once and
            // polls again.
            set_window_active(&fixture, true);
            assert_eq!(fixture.canvas_loads(), vec![("F1".to_string(), false)]);
            assert!(poll_running(&fixture));

            // Back within an interval: nothing at once.
            set_window_active(&fixture, false);
            set_window_active(&fixture, true);
            assert!(fixture.canvas_loads().is_empty());
            assert!(poll_running(&fixture));

            // On Messages, a window gaining focus starts nothing.
            fixture.activate(0);
            set_window_active(&fixture, false);
            set_window_active(&fixture, true);
            assert!(!poll_running(&fixture));
            pump(600);
            assert!(fixture.canvas_loads().is_empty());
        });
    }

    #[test]
    fn perf_guard_canvas_poll_unchanged_builds_zero_widgets() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            let document = document();
            fixture.activate(1);
            fixture.loaded("F1", &document);
            let view = fixture.window.canvas_view().expect("canvas view");
            let root = view.shown_root().expect("rendered canvas");
            let generation = view.generation();
            let page = || {
                fixture
                    .imp()
                    .canvas_state_stack
                    .visible_child_name()
                    .map(|name| name.to_string())
            };

            // An unchanged revalidation answers with the same document.
            for _ in 0..3 {
                fixture.loaded("F1", &document);
            }
            assert_eq!(view.generation(), generation, "no canvas rebuild");
            assert_eq!(view.shown_root().as_ref(), Some(&root));
            assert_eq!(page().as_deref(), Some("document"));

            // A failed background poll keeps the document on screen.
            fixture.send(RuntimeEventKind::CanvasFailed {
                file_id: "F1".to_string(),
                error: CanvasError::Network,
            });
            assert_eq!(page().as_deref(), Some("document"));
            assert_eq!(view.shown_root().as_ref(), Some(&root));

            // A canvas that vanished is shown as such.
            fixture.send(RuntimeEventKind::CanvasFailed {
                file_id: "F1".to_string(),
                error: CanvasError::NoAccess,
            });
            assert_eq!(page().as_deref(), Some("status"));
            assert_eq!(view.status_title(), gettext("No Access"));
        });
    }
}
