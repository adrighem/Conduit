use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gettextrs::gettext;
use gtk::prelude::*;
use gtk::{Box, Button, Orientation};

use super::actions::{
    dispatch_timeline_action, ActionSlot, HoveredMessage, OwnMessageActions, TimelineAction,
};
use super::reactions::{
    load_add_reaction_widget, resolve_reaction_emoji_widget, QUICK_BAR_ADD_REACTION_ICON_SIZE,
    QUICK_BAR_EMOJI_SIZE,
};
use crate::message_markup::MessageRenderContext;

// One passive controller per timeline. Reuse the overflow button so the menu
// snapshots exactly the same target and permissions as a click on "…".
pub(super) fn attach_message_click(
    overlay: &gtk::Overlay,
    bar: &Box,
    hovered: &Rc<RefCell<Option<HoveredMessage>>>,
    actions: &ActionSlot,
    pending: Rc<RefCell<Option<gtk::glib::SourceId>>>,
) {
    use gtk::{gdk, glib};
    // Observe both presses before a selectable label can claim the sequence.
    // Use native click timing and the same link/control exclusions as the menu.
    let double = gtk::GestureClick::new();
    double.set_button(gdk::BUTTON_PRIMARY);
    double.set_propagation_phase(gtk::PropagationPhase::Capture);
    let active = Rc::downgrade(hovered);
    let actions = Rc::downgrade(actions);
    let first = RefCell::new(None::<HoveredMessage>);
    double.connect_pressed(move |gesture, count, x, y| {
        use gdk::ModifierType as M;
        let previous = first.take();
        if gesture
            .current_event_state()
            .intersects(M::SHIFT_MASK | M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK)
        {
            return;
        }
        let Some(root) = gesture.widget() else { return };
        let Some(target) = root.pick(x, y, gtk::PickFlags::DEFAULT) else {
            return;
        };
        let Some(message) = active.upgrade().and_then(|h| h.borrow().clone()) else {
            return;
        };
        if !message_click_target(&root, &message.row, &target, x, y) {
            return;
        }
        if count == 1 {
            first.replace(Some(message));
        } else if count == 2 && previous.is_some_and(|p| p.ts == message.ts && p.row == message.row)
        {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(slot) = actions.upgrade() {
                dispatch_timeline_action(&slot, TimelineAction::OpenThread(message.ts));
            }
        }
    });
    overlay.add_controller(double);
    let controller = gtk::EventControllerLegacy::new();
    controller.set_propagation_phase(gtk::PropagationPhase::Capture);
    let pressed = Cell::new(None::<(f64, f64)>);
    let last_position = Cell::new((0.0, 0.0));
    let hovered = Rc::downgrade(hovered);
    let bar = bar.downgrade();
    controller.connect_event(move |controller, event| {
        use gdk::ModifierType as M;
        let proceed = glib::Propagation::Proceed;
        if matches!(
            event.event_type(),
            gdk::EventType::ButtonPress | gdk::EventType::Scroll | gdk::EventType::KeyPress
        ) {
            pressed.set(None);
            if let Some(id) = pending.borrow_mut().take() {
                id.remove();
                let (last_x, last_y) = last_position.get();
                if event
                    .position()
                    .is_some_and(|(x, y)| (x - last_x).hypot(y - last_y) <= 5.0)
                {
                    return proceed;
                }
            }
        }
        // A drag that returns to the starting point is still a drag.
        if event.event_type() == gdk::EventType::MotionNotify {
            if let (Some((sx, sy)), Some((x, y))) = (pressed.get(), event.position()) {
                if (x - sx).hypot(y - sy) > 4.0 {
                    pressed.set(None);
                }
            }
            return proceed;
        }
        let Some(button) = event.downcast_ref::<gdk::ButtonEvent>() else {
            return proceed;
        };
        let Some((x, y)) = event.position() else {
            return proceed;
        };
        if button.button() != 1
            || event
                .modifier_state()
                .intersects(M::SHIFT_MASK | M::CONTROL_MASK | M::ALT_MASK | M::SUPER_MASK)
        {
            return proceed;
        }
        if event.event_type() == gdk::EventType::ButtonPress {
            pressed.set(Some((x, y)));
            return proceed;
        }
        let Some((start_x, start_y)) = pressed.take() else {
            return proceed;
        };
        if event.event_type() != gdk::EventType::ButtonRelease
            || (x - start_x).hypot(y - start_y) > 4.0
        {
            return proceed;
        }
        let Some(window) = controller
            .widget()
            .and_then(|w| w.root())
            .and_downcast::<gtk::Window>()
        else {
            return proceed;
        };
        let (Some(hovered), Some(bar)) = (hovered.upgrade(), bar.upgrade()) else {
            return proceed;
        };
        let Some(message) = hovered.borrow().clone() else {
            return proceed;
        };
        let Some(target) = window.pick(x, y, gtk::PickFlags::DEFAULT) else {
            return proceed;
        };
        if !message_click_target(window.upcast_ref(), &message.row, &target, x, y) {
            return proceed;
        }
        let Some(menu) = bar.last_child().and_downcast::<gtk::MenuButton>() else {
            return proceed;
        };
        // A normal click on selectable text is also a message click. Let
        // GTK place the caret first, then check for an actual selection.
        // Give GTK its double-click interval for thread opening. Recheck the
        // row because scrolling can recycle the toolbar while we wait.
        let delay = window.settings().gtk_double_click_time().max(1) as u64;
        let menu = menu.downgrade();
        let target = target.downgrade();
        let pending_id = pending.clone();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || {
            pending_id.borrow_mut().take();
            let (Some(menu), Some(target)) = (menu.upgrade(), target.upgrade()) else {
                return;
            };
            if !menu.is_mapped()
                || !target.is_mapped()
                || !hovered
                    .borrow()
                    .as_ref()
                    .is_some_and(|h| h.ts == message.ts && h.row == message.row)
                || has_selected_text(&target, &message.row)
            {
                return;
            }
            menu.popup();
        });
        last_position.set((x, y));
        pending.replace(Some(id));
        proceed
    });
    overlay.add_controller(controller);
}

