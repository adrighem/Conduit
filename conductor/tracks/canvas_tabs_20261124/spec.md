# Spec: Canvas Tabs

## Overview

Conversations that have Slack canvas tabs get a tab strip under the conversation header: **Messages** first, then one tab per canvas in Slack's order and with Slack's labels. Selecting a canvas tab replaces the message timeline and composer with a read-only, native rendering of that canvas. The thread pane is unaffected and stays usable beside it.

Conduit renders canvases; it never edits them. An **Open in Slack** button hands off for editing, comments and anything interactive.

## Decisions

| Topic | Decision |
|-------|----------|
| Tab content | Read-only native render of the canvas content. |
| Tab sources | Slack's `properties.tabs` entries of type canvas (channel canvas plus pinned canvases), Slack order and labels. Fallback: `properties.canvas` when `tabs` is absent. Canvases known to be empty are skipped. |
| Placement | Tab strip (`AdwToggleGroup`, libadwaita 1.7) as a `<child type="top">` of the conversation `AdwToolbarView`, below the search bar and huddle revealer, so it never scrolls away. Hidden when the conversation has no canvas tabs. |
| Composer and thread | Composer hidden on a canvas tab. An open thread pane stays open and usable. |
| Tab on conversation switch | Resets to Messages. |
| Document model | Dedicated `CanvasDocument` / `CanvasNode`, never persisted. `MessageDocument` and `MessageNode` stay untouched: they are serialized into the message store, and canvases need page structure (headings, nested task lists) that messages do not. Inline text and media rendering are shared. |
| State ownership | Tab metadata derives from the conversation (`canvas_tabs()`). The active tab is window view state, like the search bar toggle, not `WorkspaceState`. |
| Invalidation | New `UiInvalidations::CANVAS` for tab strip and canvas view updates. Canvas work never queues `MAIN`, so the timeline does not rebind. |
| Loading | Lazy: only when a canvas tab is activated. Never at startup, never on conversation select. |
| Cache | Runtime-side in-memory LRU of `Arc<CanvasDocument>` keyed by file id and Slack's edit timestamp. Re-activating a tab reuses the cached document; it is revalidated at most every 5 minutes while the tab is visible. The GTK side keeps only the widget tree of the shown canvas. |

## Requirements

1. **Tab model.** `SlackConversation::canvas_tabs() -> Vec<CanvasTab>` parses `properties.tabs` (type canvas: tab id, label, `data.file_id`) with the `properties.canvas` fallback. Pure, derived per call, never persisted or sent to Slack.
2. **Tab strip.** Shown only when `canvas_tabs()` is non-empty. Updates when a `WorkspacePatch` changes the visible conversation's properties (through `UiInvalidations::CANVAS`), not only on conversation select. If the active canvas tab disappears, the view falls back to Messages.
3. **Canvas loading.** A runtime command loads one canvas: `files.info` for metadata (title, permalink, edit timestamp), then the authenticated canvas content download, then conversion to a `CanvasDocument`, all off the GTK thread. The window receives a `RuntimeEvent` with an `Arc<CanvasDocument>` or a typed failure.
4. **Rendering.** A dedicated canvas renderer builds native widgets from the `CanvasDocument` inside a scrolled view, reusing the inline text (`cached_mrkdwn_widget`, `MarkupStyle`) and media (`timeline_media`) helpers. Supported: headings, paragraphs, bold/italic/strike/code, links, user/channel mentions, bullet/numbered/check lists (checkboxes read-only), quotes, code blocks, dividers, tables, images (through the existing asset pipeline). Unknown elements degrade to their text content, never dropped silently.
5. **Canvas view chrome.** Title, "Edited <relative time>", a reload button, and **Open in Slack** (opens `permalink` through `launch_external_uri`). States: loading, loaded, failed (message plus retry and Open in Slack), no access.
6. **Links.** External links open through `launch_external_uri`; Slack links go through the existing Slack link handler (in-app when possible).
7. **Realtime.** A `file_change` (or equivalent) event for a canvas whose tab is visible marks it stale and reloads it; for a hidden tab it only marks the cache entry stale.
8. **Keyboard.** `Ctrl+Page Down` / `Ctrl+Page Up` cycle tabs; listed in the shortcuts dialog. Tabs are keyboard focusable and have accessible labels.

## Acceptance Criteria

- No tab strip and no Slack calls for conversations without canvas tabs.
- A conversation with canvas tabs shows Messages plus one tab per canvas, Slack order and labels.
- Selecting a canvas tab shows a loading state, then the rendered canvas; composer hidden; open thread pane still open and working.
- Back on Messages, timeline scroll position and composer draft are unchanged.
- Switching conversation resets to Messages.
- Re-selecting an already loaded canvas tab within 5 minutes makes no Slack call and builds zero new widgets.
- Failure shows an error state with retry and Open in Slack; nothing panics, nothing blocks the GTK thread.
- Every canvas Slack call goes through the runtime; the GTK thread never does network or HTML parsing.

## Out of Scope

- Editing, creating, commenting on, or reacting to canvases.
- Canvas tabs in huddles (`canvas_thread_ts`, `canvas_background` stay unused).
- Non-canvas Slack tabs (lists, workflows, bookmarks, files tab).
- Canvases outside conversations (standalone canvases, canvases linked only in messages or bookmarks).
- Persisting canvas content to the on-disk store.

## Design Doc Reference

`docs/slack-product-surfaces-design.md`: the boundary moves from "references only" to "read-only canvas rendering"; the native canvas editor stays deferred.
