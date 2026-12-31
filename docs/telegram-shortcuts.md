# Telegram-style navigation in Conduit

Open **Preferences → Keyboard** to turn this mode on or off. Press **Ctrl+?** for the guide.
With the mode off, Ctrl+1/2/3 open Messages, Files and Later, Ctrl+F searches the workspace,
and Ctrl+Up edits your last message.

## Move through Slack

| Keys | Result |
| --- | --- |
| Ctrl+1…8 or Alt+1…8 | Open a visible Priority chat by sidebar order. Expand Priority before using these. |
| Alt+Up/Down | Cycle visible conversations, skipping duplicates. |
| Alt+Shift+Up/Down | Cycle other unread conversations. |
| Ctrl+Page Up/Down | Change canvas tabs where available, otherwise cycle conversations. |
| Ctrl+Alt+Home/End | First or last visible conversation. |
| Ctrl+Tab / Ctrl+Shift+Tab | Cycle up to eight recent conversations. Release Ctrl or press Enter to open. Escape or Q cancels. With no history, open the picker. |
| Alt+Left/Right | Go back or forward. |
| Ctrl+Shift+Up/Down | Cycle sidebar views. Text selection takes precedence in a populated composer. |
| Ctrl+Shift+1…5 | Messages, Activity, Threads, Files, Later. |
| Ctrl+J / Ctrl+K | Start a conversation or switch to one. |
| Ctrl+F / Ctrl+Shift+F | Search the current conversation when available or the workspace. |
| Ctrl+Shift+R | Mark read through the newest loaded message. |
| Ctrl+backslash / Ctrl+] | Conversation menu or details. |
| Ctrl+Space | Open actions for the hovered message. |
| Page Up/Down / Alt+Enter | Scroll a page in the timeline or jump to the bottom. |

## Write and review

| Keys | Result |
| --- | --- |
| Ctrl+M / Ctrl+O | Focus the composer or attach a file. |
| Up | Edit the last eligible message from an empty composer. Escape cancels. |
| Ctrl+Up/Down | In an empty composer, step through thread roots to reply. Moving past the newest returns to the channel. |
| Ctrl+Shift+W | Close the thread. |
| Ctrl+S | Set a draft aside locally in this channel or thread. Use again with the composer empty to restore it. |
| Ctrl+B / I / U | Bold, italic, underline. |
| Ctrl+Shift+X / M / period | Strike, inline code, quote. |
| Ctrl+K with selection | Insert Markdown link syntax and select the URL placeholder. |
| Ctrl+Shift+N / V | Remove formatting from selection or paste plain text. |
| Enter / Shift+Enter or Ctrl+Enter | Send or add a line break. Enter and Tab accept an open completion. |
| Ctrl+minus / plus / 0 | Resize or reset message text, or zoom in the media viewer. |
| Left/Right, Ctrl+S, Esc | In the viewer, navigate, save media or close. |
| Ctrl+comma, F5, Ctrl+W or Ctrl+F4, Ctrl+Q | Preferences, refresh, close window, quit. |

## Where the apps differ

The mapping follows [Telegram Desktop's defaults](https://github.com/telegramdesktop/tdesktop/blob/dev/Telegram/SourceFiles/core/shortcuts.cpp#L563-L639)
and its [keyboard guide](https://github.com/telegramdesktop/tdesktop/wiki/Keyboard-Shortcuts).
Priority stands in for pinned chats, workspace views for folders and Slack threads for replies.
Ctrl+0 resets zoom. Ctrl+M focuses the composer. Ctrl+R depends on composer focus.
Double-click still selects a word. Click once for message actions.

This does not add Telegram's Saved Messages, archive, passcode lock, support tools, secret
or scheduled send gestures, destructive message shortcuts, spoiler formatting,
in-call microphone and camera controls, window restoration, Instant View, sticker controls or advanced media playback.
Desktop shortcuts and input methods may take precedence.
