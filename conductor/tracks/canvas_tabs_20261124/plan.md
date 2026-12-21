# Plan: Canvas Tabs

## Phase 0: Wire Format Spike (hard gate)

No code in later phases starts before this phase is done.

- [ ] Task: Run the read-only probe (kept outside the repo) and capture payload shapes
  - `conversations.info` `properties.tabs` and `properties.canvas` (channel, private channel, DM, group DM)
  - `files.info` for a canvas file: title, `permalink`, edit timestamp field, content URL field
  - Canvas content download: format (HTML, Quip HTML, JSON or other), auth (cookie, bearer), redirects; confirm the `same_origin_redirect_policy` client works
- [ ] Task: Record findings in `spec.md` (field names, format) and adjust Phases 1-4
  - If content is not downloadable with the session token: stop, fall back to a metadata card (title, edited, Open in Slack) and revisit the spec
- [ ] Task: Build synthetic test fixtures from the captured structure (no real canvas text, ids or names)

## Phase 1: Model and Conversion

- [ ] Task: `CanvasTab { tab_id, label, file_id }` and `SlackConversation::canvas_tabs()` in `src/models.rs`
  - Parses `properties.tabs` (type canvas), falls back to `properties.canvas`, skips `is_empty: true`
- [ ] Task: Unit tests next to `conversation_state_helpers_use_extra_slack_properties` in `src/models.rs`
  - Tabs order and labels, fallback, empty canvas skipped, null and malformed entries ignored, non-canvas tabs ignored
- [ ] Task: `src/canvas/document.rs`: `CanvasDocument` / `CanvasNode` (headings, paragraphs, inline runs, links, mentions, bullet/numbered/task lists with nesting, quotes, code blocks, dividers, tables, images). Not `Serialize`: never persisted
- [ ] Task: `src/canvas/convert.rs`: canvas content to `CanvasDocument` (pure, no GTK); unknown elements degrade to text content
- [ ] Task: Fixture-driven unit tests plus edge cases (deep nesting, empty canvas, unknown tags, huge tables)

## Phase 2: Runtime Loading

- [ ] Task: Runtime command `LoadCanvas { file_id }` and events `CanvasLoaded { file_id, title, permalink, edited, document: Arc<CanvasDocument> }` / `CanvasFailed { file_id, error }`
  - `files.info` then content download then conversion, on the worker
  - At most 1 in-flight load per file id; drop results for a superseded request
- [ ] Task: `CanvasCache` in the runtime: LRU of `Arc<CanvasDocument>` keyed by file id plus edit timestamp, bounded by entry count; 5 minute revalidation window
- [ ] Task: Realtime `file_change` for a cached canvas file id marks it stale; reload only if its tab is visible
- [ ] Task: Runtime tests with `InertTestRuntime`: dedupe, stale result dropped, failure mapping, cache hit makes no call

## Phase 3: UI Template and Renderer

- [ ] Task: In `src/window.ui`, add the tab strip `conversation_tab_bar` (`AdwToggleGroup`) as a `<child type="top">` of the conversation `AdwToolbarView`, after the search bar and huddle revealer, `visible=False` by default
- [ ] Task: Replace that toolbar view's content with `GtkStack` `conversation_view_stack`
  - Page `messages`: existing `message_pane` (timeline plus `message_composer`), so the composer hides with it
  - Page `canvas`: one reusable canvas view (not one page per canvas)
- [ ] Task: Canvas view widgets: title, edited label, reload button, Open in Slack button, `GtkScrolledWindow` for the document, `AdwStatusPage` for loading/failed/no access
- [ ] Task: `src/canvas/render.rs`: `CanvasDocument` to native widgets, reusing `cached_mrkdwn_widget`, `MarkupStyle` and `timeline_media`; task list checkboxes insensitive

## Phase 4: Window Integration

- [ ] Task: `src/canvas/view.rs`: `CanvasView` controller (owns the canvas page widgets, `show_loading`, `show_document`, `show_error`); keeps the widget tree when the same `Arc<CanvasDocument>` is shown again (`Arc::ptr_eq`)
- [ ] Task: `UiInvalidations::CANVAS` (next free bit) handled in the frame flush; canvas work never queues `MAIN`
- [ ] Task: Active tab as window view state (`CanvasTabSelection` on `ConduitWindow`), reset to Messages in `select_conversation()`
- [ ] Task: Tab strip sync on `CANVAS`: rebuild toggles only when the tab list changes, fall back to Messages when the active tab disappears
- [ ] Task: Activating a canvas tab: show cache hit at once, else `show_loading` and send `LoadCanvas`; handle `CanvasLoaded` / `CanvasFailed` only if that tab is still active
- [ ] Task: Open in Slack and links through `launch_external_uri` and the Slack link handler
- [ ] Task: `Ctrl+Page Down` / `Ctrl+Page Up` tab cycling; add to `src/shortcuts-dialog.ui`; accessible labels on tabs
- [ ] Task: Focus: entering a canvas tab focuses the tab strip; returning to Messages restores focus to `message_entry`

## Phase 5: Tests

- [ ] Task: Graphical tests in `mod graphical` with `run_gtk_test` and `pump_until`
  - No canvas tabs: strip hidden, no `LoadCanvas` sent
  - Canvas tabs: strip shows Messages plus tabs in order
  - Canvas tab: composer hidden, open thread pane stays open, back to Messages keeps scroll and draft, focus back on `message_entry`
  - Conversation switch resets to Messages
  - Active tab removed by a patch: falls back to Messages
- [ ] Task: Perf guards: `perf_guard_reselecting_loaded_canvas_tab_builds_zero_widgets` (graphical), a display-free guard that a cache hit sends no runtime command, and one that canvas updates queue no `MAIN`

## Phase 6: Docs and Verification

- [ ] Task: `docs/slack-product-surfaces-design.md`: boundary allows read-only canvas rendering; native canvas editor stays deferred
- [ ] Task: `README.md` limitations: canvases now read-only
- [ ] Task: `AGENTS.md` Performance: canvas loads are lazy (tab activation only), runtime-side fetch, conversion and cache, `CANVAS` invalidation, perf guard names
- [ ] Task: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, graphical suite under Xvfb
- [ ] Task: Manual check with `cargo run -- --debug`: channel canvas, pinned canvas, DM canvas, failure (revoked access), `scope="performance"` lines unchanged for conversations without canvases
