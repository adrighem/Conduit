// Context-sensitive shortcuts shared by Slack conversations and threads.
use super::*;
use gtk::gdk::{Key as K, ModifierType as M};

struct Recent {
    popover: gtk::Popover,
    rows: Vec<(String, gtk::Label)>,
    index: usize,
}

impl Drop for Recent {
    fn drop(&mut self) {
        self.popover.popdown();
        self.popover.unparent();
    }
}

impl Recent {
    fn step(&mut self, reverse: bool) {
        self.rows[self.index].1.remove_css_class("accent");
        self.rows[self.index].1.remove_css_class("heading");
        self.index = (self.index + if reverse { self.rows.len() - 1 } else { 1 }) % self.rows.len();
        self.rows[self.index].1.add_css_class("accent");
        self.rows[self.index].1.add_css_class("heading");
    }
}

impl ConduitWindow {
    pub(super) fn telegram_keys_enabled(&self) -> bool {
        self.imp()
            .settings
            .borrow()
            .as_ref()
            .is_some_and(|s| s.boolean(config::TELEGRAM_KEYS))
    }

    fn recent_chats(&self, reverse: bool) -> Option<Recent> {
        let current = self.visible_channel_id();
        let mut rows = Vec::new();
        let list = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let title = gtk::Label::new(Some(&gettext("Recent conversations")));
        title.add_css_class("dim-label");
        title.add_css_class("caption");
        list.append(&title);
        for target in self.imp().navigation_history.borrow().back_entries() {
            let MainNavigationTarget::Conversation(id) = target else {
                continue;
            };
            if Some(id) == current.as_ref() || rows.iter().any(|(key, _)| key == id) {
                continue;
            }
            let label = gtk::Label::new(Some(&self.conversation_title(id)));
            label.set_width_chars(24);
            label.set_max_width_chars(42);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_xalign(0.);
            list.append(&label);
            rows.push((id.clone(), label));
            if rows.len() == 8 {
                break;
            }
        }
        if rows.is_empty() {
            return None;
        }
        let popover = gtk::Popover::new();
        popover.set_has_arrow(false);
        popover.set_autohide(false);
        popover.set_parent(&self.imp().navigation_back_button.get());
        popover.set_child(Some(&list));
        let index = if reverse { 0 } else { rows.len() - 1 };
        let mut recent = Recent {
            popover,
            rows,
            index,
        };
        recent.step(reverse);
        recent.popover.popup();
        Some(recent)
    }

