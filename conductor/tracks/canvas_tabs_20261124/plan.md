# Plan: Canvas Tabs

## Phase 0: Wire Format Spike

- [ ] Task: Capture real payloads with the session token, redacted, as test fixtures
  - `conversations.info` / `conversations.list` `properties.tabs` and `properties.canvas` shapes (channel, private channel, DM, group DM)
  - `files.info` for a canvas file: title, `permalink`, edit timestamp field, content URL field
  - Canvas content download: format (HTML or other), auth, redirects; confirm the `same_origin_redirect_policy` client works
- [ ] Task: Record findings in this spec (field names, format) and adjust Phases 1-3 before writing code
  - If content is not downloadable with the session token: stop, fall back to a metadata card (title, edited, Open in Slack) and revisit the spec

## Phase 1: Model

- [ ] Task: `CanvasTab { tab_id, label, file_id }` and `SlackConversation::canvas_tabs()` in `src/models.rs`
  - Parses `properties.tabs` (type canvas), falls back to `properties.canvas`, skips `is_empty: true`
- [ ] Task: Unit tests next to `conversation_state_helpers_use_extra_slack_properties` in `src/models.rs`
  - Tabs order and labels, fallback, empty canvas skipped, null and malformed entries ignored, non-canvas tabs ignored

## Phase 2: Canvas Content Conversion

- [ ] Task: `src/canvas/convert.rs`: canvas content to `MessageDocument` (pure, no GTK)
  - Headings, paragraphs, inline styles, links, mentions, lists (bullet, numbered, checklist), quotes, code blocks, dividers, tables, images
  - Unknown elements degrade to text content
  - Add `MessageNode` variants only where no existing one fits (headings, checklist items); keep the change small
- [ ] Task: Fixture-driven unit tests from Phase 0 captures plus hand-written edge cases (nesting, empty canvas, unknown tags, huge tables)

## Phase 3: Runtime Loading

- [ ] Task: Runtime command `LoadCanvas { file_id }` and events `CanvasLoaded { file_id, title, permalink, edited, document }` / `CanvasFailed { file_id, error }`
  - `files.info` then content download then conversion, on the worker
  - At most 1 in-flight load per file id; drop results for a superseded request
- [ ] Task: `CanvasCache`: in-memory LRU keyed by file id plus edit timestamp, bounded by entry count; 5 minute revalidation window
- [ ] Task: Realtime `file_change` for a cached canvas file id marks it stale; reload only if its tab is visible
- [ ] Task: Runtime tests with `InertTestRuntime`: dedupe, stale result dropped, failure mapping, cache hit makes no call

## Phase 4: UI Template

- [ ] Task: In `src/window.ui`, wrap the conversation body in `GtkStack` `conversation_view_stack`
  - Page `messages`: existing `message_pane` (timeline plus `message_composer`), so the composer hides with it
  - Page `canvas`: one reusable canvas view (not one page per canvas)
- [ ] Task: Tab strip `conversation_tab_bar` (`AdwToggleGroup`) between the conversation header bar and `conversation_view_stack`, `visible=False` by default
- [ ] Task: Canvas view widgets: title, edited label, reload button, Open in Slack button, `GtkScrolledWindow` for the document, `AdwStatusPage` for loading/failed/no access

## Phase 5: Window Integration

- [ ] Task: `src/canvas/view.rs`: `CanvasView` controller (owns the canvas page widgets, `show_loading`, `show_document`, `show_error`); reuses widgets when the same document is shown again
- [ ] Task: `ConversationTabs` state in workspace state: tabs for the visible conversation plus the active tab; derived per render, reset to Messages on `select_conversation`
- [ ] Task: Tab strip sync from `MAIN` invalidation: rebuild toggles only when the tab list changes (`renders_same` style compare), fall back to Messages when the active tab disappears
- [ ] Task: Activating a canvas tab: show cache hit at once, else `show_loading` and send `LoadCanvas`; handle `CanvasLoaded` / `CanvasFailed` only if that tab is still active
- [ ] Task: Open in Slack and links through `launch_external_uri` and the Slack link handler
- [ ] Task: `Ctrl+Page Down` / `Ctrl+Page Up` tab cycling; add to `src/shortcuts-dialog.ui`; accessible labels on tabs
- [ ] Task: Focus: leaving Messages for a canvas tab moves focus to the tab strip; returning to Messages restores composer focus behavior

## Phase 6: Tests

- [ ] Task: Graphical tests in `mod graphical` with `run_gtk_test` and `pump_until`
  - No canvas tabs: strip hidden, no `LoadCanvas` sent
  - Canvas tabs: strip shows Messages plus tabs in order
  - Canvas tab: composer hidden, open thread pane stays open, back to Messages keeps scroll and draft
  - Conversation switch resets to Messages
  - Active tab removed by a patch: falls back to Messages
- [ ] Task: `perf_guard_reselecting_loaded_canvas_tab_builds_zero_widgets` (graphical) and a display-free guard that a cache hit sends no runtime command

## Phase 7: Docs and Verification

- [ ] Task: `docs/slack-product-surfaces-design.md`: boundary allows read-only canvas rendering; native canvas editor stays deferred
- [ ] Task: `README.md` limitations: canvases now read-only
- [ ] Task: `AGENTS.md` Performance: canvas loads are lazy (tab activation only), runtime-side fetch and conversion, cache plus perf guard names
- [ ] Task: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, graphical suite under Xvfb
- [ ] Task: Manual check with `cargo run -- --debug`: channel canvas, pinned canvas, DM canvas, failure (revoked access), `scope="performance"` lines unchanged for conversations without canvases