fn has_selected_text(target: &gtk::Widget, row: &gtk::Widget) -> bool {
    std::iter::successors(Some(target.clone()), |w| w.parent())
        .take_while(|w| w != row)
        .any(|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.selection_bounds().is_some())
                || w.downcast_ref::<gtk::TextView>()
                    .is_some_and(|v| v.buffer().has_selection())
        })
}

#[cfg(test)]
mod graphical {
    use super::*;
    use crate::timeline::tests::run_gtk_test;

    #[test]
    fn message_click_distinguishes_carets_from_selections_and_controls() {
        run_gtk_test(|| {
            let row = Box::new(Orientation::Vertical, 0);
            let label = gtk::Label::new(Some("incoming message"));
            label.set_selectable(true);
            let view = gtk::TextView::new();
            view.set_editable(false);
            view.buffer().set_text("incoming message");
            let button = Button::with_label("React");
            row.append(&label);
            row.append(&view);
            row.append(&button);
            let root = row.upcast_ref();
            assert!(message_click_target(root, root, label.upcast_ref(), 0., 0.));
            assert!(!message_click_target(
                root,
                root,
                button.upcast_ref(),
                0.,
                0.
            ));
            label.select_region(2, 2);
            assert!(!has_selected_text(label.upcast_ref(), root));
            label.select_region(2, 6);
            assert!(has_selected_text(label.upcast_ref(), root));
            let buffer = view.buffer();
            buffer.place_cursor(&buffer.start_iter());
            assert!(!has_selected_text(view.upcast_ref(), root));
            buffer.select_range(&buffer.start_iter(), &buffer.end_iter());
            assert!(has_selected_text(view.upcast_ref(), root));
        });
    }
}