    pub(super) fn setup_telegram_keys(&self) {
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let recent = Rc::new(RefCell::new(None::<Recent>));
        let state = recent.clone();
        let weak = self.downgrade();
        keys.connect_key_released(move |_, key, _, _| {
            if matches!(key, K::Control_L | K::Control_R) {
                let pending = state.borrow_mut().take();
                if let (Some(w), Some(switcher)) = (weak.upgrade(), pending) {
                    let id = switcher.rows[switcher.index].0.clone();
                    drop(switcher);
                    w.select_conversation(&id, &w.conversation_title(&id));
                }
            }
        });
        let state = recent.clone();
        self.connect_is_active_notify(move |w| {
            if !w.is_active() {
                state.borrow_mut().take();
            }
        });
        let weak = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(w) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let mods = mods & (M::CONTROL_MASK | M::SHIFT_MASK | M::ALT_MASK | M::SUPER_MASK);
            let ctrl = M::CONTROL_MASK;
            let shift = M::SHIFT_MASK;
            if recent.borrow().is_some() {
                if matches!(
                    key,
                    K::Tab | K::ISO_Left_Tab | K::Down | K::Up | K::Right | K::Left
                ) {
                    if let Some(s) = recent.borrow_mut().as_mut() {
                        s.step(
                            mods.contains(shift)
                                || matches!(key, K::Up | K::Left | K::ISO_Left_Tab),
                        );
                    }
                } else if matches!(key, K::Escape | K::q | K::Return | K::KP_Enter) {
                    let pending = recent.borrow_mut().take();
                    if matches!(key, K::Return | K::KP_Enter) {
                        if let Some(s) = pending {
                            let id = s.rows[s.index].0.clone();
                            drop(s);
                            w.select_conversation(&id, &w.conversation_title(&id));
                        }
                    }
                }
                return glib::Propagation::Stop;
            }
            if mods.is_empty() && !matches!(key, K::Up | K::Page_Up | K::Page_Down) {
                return glib::Propagation::Proceed;
            }
            if !w.telegram_keys_enabled()
                || w.visible_dialog().is_some()
                || w.imp().content_stack.visible_child_name().as_deref() != Some("workspace")
                || w.imp().media_viewer.borrow().as_ref().is_some_and(|v| {
                    v.surface_stack.visible_child_name().as_deref() == Some("media")
                })
                || w.focus()
                    .is_some_and(|f| f.ancestor(gtk::Popover::static_type()).is_some())
            {
                return glib::Propagation::Proceed;
            }
            let navigation = (mods == ctrl
                && matches!(
                    key,
                    K::Tab | K::Page_Up | K::Page_Down | K::F4 | K::w | K::j | K::f
                ))
                || (mods == (ctrl | shift)
                    && matches!(
                        key,
                        K::Tab
                            | K::ISO_Left_Tab
                            | K::F
                            | K::exclam
                            | K::at
                            | K::numbersign
                            | K::dollar
                            | K::percent
                    ))
                || (mods.contains(M::ALT_MASK)
                    && matches!(key, K::Up | K::Down | K::Left | K::Right | K::Home | K::End))
                || (mods.intersects(ctrl | M::ALT_MASK)
                    && key.to_unicode().is_some_and(|c| ('1'..='8').contains(&c)));
            if navigation && w.message_edit_is_active() {
                w.set_status(&gettext(
                    "Finish editing or press Escape before switching conversations.",
                ));
                return glib::Propagation::Stop;
            }
            if matches!(key, K::Tab | K::ISO_Left_Tab) && (mods == ctrl || mods == (ctrl | shift)) {
                let switcher = w.recent_chats(mods.contains(shift) || key == K::ISO_Left_Tab);
                if switcher.is_none() {
                    w.show_conversation_switcher();
                }
                recent.replace(switcher);
                return glib::Propagation::Stop;
            }
            if w.telegram_key(key, mods) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.add_controller(keys);
    }

