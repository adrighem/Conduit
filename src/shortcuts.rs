/* shortcuts.rs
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

type ShortcutGroup = (&'static str, &'static [(&'static str, &'static str)]);
pub const TELEGRAM_GUIDE: &[ShortcutGroup] = &[
    (
        "Conversations",
        &[
            ("Open a Priority conversation", "Ctrl or Alt + 1–8"),
            ("Recent conversations · release Ctrl to open", "Ctrl + Tab"),
            ("Cycle backwards", "Ctrl + Shift + Tab"),
            ("Previous or next conversation", "Alt + ↑ / ↓"),
            ("Skip to unread", "Alt + Shift + ↑ / ↓"),
            ("First or last conversation", "Ctrl + Alt + Home / End"),
            ("Change canvas tab or conversation", "Ctrl + PgUp / PgDn"),
            ("Back or forward", "Alt + ← / →"),
            ("Find a conversation", "Ctrl + K"),
            ("New message", "Ctrl + J"),
            ("Search this conversation", "Ctrl + F"),
            ("Search workspace", "Ctrl + Shift + F"),
            ("Conversation menu", r"Ctrl + \"),
            ("Conversation details", "Ctrl + ]"),
            ("Mark read", "Ctrl + Shift + R"),
            ("Start or join a Slack huddle", "Ctrl + Shift + K"),
            ("Record voice in composer", "Ctrl + R"),
            ("Jump to bottom", "Alt + Enter"),
            ("Actions for hovered message", "Ctrl + Space"),
        ],
    ),
    (
        "Writing",
        &[
            ("Focus composer", "Ctrl + M"),
            ("Edit last message · empty composer", "↑"),
            (
                "Reply to older or newer message · empty composer",
                "Ctrl + ↑ / ↓",
            ),
            ("Stash or restore text draft", "Ctrl + S"),
            ("Upload file", "Ctrl + O"),
            ("Bold, italic or underline", "Ctrl + B / I / U"),
            ("Link selected text", "Ctrl + K"),
            ("Strike, code or quote", "Ctrl + Shift + X / M / ."),
            ("Clear formatting", "Ctrl + Shift + N"),
            ("Paste plain text", "Ctrl + Shift + V"),
            ("Send", "Enter"),
            ("New line", "Shift or Ctrl + Enter"),
            ("Close thread", "Ctrl + Shift + W"),
        ],
    ),
    (
        "Workspace",
        &[
            ("Previous or next view", "Ctrl + Shift + ↑ / ↓"),
            (
                "Messages, Activity, Threads, Files, Later",
                "Ctrl + Shift + 1–5",
            ),
            ("Refresh", "F5"),
            ("Smaller, larger or reset text or image", "Ctrl + − / + / 0"),
            ("Save media in viewer", "Ctrl + S"),
            ("Preferences", "Ctrl + ,"),
            ("Keyboard shortcuts", "Ctrl + ?"),
            ("Close window", "Ctrl + W / F4"),
            ("Quit", "Ctrl + Q"),
        ],
    ),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionShortcut {
    pub action: &'static str,
    pub accelerators: &'static [&'static str],
}

pub const APP_SHORTCUTS: &[ActionShortcut] = &[
    ActionShortcut {
        action: "app.quit",
        accelerators: &["<control>q"],
    },
    ActionShortcut {
        action: "app.preferences",
        accelerators: &["<control>comma"],
    },
    ActionShortcut {
        action: "app.shortcuts",
        accelerators: &["<control>question"],
    },
];

pub const WINDOW_SHORTCUTS: &[ActionShortcut] = &[
    ActionShortcut {
        action: "win.switch-conversation",
        accelerators: &["<control>k"],
    },
    ActionShortcut {
        action: "win.search-workspace",
        accelerators: &["<control>f"],
    },
    ActionShortcut {
        action: "win.show-messages",
        accelerators: &["<control>1"],
    },
    ActionShortcut {
        action: "win.show-files",
        accelerators: &["<control>2"],
    },
    ActionShortcut {
        action: "win.show-later",
        accelerators: &["<control>3"],
    },
    ActionShortcut {
        action: "win.refresh-conversations",
        accelerators: &["F5"],
    },
    ActionShortcut {
        action: "win.focus-composer",
        accelerators: &["<control>m"],
    },
    ActionShortcut {
        action: "win.upload-file",
        accelerators: &["<control>o"],
    },
    ActionShortcut {
        action: "win.go-back",
        accelerators: &["<alt>Left"],
    },
    ActionShortcut {
        action: "win.go-forward",
        accelerators: &["<alt>Right"],
    },
    ActionShortcut {
        action: "win.close-thread",
        accelerators: &["<control><shift>w"],
    },
];

/// Conversation tab cycling. Registered in the capture phase, ahead of the
/// composer's own Ctrl+Page Up/Down bindings, and enabled only while the
/// conversation has canvas tabs.
pub const CONVERSATION_TAB_SHORTCUTS: &[ActionShortcut] = &[
    ActionShortcut {
        action: "win.next-conversation-tab",
        accelerators: &["<control>Page_Down"],
    },
    ActionShortcut {
        action: "win.previous-conversation-tab",
        accelerators: &["<control>Page_Up"],
    },
];

#[cfg(test)]
fn all_shortcuts() -> impl Iterator<Item = &'static ActionShortcut> {
    APP_SHORTCUTS
        .iter()
        .chain(WINDOW_SHORTCUTS.iter())
        .chain(CONVERSATION_TAB_SHORTCUTS.iter())
}

#[cfg(test)]
fn accelerators_for_action(action: &str) -> Option<&'static [&'static str]> {
    all_shortcuts()
        .find(|shortcut| shortcut.action == action)
        .map(|shortcut| shortcut.accelerators)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn includes_workspace_search_and_switcher() {
        assert_eq!(
            accelerators_for_action("app.shortcuts").unwrap(),
            ["<control>question"]
        );
        assert_eq!(
            accelerators_for_action("win.switch-conversation").unwrap(),
            ["<control>k"]
        );
        assert_eq!(
            accelerators_for_action("win.search-workspace").unwrap(),
            ["<control>f"]
        );
        assert_eq!(
            accelerators_for_action("win.show-messages").unwrap(),
            ["<control>1"]
        );
        assert_eq!(
            accelerators_for_action("win.show-files").unwrap(),
            ["<control>2"]
        );
        assert_eq!(
            accelerators_for_action("win.show-later").unwrap(),
            ["<control>3"]
        );
        assert_eq!(
            accelerators_for_action("win.go-back").unwrap(),
            ["<alt>Left"]
        );
        assert_eq!(
            accelerators_for_action("win.go-forward").unwrap(),
            ["<alt>Right"]
        );
        assert_eq!(
            accelerators_for_action("win.next-conversation-tab").unwrap(),
            ["<control>Page_Down"]
        );
        assert_eq!(
            accelerators_for_action("win.previous-conversation-tab").unwrap(),
            ["<control>Page_Up"]
        );
    }

    #[test]
    fn actions_and_accelerators_are_unique() {
        let mut actions = HashSet::new();
        let mut accelerators = HashSet::new();

        for shortcut in all_shortcuts() {
            assert!(
                actions.insert(shortcut.action),
                "duplicate action {}",
                shortcut.action
            );
            for accelerator in shortcut.accelerators {
                assert!(
                    accelerators.insert(*accelerator),
                    "duplicate accelerator {accelerator}"
                );
            }
        }
    }

    #[test]
    fn registered_accelerators_match_the_shortcuts_dialog() {
        const PROPERTY_START: &str = "<property name=\"accelerator\">";

        let documented = include_str!("shortcuts-dialog.ui")
            .split(PROPERTY_START)
            .skip(1)
            .map(|property| {
                property
                    .split_once("</property>")
                    .expect("accelerator property should be closed")
                    .0
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&amp;", "&")
                    .to_ascii_lowercase()
            })
            .collect::<Vec<_>>();
        let documented_set = documented.iter().cloned().collect::<HashSet<_>>();
        let mut expected = all_shortcuts()
            .flat_map(|shortcut| shortcut.accelerators)
            .map(|accelerator| accelerator.to_ascii_lowercase())
            .collect::<HashSet<_>>();
        // Handled by the composer itself, not registered as actions.
        expected.extend(["return", "<shift>return", "<control>up"].map(String::from));

        assert_eq!(documented.len(), documented_set.len());
        assert_eq!(documented_set, expected);
    }
}
