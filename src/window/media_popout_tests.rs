use super::*;

pub(in crate::window) mod graphical {
    use super::*;
    use crate::timeline::tests::{
        pump, run_gtk_test, save_test_image, wait_for, ManualDecodes, TempTestDir,
    };
    use crate::window::tests::graphical::ensure_test_window_resources;

    pub(in crate::window) fn test_window() -> ConduitWindow {
        crate::http_client::ensure_tls_crypto_provider();
        ensure_test_window_resources();
        let _ = adw::init();
        sourceview5::init();
        let window = glib::Object::new::<ConduitWindow>();
        window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::ConnectRequested);
        window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::Authenticated);
        window.show_workspace(crate::models::AuthInfo {
            user_id: Some("UTEST".to_string()),
            ..Default::default()
        });
        let conversation = serde_json::from_value(serde_json::json!({
            "id": "C1", "name": "planning", "is_channel": true,
        }))
        .expect("test conversation");
        window.populate_conversations(vec![conversation]);
        window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::SyncCompleted);
        window.select_conversation("C1", "planning");
        window.set_default_size(1000, 700);
        window.present();
        pump(50);
        window
    }

    pub(in crate::window) fn open_image(
        window: &ConduitWindow,
        decodes: &ManualDecodes,
        path: &Path,
    ) {
        window.open_media_viewer(MediaGalleryItem {
            url: format!("https://files.slack.com/{}", path.display()),
            name: "photo.png".to_string(),
            kind: MediaKind::Image,
        });
        window.present_loaded_media(path.to_path_buf(), "image/png");
        decodes.finish_all();
    }

    pub(in crate::window) fn with_viewer<T>(
        window: &ConduitWindow,
        read: impl Fn(&MediaViewer) -> T,
    ) -> T {
        read(window.imp().media_viewer.borrow().as_ref().expect("viewer"))
    }

    /// Waits until the picture is laid out at `zoom` times the size that fits
    /// the viewport.
    fn wait_for_zoom(window: &ConduitWindow, natural: (i32, i32), zoom: f64) {
        let sizes = || {
            with_viewer(window, |viewer| {
                let scroller = &viewer.image_scroller;
                let viewport = (scroller.width(), scroller.height());
                let picture = &viewer.image.picture;
                (
                    viewport,
                    (picture.width(), picture.height()),
                    media_zoom_size(natural, viewport, zoom),
                )
            })
        };
        wait_for(
            5000,
            "the picture to have the zoomed size",
            || format!("(viewport, picture, expected) = {:?}", sizes()),
            || {
                let (viewport, picture, expected) = sizes();
                viewport.0 > 1 && picture == expected
            },
        );
    }

    #[test]
    fn zoom_grows_past_the_viewport_with_its_aspect_ratio_and_centre() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-zoom");
            let window = test_window();
            // Larger than the viewport, and smaller than it.
            for (name, natural) in [("large.png", (1600, 900)), ("small.png", (90, 60))] {
                let path = dir.path().join(name);
                save_test_image(&path, "png", natural.0, natural.1);
                open_image(&window, &decodes, &path);
                wait_for_zoom(&window, natural, 1.0);
                assert!(!window.media_image_overflows());
                window.adjust_media_zoom(4.0);
                wait_for_zoom(&window, natural, 4.0);
                window.adjust_media_zoom(100.0);
                wait_for_zoom(&window, natural, 8.0);
                window.reset_media_zoom();
                wait_for_zoom(&window, natural, 1.0);
            }

            let path = dir.path().join("large.png");
            open_image(&window, &decodes, &path);
            window.adjust_media_zoom(4.0);
            wait_for_zoom(&window, (1600, 900), 4.0);
            assert!(window.media_image_overflows());
            let adjustment = with_viewer(&window, |viewer| viewer.image_scroller.hadjustment());
            let centre = (adjustment.value() + adjustment.page_size() / 2.0) / adjustment.upper();
            assert!((centre - 0.5).abs() < 0.01, "centre moved to {centre}");
            window.destroy();
        });
    }

    #[test]
    fn popout_takes_the_viewer_and_closing_it_returns_the_viewer() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-popout");
            let path = dir.path().join("photo.png");
            save_test_image(&path, "png", 1600, 900);
            let window = test_window();
            open_image(&window, &decodes, &path);
            wait_for_zoom(&window, (1600, 900), 1.0);

            window.pop_out_media_viewer();
            let popout = with_viewer(&window, |viewer| viewer.popout.clone()).expect("popout");
            assert!(popout.is_maximized());
            assert_eq!(popout.title().as_deref(), Some("photo.png"));
            assert_eq!(window.media_viewer_window(), popout);
            with_viewer(&window, |viewer| {
                assert!(viewer.root.is_ancestor(&popout));
                assert_eq!(
                    viewer.surface_stack.visible_child_name().as_deref(),
                    Some("native_timeline")
                );
            });
            // The image refits to its new window, and still zooms.
            wait_for_zoom(&window, (1600, 900), 1.0);
            popout.unmaximize();
            popout.set_default_size(500, 400);
            wait_for_zoom(&window, (1600, 900), 1.0);
            window.adjust_media_zoom(2.0);
            wait_for_zoom(&window, (1600, 900), 2.0);

            // Another image opens in the same popout.
            open_image(&window, &decodes, &path);
            assert_eq!(
                with_viewer(&window, |viewer| viewer.popout.clone()),
                Some(popout.clone())
            );

            popout.close();
            pump(50);
            assert!(!window.media_popped_out());
            with_viewer(&window, |viewer| {
                assert!(viewer.root.is_ancestor(&window));
                assert!(viewer.close_button.get_visible());
                assert!(viewer.image.picture.paintable().is_none());
            });

            // Docked again, the viewer opens in the main window.
            open_image(&window, &decodes, &path);
            wait_for_zoom(&window, (1600, 900), 1.0);
            // Closing the main window leaves no popout behind.
            window.pop_out_media_viewer();
            window.close();
            pump(50);
            assert!(!window.media_popped_out());
        });
    }
}