    fn telegram_key(&self, key: K, mods: M) -> bool {
        let imp = self.imp();
        let ctrl = M::CONTROL_MASK;
        let alt = M::ALT_MASK;
        let shift = M::SHIFT_MASK;
        let k = key.to_lower();
        let composer = COMPOSER_TARGETS
            .into_iter()
            .find(|t| self.composer_text_view(*t).has_focus());
        if let Some(target) = composer {
            if self
                .composer_completion(target)
                .borrow()
                .as_ref()
                .is_some_and(|c| c.popover.is_visible())
            {
                return false;
            }
            if self.composer_key(target, k, mods) {
                return true;
            }
        }
        if mods == ctrl && matches!(k, K::w | K::F4) {
            self.close();
            return true;
        }
        if mods == ctrl && k == K::j {
            self.show_new_message_picker();
            return true;
        }
        if mods == ctrl && k == K::backslash {
            if let Some(id) = self.visible_channel_id() {
                self.show_sidebar_context_menu(imp.message_title_button.upcast_ref(), &id, None);
            }
            return true;
        }
        if mods == ctrl && k == K::bracketright {
            self.open_message_title_profile();
            return true;
        }
        if (mods == ctrl || mods == (ctrl | shift)) && k == K::r {
            if let Some(id) = self.visible_channel_id() {
                let ts = imp
                    .workspace
                    .view
                    .borrow()
                    .channel_tail_messages(&id)
                    .first()
                    .map(|m| m.ts.clone());
                if let Some(ts) = ts {
                    imp.read_hold.borrow_mut().release(&id);
                    self.mark_conversation_read(&id, &ts);
                }
            }
            return true;
        }
        if (mods == ctrl || mods == (ctrl | shift)) && k == K::f {
            self.focus_workspace_search();
            let index = self
                .visible_channel_id()
                .filter(|_| mods == ctrl)
                .and_then(|id| {
                    let all = imp.workspace.conversations.borrow();
                    let c = all.get(&id)?;
                    let token = crate::secondary_views::conversation_modifier(
                        sidebar::conversation_kind(c),
                        &id,
                        c.user.as_deref(),
                    )?;
                    imp.search_in_options
                        .borrow()
                        .iter()
                        .position(|v| v == &token)
                });
            imp.search_type_dropdown.set_selected(0);
            imp.search_in_dropdown
                .set_selected(index.map_or(0, |i| i as u32 + 1));
            return true;
        }
        if mods == alt && matches!(k, K::Return | K::KP_Enter)
            || mods.is_empty()
                && matches!(k, K::Page_Up | K::Page_Down)
                && is_focus_in_conversation_or_thread(self)
                && composer.is_none_or(|t| self.composer_text_view(t).buffer().char_count() == 0)
        {
            let view = if self.thread_pane().is_open() && composer != Some(ComposerTarget::Message)
            {
                self.thread_pane().native_timeline_view.borrow().clone()
            } else {
                imp.native_timeline_view.borrow().clone()
            };
            if let Some(view) = view {
                let a = view.scrolled_window.vadjustment();
                let value = match k {
                    K::Page_Up => a.value() - a.page_increment(),
                    K::Page_Down => a.value() + a.page_increment(),
                    _ => a.upper() - a.page_size(),
                };
                a.set_value(value);
                return true;
            }
        }
        if mods == (ctrl | shift) && matches!(k, K::Up | K::Down) {
            if composer.is_some_and(|t| self.composer_text_view(t).buffer().char_count() != 0) {
                return false;
            }
            use WorkspaceNavigationSelection::*;
            let current = {
                let v = imp.workspace.view.borrow();
                navigation_selection(v.sidebar_mode(), v.main_view())
            };
            let index = [Messages, Activity, Threads, Files, Saved]
                .iter()
                .position(|v| Some(*v) == current)
                .unwrap_or(0);
            match (index + if k == K::Down { 1 } else { 4 }) % 5 {
                0 => self.show_messages(),
                1 => self.show_activity(),
                2 => self.show_threads(),
                3 => self.show_files(),
                _ => self.show_later(),
            }
            return true;
        }
        if mods == ctrl && k == K::space {
            let thread = self.thread_pane().native_timeline_view.borrow().clone();
            let main = imp.native_timeline_view.borrow().clone();
            return [thread, main]
                .into_iter()
                .flatten()
                .any(|view| view.open_hover_menu());
        }
        if mods == (ctrl | shift) {
            match k {
                K::_1 | K::exclam => self.show_messages(),
                K::_2 | K::at => self.show_activity(),
                K::_3 | K::numbersign => self.show_threads(),
                K::_4 | K::dollar => self.show_files(),
                K::_5 | K::percent => self.show_later(),
                _ => return false,
            }
            return true;
        }
        if mods == ctrl
            && matches!(k, K::Page_Down | K::Page_Up)
            && !imp.canvas_tabs_shown.borrow().is_empty()
        {
            return false;
        }
        let priority = if mods == alt || mods == ctrl {
            k.to_unicode()
                .and_then(|c| c.to_digit(10))
                .filter(|n| (1..=8).contains(n))
        } else {
            None
        };
        let unread = mods == (alt | shift);
        if priority.is_some()
            || ((mods == alt || unread) && matches!(k, K::Up | K::Down))
            || (mods == ctrl && matches!(k, K::Page_Up | K::Page_Down))
            || (mods == (ctrl | alt) && matches!(k, K::Home | K::End))
        {
            let selected = self.visible_channel_id();
            let index = {
                let projection = imp.sidebar_projection.borrow();
                let items = projection.items();
                let here=items.iter().position(|item| matches!(&item.model,SidebarItemModel::Conversation(row) if Some(&row.id)==selected.as_ref()));
                // A starred channel may also appear under Channels.
                let mut seen = std::collections::HashSet::new();
                let choices = items
                    .iter()
                    .enumerate()
                    .filter_map(|(i, item)| {
                        let SidebarItemModel::Conversation(row) = &item.model else {
                            return None;
                        };
                        if priority.is_some()
                            && !matches!(
                                item.key,
                                sidebar::SidebarItemKey::Conversation {
                                    section: Some(SidebarSectionKind::Priority),
                                    ..
                                }
                            )
                        {
                            return None;
                        }
                        if !seen.insert(row.id.as_str())
                            || (unread && (!row.unread || here == Some(i)))
                        {
                            return None;
                        }
                        Some(i)
                    })
                    .collect::<Vec<_>>();
                let mut choices = choices.into_iter();
                match priority {
                    Some(n) => choices.nth(n as usize - 1),
                    None if k == K::Home => choices.next(),
                    None if k == K::End => choices.next_back(),
                    None if matches!(k, K::Up | K::Page_Up) => choices
                        .clone()
                        .rfind(|i| here.is_none_or(|cur| *i < cur))
                        .or_else(|| choices.next_back()),
                    _ => choices
                        .clone()
                        .find(|i| here.is_none_or(|cur| *i > cur))
                        .or_else(|| choices.next()),
                }
            };
            if let Some(index) = index {
                self.activate_sidebar_item(index as u32);
            } else if priority.is_some() {
                self.set_status(&gettext("No visible Priority conversation at that number."));
            } else if unread {
                self.set_status(&gettext("No other unread conversations"));
            }
            return true;
        }
        false
    }
    fn composer_key(&self, target: ComposerTarget, k: K, mods: M) -> bool {
        use ComposerFormatAction as Format;
        let ctrl = M::CONTROL_MASK;
        let shift = M::SHIFT_MASK;
        let view = self.composer_text_view(target);
        let buffer = view.buffer();
        if mods.is_empty()
            && k == K::Up
            && !self.composer_holds_draft(target)
            && !self.message_edit_is_active()
        {
            return self.start_message_edit(target);
        }
        if mods == ctrl
            && matches!(k, K::Up | K::Down)
            && buffer.char_count() == 0
            && !self.message_edit_is_active()
        {
            self.step_reply(k == K::Up);
            return true;
        }
        if mods == ctrl && k == K::s {
            self.stash_draft(target);
            return true;
        }
        if mods == ctrl && k == K::k && buffer.has_selection() {
            if let Some((mut start, mut end)) = buffer.selection_bounds() {
                let offset = start.offset();
                let text = buffer.text(&start, &end, false);
                buffer.begin_user_action();
                buffer.delete(&mut start, &mut end);
                buffer.insert(&mut start, &format!("[{text}](https://)"));
                buffer.end_user_action();
                let url = offset + text.chars().count() as i32 + 3;
                buffer.select_range(&buffer.iter_at_offset(url), &buffer.iter_at_offset(url + 8));
            }
            return true;
        }
        if mods == (ctrl | shift) && k == K::v {
            let original = self.composer_draft_key(target);
            let weak = self.downgrade();
            let cursor = buffer.cursor_position();
            let length = buffer.char_count();
            view.clipboard()
                .read_text_async(None::<&gio::Cancellable>, move |result| {
                    if let (Some(w), Ok(Some(text))) = (weak.upgrade(), result) {
                        if w.composer_draft_key(target) == original
                            && w.composer_text_view(target).has_focus()
                            && buffer.cursor_position() == cursor
                            && buffer.char_count() == length
                        {
                            buffer.begin_user_action();
                            buffer.delete_selection(true, true);
                            buffer.insert_at_cursor(&text);
                            buffer.end_user_action();
                        }
                    }
                });
            return true;
        }
        if mods == (ctrl | shift) && k == K::n {
            if let Some((start, end)) = buffer.selection_bounds() {
                for control in composer_format_controls() {
                    if let Some(tag) = Self::composer_format_tag(control.action) {
                        buffer.remove_tag_by_name(tag, &start, &end);
                    }
                }
            }
            return true;
        }
        let action = match (mods, k) {
            (m, K::b) if m == ctrl => Format::Bold,
            (m, K::i) if m == ctrl => Format::Italic,
            (m, K::u) if m == ctrl => Format::Underline,
            (m, K::m) if m == (ctrl | shift) => Format::InlineCode,
            (m, K::x) if m == (ctrl | shift) => Format::Strike,
            (m, K::greater | K::period) if m == (ctrl | shift) => Format::Quote,
            _ => return false,
        };
        let button = self
            .composer_toolbar(target)
            .borrow()
            .as_ref()
            .and_then(|toolbar| toolbar.buttons.get(&action).cloned());
        if let Some(button) = button {
            button.set_active(!button.is_active());
        }
        true
    }

