use super::*;

mod graphical {
    use super::*;
    use crate::timeline::tests::{
        pump, run_gtk_test, save_test_image, wait_for, ManualDecodes, TempTestDir,
    };
    use crate::window::media_popout::tests::graphical::{open_image, test_window, with_viewer};

    /// The text of every mapped label under `widget`, button labels included.
    fn labels(widget: &gtk::Widget) -> Vec<String> {
        let mut found = Vec::new();
        if let Some(label) = widget.downcast_ref::<gtk::Label>() {
            if label.is_mapped() {
                found.push(label.text().to_string());
            }
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            found.extend(labels(&current));
            child = current.next_sibling();
        }
        found
    }

    fn toast_labels(window: &ConduitWindow) -> Vec<String> {
        labels(with_viewer(window, |viewer| viewer.toasts.clone()).upcast_ref())
    }

    fn wait_for_toast(window: &ConduitWindow, text: &str) {
        wait_for(
            5000,
            text,
            || format!("{:?}", toast_labels(window)),
            || {
                toast_labels(window)
                    .iter()
                    .any(|label| label.contains(text))
            },
        );
    }

    fn menu_labels(window: &ConduitWindow) -> Vec<String> {
        let menu = window
            .show_media_context_menu(5.0, 5.0)
            .expect("context menu");
        pump(50);
        let found = labels(menu.upcast_ref());
        menu.unparent();
        found
    }

    fn save(window: &ConduitWindow, source: &Path, destination: &Path) {
        let url = with_viewer(window, |viewer| viewer.gallery[viewer.index].url.clone());
        window.copy_media(source, gio::File::for_path(destination), url);
    }

    #[test]
    fn saved_media_offers_open_and_show_in_folder_until_the_viewer_closes() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-save");
            let source = dir.path().join("photo.png");
            let other = dir.path().join("other.png");
            save_test_image(&source, "png", 90, 60);
            save_test_image(&other, "png", 60, 90);
            // Not markup, though it looks like it.
            let destination = dir.path().join("a <b> & c.png");
            let window = test_window();
            open_image(&window, &decodes, &source);
            pump(300);
            assert_eq!(menu_labels(&window), ["Save As…"]);

            save(&window, &source, &destination);
            wait_for_toast(&window, "a <b> & c.png");
            assert!(toast_labels(&window).contains(&"Open".to_string()));
            assert_eq!(
                std::fs::read(&destination).expect("saved copy"),
                std::fs::read(&source).expect("source")
            );
            assert_eq!(menu_labels(&window), ["Save As…", "Show in Folder"]);

            // Another item was not saved; the first one still is.
            open_image(&window, &decodes, &other);
            assert_eq!(menu_labels(&window), ["Save As…"]);
            open_image(&window, &decodes, &source);
            assert_eq!(menu_labels(&window), ["Save As…", "Show in Folder"]);

            // The toast shows in the popout too.
            window.pop_out_media_viewer();
            save(&window, &source, &dir.path().join("again.png"));
            wait_for_toast(&window, "again.png");

            window.close_media_viewer();
            // A save that lands after closing leaves no toast behind.
            save(&window, &source, &dir.path().join("late.png"));
            pump(200);
            open_image(&window, &decodes, &source);
            pump(300);
            assert_eq!(menu_labels(&window), ["Save As…"]);
            assert_eq!(toast_labels(&window), Vec::<String>::new());
            window.destroy();
        });
    }

    #[test]
    fn a_failed_save_is_reported_in_the_viewer_without_open() {
        run_gtk_test(|| {
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-save-failed");
            let source = dir.path().join("photo.png");
            save_test_image(&source, "png", 90, 60);
            let window = test_window();
            open_image(&window, &decodes, &source);
            save(&window, &source, &dir.path().join("missing/photo.png"));
            wait_for_toast(&window, "Could not save media");
            assert!(!toast_labels(&window).contains(&"Open".to_string()));
            assert_eq!(menu_labels(&window), ["Save As…"]);
            window.destroy();
        });
    }
}
