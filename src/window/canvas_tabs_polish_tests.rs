//! Graphical tests of the canvas tab behaviour around reloads, scrolling,
//! toasts and timeline cost, on the fixture of `canvas_tabs_tests`.

mod graphical {
    use super::super::graphical::{
        canvas_tab_json, conversation, document, planning, Fixture, CANVAS_HTML,
    };
    use super::super::*;
    use crate::timeline::tests::{pump, pump_until, run_gtk_test};

    fn tall_document(tag: &str) -> Arc<CanvasDocument> {
        let paragraphs = (0..80)
            .map(|index| format!("<p id=\"temp:C:{index}\" class=\"line\">{tag} line {index}</p>"))
            .collect::<String>();
        Arc::new(crate::canvas::convert(&format!(
            "<div class=\"quip-canvas-content\">{paragraphs}</div>"
        )))
    }

    fn starred(mut conversation: SlackConversation) -> SlackConversation {
        conversation.is_starred = Some(true);
        conversation
    }

    #[test]
    fn perf_guard_canvas_updates_queue_no_main() {
        run_gtk_test(|| {
            let fixture = Fixture::with_messages(vec![planning()], 40);
            fixture.select("C1");
            let (builds, rerenders) = fixture.timeline_work();
            assert!(builds > 0, "the timeline rendered its rows");
            let syncs = fixture.imp().canvas_tab_syncs.get();

            // A patch that leaves the properties alone queues no canvas work.
            assert!(fixture
                .window
                .canvas_patch_invalidations(&["C1".to_string()])
                .is_empty());
            fixture.patch_conversation(starred(planning()));
            assert_eq!(fixture.imp().canvas_tab_syncs.get(), syncs);

            // Changed properties re-sync the strip, and only the strip.
            fixture.patch_conversation(conversation(
                "C1",
                "planning",
                serde_json::json!([canvas_tab_json("Tab1", "Renamed", "F1")]),
            ));
            assert_eq!(fixture.imp().canvas_tab_syncs.get(), syncs + 1);
            assert_eq!(
                fixture.toggle_labels(),
                vec![gettext("Messages"), "Renamed".to_string()]
            );

            // Canvas events: open, load, edit, reload, close.
            let document = document();
            fixture.activate(1);
            fixture.loaded("F1", &document);
            fixture.send(RuntimeEventKind::CanvasStale {
                file_id: "F1".to_string(),
            });
            fixture.wait_for_canvas_loads();
            fixture.loaded("F1", &Arc::new(crate::canvas::convert(CANVAS_HTML)));
            fixture.activate(0);
            pump(50);

            assert_eq!(
                fixture.timeline_work(),
                (builds, rerenders),
                "canvas updates must neither rebuild nor re-render the timeline"
            );
        });
    }

    #[test]
    fn timeline_scroll_position_survives_a_visit_to_a_canvas_tab() {
        run_gtk_test(|| {
            let fixture = Fixture::with_messages(vec![planning()], 80);
            fixture.select("C1");
            let vadj = fixture.timeline().scrolled_window.vadjustment();
            pump_until(5000, || vadj.upper() > vadj.page_size() * 2.0);
            assert!(
                vadj.upper() > vadj.page_size() * 2.0,
                "the timeline scrolls"
            );
            // A fresh conversation opens at its newest message; leave it
            // only once that has settled.
            let at_bottom =
                || vadj.value() > 0.0 && vadj.upper() - vadj.page_size() - vadj.value() < 1.0;
            pump_until(5000, at_bottom);
            assert!(at_bottom(), "the timeline opens at its newest message");
            vadj.set_value((vadj.upper() - vadj.page_size()) / 2.0);
            pump(200);
            let before = vadj.value();
            assert!(before > 0.0 && before + vadj.page_size() < vadj.upper());

            fixture.activate(1);
            fixture.loaded("F1", &document());
            fixture.activate(0);
            pump(100);

            assert_eq!(fixture.visible_page(), "messages");
            assert!(
                (vadj.value() - before).abs() < 1.0,
                "scrolled to {} instead of {before}",
                vadj.value()
            );
        });
    }

    #[test]
    fn stale_events_reload_the_visible_canvas_once_edits_settle() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            fixture.activate(1);
            fixture.loaded("F1", &document());
            fixture.canvas_loads();
            let stale = || RuntimeEventKind::CanvasStale {
                file_id: "F1".to_string(),
            };

            // Each edit restarts the wait, so a run of edits outlasting one
            // wait still reloads nothing.
            for _ in 0..4 {
                fixture.send(stale());
                pump(100);
                assert!(fixture.canvas_loads().is_empty());
            }
            assert_eq!(
                fixture.wait_for_canvas_loads(),
                vec![("F1".to_string(), false)]
            );
            assert!(fixture.imp().canvas_stale_timer.borrow().is_none());
            pump(500);
            assert!(fixture.canvas_loads().is_empty(), "one reload per run");

            // Leaving the tab cancels the wait.
            fixture.send(stale());
            fixture.activate(0);
            assert!(fixture.imp().canvas_stale_timer.borrow().is_none());
            pump(500);
            assert!(fixture.canvas_loads().is_empty());

            // So does switching conversation.
            fixture.activate(1);
            fixture.canvas_loads();
            fixture.send(stale());
            fixture.select("C1");
            fixture.window.reset_canvas_tab();
            pump(500);
            assert!(fixture.canvas_loads().is_empty());
        });
    }

    #[test]
    fn a_canvas_opens_at_its_top_and_a_rebuild_keeps_the_place() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");
            let vadj = fixture.imp().canvas_scroller.vadjustment();
            let tall = |vadj: &gtk::Adjustment| vadj.upper() > vadj.page_size() + 400.0;

            fixture.activate(1);
            fixture.loaded("F1", &tall_document("first"));
            pump_until(3000, || tall(&vadj));
            assert!(tall(&vadj), "the canvas scrolls");
            vadj.set_value(300.0);
            pump(50);
            assert!((vadj.value() - 300.0).abs() < 1.0);

            // The same canvas edited: the reader keeps their place.
            fixture.loaded("F1", &tall_document("edited"));
            pump(50);
            assert!((vadj.value() - 300.0).abs() < 1.0);

            // Another canvas starts at its top, not at this offset.
            fixture.activate(2);
            fixture.loaded("F2", &tall_document("second"));
            pump_until(3000, || tall(&vadj));
            assert!(vadj.value() < 1.0, "opened at {}", vadj.value());
        });
    }

    #[test]
    fn canvas_status_messages_show_as_toasts_on_the_canvas_page() {
        run_gtk_test(|| {
            let fixture = Fixture::new(vec![planning()]);
            fixture.select("C1");

            // On Messages the status line is visible, so no toast.
            fixture.window.report_status("on messages");
            assert!(fixture.imp().canvas_toasts_shown.borrow().is_empty());
            assert_eq!(fixture.imp().message_status_label.label(), "on messages");
            fixture.imp().message_status_label.set_label("");

            // No permalink and no workspace address: the hidden status line
            // cannot say so, a toast does.
            fixture.activate(1);
            assert!(fixture
                .window
                .canvas_view()
                .expect("view")
                .permalink()
                .is_none());
            fixture.imp().canvas_open_in_slack_button.emit_clicked();
            fixture.settle();
            assert_eq!(
                *fixture.imp().canvas_toasts_shown.borrow(),
                vec![gettext("This canvas has no Slack link yet")]
            );
            assert_eq!(fixture.imp().message_status_label.label(), "");
        });
    }
}
