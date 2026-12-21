# Plan: Canvas Tabs

## Phase 0: Wire Format Spike (hard gate)

No code in later phases starts before this phase is done.

- [x] Task: Run the read-only probe (kept outside the repo) and capture payload shapes
  - `conversations.info` `properties.tabs` and `properties.canvas`, `files.info`, content download: done for one private channel
- [x] Task: Record findings in `spec.md` (Wire Format) and adjust Phases 1-4
  - Content is downloadable with the session cookie as Quip HTML: the read-only render path holds
- [x] Task: Second probe on a richer sample: `files.list types=canvas` scan, 50 canvases; all block and inline types now known (spec Wire Format)
- [x] Task: Build synthetic test fixtures from the captured structure (no real canvas text, ids or names)

## Phase 1: Model and Conversion

- [x] Task: `CanvasTab { tab_id, label, file_id }` and `SlackConversation::canvas_tabs()` in `src/models.rs`
  - Parses `properties.tabs` (`canvas` via `data.file_id`, `channel_canvas` via `properties.canvas.file_id`), falls back to `properties.canvas`, skips `is_empty: true` and `is_disabled: true`
- [x] Task: Unit tests next to `conversation_state_helpers_use_extra_slack_properties` in `src/models.rs`
  - Tabs order and labels, fallback, empty canvas skipped, null and malformed entries ignored, non-canvas tabs ignored
- [x] Task: `src/canvas/document.rs`: `CanvasDocument` / `CanvasNode` (headings h1-h3, paragraphs, inline runs, links, entity text, bullet/numbered/check lists with nesting, quotes, code blocks, dividers, tables, images, embedded chips). Not `Serialize`: never persisted
- [x] Task: `src/canvas/convert.rs`: Quip HTML to `CanvasDocument` (pure, no GTK); unknown elements degrade to text content
  - List nesting from sibling `ul` after the parent `li`; list kind from `data-section-style` (`5` bullet, `6` numbered, `7` check, `li.checked`)
  - `p.prettyprint` runs as code blocks, `blockquote`, `hr`, `table` with `th` header row, `flexbox` columns stacked, `p.embedded-*` as chips
  - `lnk[href]` as links, `control > a` as plain entity text, block (`data-section-style="11"`) and inline `img[src]` through the asset pipeline
  - 0 byte body is an empty canvas
- [x] Task: Fixture-driven unit tests plus edge cases (deep nesting, empty canvas, unknown tags, huge tables)

## Phase 2: Runtime Loading

- [x] Task: Runtime command `LoadCanvas { file_id, force }` and events `CanvasLoaded { file_id, title, permalink, edited, document: Arc<CanvasDocument> }` / `CanvasFailed { file_id, error }`
  - `files.info` then content download then conversion, on the worker
  - At most 1 in-flight load per file id; drop results for a superseded request
- [x] Task: `CanvasCache` in the runtime: LRU of `Arc<CanvasDocument>` keyed by file id plus edit timestamp, bounded by entry count; 5 minute revalidation window (later 30 s recheck plus 60 s poll while visible, see spec)
- [x] Task: Realtime `file_change` for a cached canvas file id marks it stale; reload only if its tab is visible
- [x] Task: Runtime tests with `InertTestRuntime`: dedupe, stale result dropped, failure mapping, cache hit makes no call

## Phase 3: UI Template and Renderer

- [x] Task: In `src/window.ui`, add the tab strip `conversation_tab_bar` (`AdwToggleGroup`) as a `<child type="top">` of the conversation `AdwToolbarView`, after the search bar and huddle revealer, `visible=False` by default
- [x] Task: Replace that toolbar view's content with `GtkStack` `conversation_view_stack`
  - Page `messages`: existing `message_pane` (timeline plus `message_composer`), so the composer hides with it
  - Page `canvas`: one reusable canvas view (not one page per canvas)
- [x] Task: Canvas view widgets: title, edited label, reload button, Open in Slack button, `GtkScrolledWindow` for the document, `AdwStatusPage` for loading/failed/no access
- [x] Task: `src/canvas/render.rs`: `CanvasDocument` to native widgets, reusing `cached_mrkdwn_widget`, `MarkupStyle` and `timeline_media`; task list checkboxes insensitive
  - Pango markup comes straight from the inline runs (`render_markup.rs`), not through `cached_mrkdwn_widget`: canvas runs are not mrkdwn. Labels follow `text_markup_widget` (selectable, wrapping, `document` class); tables, quotes and code reuse the timeline CSS classes. Links go to a caller supplied `LinkHandler`; images are placeholder slots (`CanvasRender::image_keys`, `set_texture`, `mark_failed`), nothing is fetched

## Phase 4: Window Integration

- [x] Task: `src/canvas/view.rs`: `CanvasView` controller (owns the canvas page widgets, `show_loading`, `show_document`, `show_error`); keeps the widget tree when the same `Arc<CanvasDocument>` is shown again (`Arc::ptr_eq`)
- [x] Task: `UiInvalidations::CANVAS` (next free bit) handled in the frame flush; canvas work never queues `MAIN`
- [x] Task: Active tab as window view state (`CanvasTabSelection` on `ConduitWindow`), reset to Messages in `select_conversation()`
- [x] Task: Tab strip sync on `CANVAS`: rebuild toggles only when the tab list changes, fall back to Messages when the active tab disappears
- [x] Task: Activating a canvas tab: show cache hit at once, else `show_loading` and send `LoadCanvas`; handle `CanvasLoaded` / `CanvasFailed` only if that tab is still active
- [x] Task: Open in Slack and links through `launch_external_uri` and the Slack link handler
- [x] Task: `Ctrl+Page Down` / `Ctrl+Page Up` tab cycling; add to `src/shortcuts-dialog.ui`; accessible labels on tabs
- [x] Task: Focus: entering a canvas tab focuses the tab strip; returning to Messages restores focus to `message_entry`

## Phase 5: Tests

- [x] Task: Graphical tests in `mod graphical` with `run_gtk_test` and `pump_until`
  - No canvas tabs: strip hidden, no `LoadCanvas` sent
  - Canvas tabs: strip shows Messages plus tabs in order
  - Canvas tab: composer hidden, open thread pane stays open, back to Messages keeps scroll and draft, focus back on `message_entry`
  - Conversation switch resets to Messages
  - Active tab removed by a patch: falls back to Messages
- [x] Task: Perf guards: `perf_guard_reselecting_loaded_canvas_tab_builds_zero_widgets` (graphical), a display-free guard that a cache hit sends no runtime command, and one that canvas updates queue no `MAIN`
  - The cache hit guard is the runtime's `perf_guard_canvas_cache_hit_sends_no_slack_call` (Phase 2); the window always sends `LoadCanvas { force: false }` on activation and the runtime cache answers it. `perf_guard_canvas_updates_queue_no_main` lives in `src/window/canvas_tabs_tests.rs`

## Phase 6: Docs and Verification

- [x] Task: `docs/slack-product-surfaces-design.md`: boundary allows read-only canvas rendering; native canvas editor stays deferred
- [x] Task: `README.md` limitations: canvases now read-only
- [x] Task: `AGENTS.md` Performance: canvas loads are lazy (tab activation only), runtime-side fetch, conversion and cache, `CANVAS` invalidation, perf guard names
- [x] Task: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, graphical suite under Xvfb
- [ ] Task: Manual check with `cargo run -- --debug`: channel canvas, pinned canvas, DM canvas, failure (revoked access), `scope="performance"` lines unchanged for conversations without canvases