fn message_click_target(
    root: &gtk::Widget,
    row: &gtk::Widget,
    target: &gtk::Widget,
    x: f64,
    y: f64,
) -> bool {
    let mut node = Some(target.clone());
    while let Some(widget) = node {
        if widget == *row {
            return true;
        }
        if widget.is::<Button>()
            || widget.is::<gtk::MenuButton>()
            || widget.is::<gtk::Editable>()
            || widget.has_css_class("timeline-image-container")
            || widget.has_css_class("timeline-video-container")
            || widget.has_css_class("file-card")
            || widget.has_css_class("timeline-avatar")
            || widget
                .downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.current_uri().is_some())
        {
            return false;
        }
        if let Some(view) = widget.downcast_ref::<gtk::TextView>() {
            let Some(point) =
                root.compute_point(view, &gtk::graphene::Point::new(x as f32, y as f32))
            else {
                return false;
            };
            let (bx, by) = view.window_to_buffer_coords(
                gtk::TextWindowType::Widget,
                point.x() as i32,
                point.y() as i32,
            );
            if view.is_editable()
                || view.iter_at_location(bx, by).is_some_and(|iter| {
                    iter.tags().iter().any(|tag| {
                        tag.name()
                            .is_some_and(|name| name.starts_with("conduit-link-"))
                    })
                })
            {
                return false;
            }
        }
        node = widget.parent();
    }
    false
}

/// Shared hover state the quick bar buttons need to cooperate with the row.
pub(crate) struct QuickBarState<'a> {
    pub(crate) on_action: &'a ActionSlot,
    pub(crate) hover_generation: &'a Rc<Cell<u64>>,
    pub(crate) hovered: &'a Rc<RefCell<Option<HoveredMessage>>>,
    pub(crate) current_popover: &'a Rc<RefCell<Option<gtk::Popover>>>,
    pub(crate) bar_motion: &'a gtk::EventControllerMotion,
    pub(crate) can_mark_unread: bool,
    /// What the hovered message offers when it is the user's own.
    pub(crate) own: OwnMessageActions,
}

/// What the quick bar's buttons were built from.
#[derive(PartialEq)]
struct QuickBarKey {
    recent_reactions: Vec<String>,
    custom_emojis: Arc<HashMap<String, String>>,
    can_mark_unread: bool,
}

/// The quick bar's buttons, built once and pointed at the hovered message.
/// Hovering another row only swaps the target; the buttons are rebuilt when
/// the recent reactions, custom emoji or mark-unread offer change.
#[derive(Default)]
pub(crate) struct QuickBarCache {
    target: Rc<RefCell<String>>,
    /// Differs per message, so the menu reads it when it opens instead of
    /// the bar being rebuilt for it.
    own: Rc<Cell<OwnMessageActions>>,
    built: RefCell<Option<QuickBarKey>>,
}

#[cfg(test)]
thread_local! {
    /// Quick bars built on this thread.
    pub(crate) static QUICK_BAR_BUILDS: Cell<usize> = const { Cell::new(0) };
}

/// Shows `quick_bar` for the message `ts`, rebuilding its buttons only when
/// what they show changed since the last hover.
pub(crate) fn show_quick_bar_for(
    quick_bar: &Box,
    cache: &QuickBarCache,
    ts: &str,
    context: &MessageRenderContext,
    state: &QuickBarState<'_>,
) {
    ts.clone_into(&mut cache.target.borrow_mut());
    cache.own.set(state.own);
    let unchanged = cache.built.borrow().as_ref().is_some_and(|built| {
        built.recent_reactions == context.recent_reactions
            && Arc::ptr_eq(&built.custom_emojis, &context.custom_emojis)
            && built.can_mark_unread == state.can_mark_unread
    });
    if unchanged {
        return;
    }
    let key = QuickBarKey {
        recent_reactions: context.recent_reactions.clone(),
        custom_emojis: context.custom_emojis.clone(),
        can_mark_unread: state.can_mark_unread,
    };
    build_quick_bar(
        quick_bar,
        &cache.target,
        &cache.own,
        &crate::message_markup::recent_reactions(context),
        context,
        state,
    );
    cache.built.replace(Some(key));
}

/// Marks the quick bar's recent reaction buttons.
const QUICK_REACTION_CLASS: &str = "quick-reaction";

/// Below this pane width the quick bar drops its recent reactions and keeps
/// "Add reaction..." and the message actions, so it covers less of a message
/// that has little room to begin with.
pub(crate) const QUICK_BAR_COMPACT_BELOW: i32 = 560;

