# Spec: Canvas Tabs

## Overview

Conversations that have Slack canvas tabs get a tab strip under the conversation header: **Messages** first, then one tab per canvas in Slack's order, named like Slack's own client names them (Slack's label, else the canvas title). Selecting a canvas tab replaces the message timeline and composer with a read-only, native rendering of that canvas. The thread pane is unaffected and stays usable beside it.

Conduit renders canvases; it never edits them. An **Open in Slack** button hands off for editing, comments and anything interactive.

## Decisions

| Topic | Decision |
|-------|----------|
| Tab content | Read-only native render of the canvas content. |
| Tab sources | Slack's `properties.tabs` entries of type `canvas` and `channel_canvas`, in Slack order. Fallback: `properties.canvas` when `tabs` is absent. Empty channel canvases and disabled tabs are skipped. |
| Placement | Tab strip (`AdwToggleGroup`, libadwaita 1.7) as a `<child type="top">` of the conversation `AdwToolbarView`, below the search bar and huddle revealer, so it never scrolls away. Hidden when the conversation has no canvas tabs. |
| Composer and thread | Composer hidden on a canvas tab. An open thread pane stays open and usable. |
| Tab on conversation switch | Resets to Messages. |
| Document model | Dedicated `CanvasDocument` / `CanvasNode`, never persisted. `MessageDocument` and `MessageNode` stay untouched: they are serialized into the message store, and canvases need page structure (headings, nested task lists) that messages do not. Inline text and media rendering are shared. |
| State ownership | Tab metadata derives from the conversation (`canvas_tabs()`). The active tab is window view state, like the search bar toggle, not `WorkspaceState`. |
| Invalidation | New `UiInvalidations::CANVAS` for tab strip and canvas view updates. Canvas work never queues `MAIN`, so the timeline does not rebind. |
| Tab label | Slack's `label` when non-empty, else the canvas file's `title`, else a localized "Canvas" (no access, or title not known yet). Slack sends an empty `label` for every `canvas` tab, so the strip syncs ask for titles (see Loading) and rename the toggles in place; the tooltip uses the same text. Titles are session-only, never persisted. |
| Loading | Canvas content loads lazily: only when a canvas tab is activated, never at startup, never on conversation select. Tab titles are the one exception, and metadata only: when the strip syncs and a canvas tab has an empty label and no known title, one `LoadCanvasTitles` command asks `files.info` (never a download) for the first 12 such tabs, at most 3 calls at once, once per file id per session. The metadata is kept in the runtime so a first load right after it skips its own `files.info`. |
| Cache | Runtime-side in-memory LRU of `Arc<CanvasDocument>` keyed by file id and Slack's edit timestamp. Re-activating a tab reuses the cached document and revalidates it (`files.info`, a download only when the edit timestamp changed) unless it was checked less than 30 s ago (`CANVAS_RECHECK_AFTER`). An unchanged revalidation returns the same `Arc`, so the view keeps its widget tree and shows no loading state. The GTK side keeps only the widget tree of the shown canvas. |
| Freshness | Opening a canvas tab revalidates (30 s recheck window above). While a canvas tab is visible and the window is active, one window timer revalidates it every 60 s; it stops on Messages, on a conversation switch, on a workspace reset and when the window loses focus, and a window that becomes active again after more than 60 s revalidates at once. A realtime `file_change` still reloads the visible canvas after 3 s without further edits. A failed background revalidation keeps the shown document (the runtime serves the cached canvas, and the window ignores a failure while the document is on screen, except no access). |

## Wire Format (Phase 0 findings, 2026-12-21)

Probed with the session token (`xoxc` plus `d` cookie): 2 private and 2 public channels, then a `files.list types=canvas` scan (153 canvases visible) of which 50 were downloaded (the 25 oldest and the 25 largest).

- **Tabs.** `properties.tabs` is an ordered list of `{id, type, label, data?, is_disabled?}`. Types seen: `canvas` (`data: {file_id, shared_ts}`), `channel_canvas` (no `data`; points at `properties.canvas`), `files`, `folder`, `bookmarks`, `workflows`. `properties.tabz` and `properties.meeting_notes` also exist and are ignored.
- **Channel canvas.** `properties.canvas = {file_id, is_empty, quip_thread_id, is_migrated}`. The `channel_canvas` tab maps to it; skip it when `properties.canvas` is missing (seen on a public channel), `is_empty`, or the tab has `is_disabled: true`.
- **Access.** A canvas tab can point to a file the user cannot see: `files.info` returns `not_visible`. The tab still shows; the view shows the no-access state.
- **Metadata.** `files.info` with `filetype: quip`, `mimetype: application/vnd.slack-docs`. Use `title`, `permalink`, `edit_timestamp` (int, cache key), `updated`, `editors`, `url_private`. `files.list types=canvas` works too (not needed by the feature).
- **Content.** GET `url_private` with the `d` cookie (no bearer needed): HTTP 200, `text/html`, same host, no redirect. Empty canvases return HTTP 200 with a 0 byte body (empty state). `url_private_download` returns the same bytes.
- **HTML shape.** Root `div.quip-canvas-content`; every element carries a `temp:C:...` id; Slack's template canvases mark placeholder text with `class="default-content"`.
  - Blocks: `h1`/`h2`/`h3`; `p.line` (empty one is a blank line); `hr`; `blockquote > p.line`; code blocks as `p.prettyprint` with `br` line breaks; `p.embedded-file` / `p.embedded-link` (text only, render as a chip).
  - Lists: `div[data-section-style]` wrapping `ul > li > span + br`. Style `5` bullet, `6` numbered, `7` check list (`li.checked` when ticked). Nesting is a sibling `ul` after the parent `li`, not inside it.
  - Images: block image `div[data-section-style="11"] > img[src][width][height]` (with caption text); inline `img[src][data-is-slack]`.
  - Tables: `table[data-header] > tr > th|td`; cells hold `p` and lists (check lists in cells are common).
  - Columns: `div.flexbox > div.flexbox-column` (render stacked, in order).
  - Inline: `b`, `i`, `u`, `del`, `code`, `lnk[href]` (links), `control[data-remapped] > a` (Slack entities such as mentions; no href or id, text only).
- **Not seen:** DM canvases (none among the 50 scanned), `h4`+.

## Requirements

1. **Tab model.** `SlackConversation::canvas_tabs() -> Vec<CanvasTab>` parses `properties.tabs` (type canvas: tab id, label, `data.file_id`) with the `properties.canvas` fallback. Pure, derived per call, never persisted or sent to Slack. The label a tab shows is Slack's when non-empty, else the title the window learned for its file (from a `CanvasTitles` event or a loaded canvas), else "Canvas"; Slack's label is empty for every canvas tab, so in practice the title.
2. **Tab strip.** Shown only when `canvas_tabs()` is non-empty. Updates when a `WorkspacePatch` changes the visible conversation's properties (through `UiInvalidations::CANVAS`), not only on conversation select. If the active canvas tab disappears, the view falls back to Messages.
3. **Canvas loading.** A runtime command loads one canvas: `files.info` for metadata (title, permalink, edit timestamp), then the authenticated canvas content download, then conversion to a `CanvasDocument`, all off the GTK thread. The window receives a `RuntimeEvent` with an `Arc<CanvasDocument>` or a typed failure. A second command, `LoadCanvasTitles { file_ids }`, makes only `files.info` calls and answers with one `CanvasTitles` event per landed title (canvases without access or title are left out); it is bounded and deduplicated as in the Loading decision.
4. **Rendering.** A dedicated canvas renderer builds native widgets from the `CanvasDocument` inside a scrolled view. Canvas runs are styled HTML, not mrkdwn, so inline markup goes through the canvas's own Pango builder (`canvas::render_markup`), not `cached_mrkdwn_widget`; from `timeline_media` only `fit_image_size` is shared. Supported: headings, paragraphs, bold/italic/strike/code, links, user/channel mentions, bullet/numbered/check lists (checkboxes read-only), quotes, code blocks, dividers, tables, images (through the existing asset pipeline). Unknown elements degrade to their text content, never dropped silently (stray table content reads as a paragraph after the table). Conversion is capped so the GTK thread never builds an unbounded tree: at most 5000 blocks (list items and table cells count), 500 rows per table and 50 cells per row; past a cap the rest is left out and the document ends with a "Canvas truncated, open in Slack for the rest" notice.
5. **Canvas view chrome.** Title, "Edited <relative time>", a reload button, and **Open in Slack** (opens `permalink` through `launch_external_uri`). States: loading, loaded, failed (message plus retry and Open in Slack), no access.
6. **Links.** External links open through `launch_external_uri`; Slack links go through the existing Slack link handler (in-app when possible). Only absolute `http`, `https` and `mailto` hrefs become links; any other scheme (`file:`, `smb:`, custom URI handlers) or a relative target renders as plain text.
7. **Realtime and polling.** A `file_change` (or equivalent) event for a canvas whose tab is visible marks it stale and reloads it after 3 s without further edits; for a hidden tab it only marks the cache entry stale. Browser sessions (`xoxc`) get no realtime events, so the visible canvas of an active window is also revalidated every 60 s (Freshness decision).
8. **Keyboard.** `Ctrl+Page Down` / `Ctrl+Page Up` cycle tabs; listed in the shortcuts dialog. Tabs are keyboard focusable and have accessible labels.

## Acceptance Criteria

- No tab strip and no Slack calls for conversations without canvas tabs.
- A conversation with canvas tabs shows Messages plus one tab per canvas, in Slack order, named by Slack's label, else the canvas title, else "Canvas".
- Tab titles cost `files.info` calls only (at most 3 at once, first 12 tabs, once per file id) and never rebuild the tab strip or touch the timeline.
- Selecting a canvas tab shows a loading state, then the rendered canvas; composer hidden; open thread pane still open and working.
- Back on Messages, timeline scroll position and composer draft are unchanged.
- Switching conversation resets to Messages.
- Re-selecting an already loaded canvas tab within 30 s of its last check makes no Slack call; later it makes one `files.info` (no download when unchanged). Either way an unchanged canvas builds zero new widgets.
- A failed background revalidation leaves the shown canvas on screen.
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