    fn step_reply(&self, older: bool) {
        let Some(channel) = self.visible_channel_id() else {
            return;
        };
        let current = self.selected_thread_ts();
        let next = {
            let view = self.imp().workspace.view.borrow();
            let mut messages = view.channel_tail_messages(&channel).iter().filter(|m| {
                !m.is_thread_reply()
                    && !m.ts.is_empty()
                    && m.is_ephemeral != Some(true)
                    && m.subtype.as_deref() != Some("tombstone")
            });
            let position = current
                .as_ref()
                .and_then(|ts| messages.clone().position(|m| &m.ts == ts));
            let index = if older {
                Some(position.map_or(0, |i| i + 1))
            } else {
                position.and_then(|i| i.checked_sub(1))
            };
            index.and_then(|i| messages.nth(i)).map(|m| m.ts.clone())
        };
        if let Some(ts) = next {
            self.open_thread(&channel, &ts);
            self.focus_composer();
        } else if !older && current.is_some() {
            self.close_thread();
            self.focus_composer();
        }
    }

    fn stash_draft(&self, target: ComposerTarget) {
        if self.message_edit_is_active() || !self.composer_send_button(target).is_sensitive() {
            return;
        }
        let Some(key) = self.composer_draft_key(target) else {
            return;
        };
        let Some(settings) = self.imp().settings.borrow().clone() else {
            return;
        };
        let stash = DraftKey::new("local-stash", &key.storage_key(), None);
        let mut drafts = self.imp().drafts.borrow().clone();
        let text = self.composer_draft_storage(target);
        let restore = drafts.get(&stash).and_then(decode_rich_composer_draft);
        if !text.is_empty() && restore.is_some() {
            self.set_status(&gettext(
                "Finish this draft before restoring your stashed message.",
            ));
            return;
        }
        let (replacement, status) = if let Some(draft) = restore {
            drafts.remove(&stash);
            drafts.upsert(key, &encode_rich_composer_draft(&draft));
            (draft, gettext("Message restored"))
        } else if !text.is_empty() {
            drafts.upsert(stash, &text);
            drafts.remove(&key);
            (
                RichComposerDraft::default(),
                gettext("Message stashed · Ctrl+S to restore"),
            )
        } else {
            return;
        };
        if DraftSettings::new(settings).save(&drafts).is_err() {
            self.set_status(&gettext("Could not save your draft."));
            return;
        }
        self.imp().drafts.replace(drafts);
        self.set_composer_rich_draft(target, &replacement);
        self.set_status(&status);
    }
}