/// Hides or shows the recent reaction buttons without rebuilding the bar.
pub(crate) fn set_quick_bar_compact(quick_bar: &Box, compact: bool) {
    let mut child = quick_bar.first_child();
    while let Some(widget) = child {
        if widget.has_css_class(QUICK_REACTION_CLASS) {
            widget.set_visible(!compact);
        }
        child = widget.next_sibling();
    }
}

/// Builds `quick_bar`'s buttons for the message `ts`, uncached.
#[cfg(test)]
pub(crate) fn rebuild_quick_bar(
    quick_bar: &Box,
    ts: &str,
    reactions: &[crate::emoji::EmojiEntry],
    context: &MessageRenderContext,
    state: &QuickBarState<'_>,
) {
    let target = Rc::new(RefCell::new(ts.to_string()));
    let own = Rc::new(Cell::new(state.own));
    build_quick_bar(quick_bar, &target, &own, reactions, context, state);
}

/// Builds `quick_bar`'s buttons; each acts on the message `target` names
/// when clicked.
fn build_quick_bar(
    quick_bar: &Box,
    target: &Rc<RefCell<String>>,
    own: &Rc<Cell<OwnMessageActions>>,
    reactions: &[crate::emoji::EmojiEntry],
    context: &MessageRenderContext,
    state: &QuickBarState<'_>,
) {
    #[cfg(test)]
    QUICK_BAR_BUILDS.with(|builds| builds.set(builds.get() + 1));
    let QuickBarState {
        on_action,
        hover_generation,
        hovered,
        current_popover,
        bar_motion,
        can_mark_unread,
        own: _,
    } = *state;
    // Pop down any open popover before removing its parent menu button.
    let existing_popover = current_popover.borrow().clone();
    if let Some(popover) = existing_popover {
        popover.popdown();
    }
    while let Some(child) = quick_bar.first_child() {
        quick_bar.remove(&child);
    }

    let emoji_catalog = crate::emoji::EmojiCatalog::new(&context.custom_emojis);

    for entry in reactions {
        let btn = Button::new();
        btn.set_focus_on_click(false);
        let widget = resolve_reaction_emoji_widget(
            &entry.name,
            &entry.name,
            context,
            &emoji_catalog,
            QUICK_BAR_EMOJI_SIZE,
        );
        btn.set_child(Some(&widget));
        btn.add_css_class("flat");
        btn.add_css_class("circular");
        btn.add_css_class(QUICK_REACTION_CLASS);
        btn.set_tooltip_text(Some(&format!(":{}:", entry.name)));
        let target = target.clone();
        let name = entry.name.clone();
        let on_action = on_action.clone();
        btn.connect_clicked(move |_| {
            dispatch_timeline_action(
                &on_action,
                TimelineAction::ToggleReaction {
                    ts: target.borrow().clone(),
                    name: name.clone(),
                    add: true,
                },
            );
        });
        quick_bar.append(&btn);
    }

    let add_btn = Button::new();
    add_btn.set_focus_on_click(false);
    add_btn.set_child(Some(&load_add_reaction_widget(
        QUICK_BAR_ADD_REACTION_ICON_SIZE,
        QUICK_BAR_EMOJI_SIZE,
    )));
    add_btn.add_css_class("flat");
    add_btn.add_css_class("circular");
    add_btn.set_tooltip_text(Some("Add reaction..."));
    {
        let custom_emojis = context.custom_emojis.clone();
        let target = target.clone();
        let on_action = on_action.clone();
        let weak_add_btn = add_btn.downgrade();
        add_btn.connect_clicked(move |_| {
            let Some(btn) = weak_add_btn.upgrade() else {
                return;
            };
            let on_action = on_action.clone();
            // The picker outlives the hover: react to the message it opened for.
            let ts = target.borrow().clone();
            let picker = crate::emoji_picker_window::EmojiPickerWindow::new(
                &btn,
                &custom_emojis,
                move |selected_name| {
                    let clean = selected_name.trim().trim_matches(':');
                    if !clean.is_empty() {
                        dispatch_timeline_action(
                            &on_action,
                            TimelineAction::ToggleReaction {
                                ts: ts.clone(),
                                name: clean.to_string(),
                                add: true,
                            },
                        );
                    }
                },
            );
            picker.present();
        });
    }
    quick_bar.append(&add_btn);

    quick_bar.append(&gtk::Separator::new(Orientation::Vertical));

    let reply_btn = Button::from_icon_name("mail-reply-sender-symbolic");
    reply_btn.set_focus_on_click(false);
    reply_btn.add_css_class("flat");
    reply_btn.add_css_class("circular");
    reply_btn.set_tooltip_text(Some("Reply in thread"));
    {
        let target = target.clone();
        let on_action = on_action.clone();
        reply_btn.connect_clicked(move |_| {
            dispatch_timeline_action(
                &on_action,
                TimelineAction::OpenThread(target.borrow().clone()),
            );
        });
    }
    quick_bar.append(&reply_btn);

    let forward_btn = Button::from_icon_name("mail-forward-symbolic");
    forward_btn.set_focus_on_click(false);
    forward_btn.add_css_class("flat");
    forward_btn.add_css_class("circular");
    forward_btn.set_tooltip_text(Some("Forward message..."));
    {
        let target = target.clone();
        let on_action = on_action.clone();
        forward_btn.connect_clicked(move |_| {
            dispatch_timeline_action(
                &on_action,
                TimelineAction::ForwardMessage(target.borrow().clone()),
            );
        });
    }
    quick_bar.append(&forward_btn);

    let overflow_btn = gtk::MenuButton::new();
    overflow_btn.set_focus_on_click(false);
    overflow_btn.set_icon_name("view-more-symbolic");
    overflow_btn.add_css_class("flat");
    overflow_btn.add_css_class("circular");
    overflow_btn.set_tooltip_text(Some("More actions"));

    let popover = gtk::Popover::new();
    let popover_box = Box::new(Orientation::Vertical, 0);
    // The message the menu opened for: hovers while it is open must not
    // retarget its actions.
    let menu_target = Rc::new(RefCell::new(String::new()));

    let copy_link_btn = Button::with_label("Copy link");
    copy_link_btn.set_focus_on_click(false);
    copy_link_btn.add_css_class("flat");
    {
        let target = menu_target.clone();
        let on_action = on_action.clone();
        let popover_weak = popover.downgrade();
        copy_link_btn.connect_clicked(move |_| {
            dispatch_timeline_action(
                &on_action,
                TimelineAction::CopyMessageLink(target.borrow().clone()),
            );
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
        });
    }
    popover_box.append(&copy_link_btn);

    let copy_text_btn = Button::with_label("Copy message");
    copy_text_btn.set_focus_on_click(false);
    copy_text_btn.add_css_class("flat");
    {
        let target = menu_target.clone();
        let on_action = on_action.clone();
        let popover_weak = popover.downgrade();
        copy_text_btn.connect_clicked(move |_| {
            dispatch_timeline_action(
                &on_action,
                TimelineAction::CopyMessageText(target.borrow().clone()),
            );
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
        });
    }
    popover_box.append(&copy_text_btn);

    let copy_details_btn = Button::with_label("Copy with details");
    copy_details_btn.set_focus_on_click(false);
    copy_details_btn.add_css_class("flat");
    {
        let target = menu_target.clone();
        let on_action = on_action.clone();
        let popover_weak = popover.downgrade();
        copy_details_btn.connect_clicked(move |_| {
            dispatch_timeline_action(
                &on_action,
                TimelineAction::CopyMessageWithMetadata(target.borrow().clone()),
            );
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
        });
    }
    popover_box.append(&copy_details_btn);

    if can_mark_unread {
        let unread_btn = Button::with_label("Mark unread");
        unread_btn.set_focus_on_click(false);
        unread_btn.add_css_class("flat");
        {
            let target = menu_target.clone();
            let on_action = on_action.clone();
            let popover_weak = popover.downgrade();
            unread_btn.connect_clicked(move |_| {
                dispatch_timeline_action(
                    &on_action,
                    TimelineAction::MarkUnread(target.borrow().clone()),
                );
                if let Some(p) = popover_weak.upgrade() {
                    p.popdown();
                }
            });
        }
        popover_box.append(&unread_btn);
    }

    let edit_btn = Button::with_label(&gettext("Edit message"));
    edit_btn.set_focus_on_click(false);
    edit_btn.add_css_class("flat");
    edit_btn.set_visible(own.get().can_edit);
    {
        let target = menu_target.clone();
        let on_action = on_action.clone();
        let popover_weak = popover.downgrade();
        edit_btn.connect_clicked(move |_| {
            // Closed first: editing moves the focus to the composer.
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
            dispatch_timeline_action(
                &on_action,
                TimelineAction::EditMessage(target.borrow().clone()),
            );
        });
    }
    popover_box.append(&edit_btn);

    let delete_btn = Button::with_label(&gettext("Delete message…"));
    delete_btn.set_focus_on_click(false);
    delete_btn.add_css_class("flat");
    delete_btn.add_css_class("error");
    delete_btn.set_visible(own.get().can_delete);
    {
        let target = menu_target.clone();
        let on_action = on_action.clone();
        let popover_weak = popover.downgrade();
        delete_btn.connect_clicked(move |_| {
            dispatch_timeline_action(
                &on_action,
                TimelineAction::DeleteMessage(target.borrow().clone()),
            );
            if let Some(p) = popover_weak.upgrade() {
                p.popdown();
            }
        });
    }
    popover_box.append(&delete_btn);

    popover.set_child(Some(&popover_box));
    *current_popover.borrow_mut() = Some(popover.clone());

    {
        let target = target.clone();
        let own = own.clone();
        let edit_btn_weak = edit_btn.downgrade();
        let delete_btn_weak = delete_btn.downgrade();
        let hover_generation = hover_generation.clone();
        popover.connect_show(move |p| {
            hover_generation.set(hover_generation.get().wrapping_add(1));
            menu_target.replace(target.borrow().clone());
            if let Some(button) = edit_btn_weak.upgrade() {
                button.set_visible(own.get().can_edit);
            }
            if let Some(button) = delete_btn_weak.upgrade() {
                button.set_visible(own.get().can_delete);
            }
            crate::debug::log(
                "quickbar",
                &format!("popover show is_visible={}", p.is_visible()),
            );
        });
    }
    {
        let hover_generation = hover_generation.clone();
        let hovered = hovered.clone();
        let bar_motion = bar_motion.clone();
        let quick_bar_weak = quick_bar.downgrade();
        popover.connect_closed(move |p| {
            // Invalidate any pending leave-hide timer from before the popover
            // took or released the grab.
            hover_generation.set(hover_generation.get().wrapping_add(1));
            let bar_contains_pointer = bar_motion.contains_pointer();
            let row_contains_pointer = hovered
                .borrow()
                .as_ref()
                .is_some_and(|current| widget_contains_pointer(&current.row));
            let contains_pointer = bar_contains_pointer || row_contains_pointer;
            crate::debug::log(
                "quickbar",
                &format!(
                    "popover closed is_visible={} bar_contains_pointer={bar_contains_pointer} row_contains_pointer={row_contains_pointer}",
                    p.is_visible()
                ),
            );
            // The pointer never crosses the bar's boundary while the popover
            // has the grab, so no fresh `Enter` arrives here to tell us the
            // user is still hovering - ask the motion controllers directly
            // instead of guessing from stale crossing events.
            if !contains_pointer {
                *hovered.borrow_mut() = None;
                if let Some(bar) = quick_bar_weak.upgrade() {
                    bar.set_visible(false);
                    crate::debug::log("quickbar", "popover closed -> hiding quick bar");
                }
            } else {
                crate::debug::log(
                    "quickbar",
                    "popover closed -> pointer still over bar or row, keeping it visible",
                );
            }
        });
    }

    overflow_btn.set_popover(Some(&popover));
    quick_bar.append(&overflow_btn);
}

fn widget_contains_pointer(widget: &gtk::Widget) -> bool {
    widget
        .observe_controllers()
        .into_iter()
        .filter_map(|item| item.ok()?.downcast::<gtk::EventControllerMotion>().ok())
        .any(|motion| motion.contains_pointer())
}
