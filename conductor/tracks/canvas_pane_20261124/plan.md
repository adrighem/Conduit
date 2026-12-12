# Plan: Canvas Pane

## Phase 1: Model Layer

- [ ] Task: Add `has_canvas()` method on `SlackConversation` in `src/models.rs`
  - Reads `extra["properties"]["canvas"]` following `has_huddle_metadata()` pattern
  - Returns `true` when key exists and value is not null
- [ ] Task: Add unit test for `has_canvas()` in `src/store/tests.rs`
  - Tests with canvas enabled, without canvas, and with null canvas value

## Phase 2: Canvas Pane Widget

- [ ] Task: Create `src/canvas_pane.rs` — new module mirroring `ThreadPane` pattern
  - `CanvasPane` struct with `gtk::Stack` reference, title, view_box
  - Methods: `new()`, `show_placeholder()`, `is_visible()`
  - Canvas content: vertical box with labels (title, last edited, participants) + "Open in Slack" button
- [ ] Task: Export `canvas_pane` module in `src/main.rs`

## Phase 3: UI Template

- [ ] Task: Wrap thread sidebar in `GtkStack` (`surface_stack`) inside `thread_split`'s `GtkOverlay`
  - Thread page: existing `AdwToolbarView` with thread header bar + thread content
  - Canvas page: new `AdwToolbarView` with canvas header bar + canvas content
  - Resize handle remains as overlay (hidden in canvas mode)
- [ ] Task: Add canvas pane widgets to canvas page
  - `canvas_title` (AdwWindowTitle), `canvas_close_button` (GtkButton)
  - `canvas_view_box` (GtkBox), `canvas_placeholder` (GtkLabel)
- [ ] Task: Add canvas toggle button in header bar (`canvas_toggle_button`, `GtkToggleButton`)
  - Between `message_search_button` and `GtkMenuButton`
  - Icon: `x-office-document-symbolic`
  - Initially hidden (`visible=False`)

## Phase 4: Window Integration

- [ ] Task: Add template child declarations in `src/window.rs`
  - `surface_stack`, `canvas_toggle_button`, `canvas_title`, `canvas_close_button`, `canvas_view_box`, `canvas_placeholder`
- [ ] Task: Create `CanvasPane` controller in `setup_message_view()`
  - Store in `canvas_pane_controller: RefCell<Option<CanvasPane>>`
- [ ] Task: Wire `canvas_toggle_button` toggled callback
  - Calls `set_canvas_pane_visible()`
- [ ] Task: Wire `canvas_close_button` clicked callback
  - Calls `set_canvas_pane_visible(false)`
- [ ] Task: Implement `set_canvas_pane_visible()` method
  - Syncs toggle button state
  - Switches `surface_stack` visible child name
  - Manages `thread_resize_handle` visibility
  - Calls canvas pane show_placeholder when opening
- [ ] Task: Implement `update_canvas_button_visibility()`
  - Checks `visible_channel_id()` + catalog lookup for `has_canvas()`
  - Shows/hides `canvas_toggle_button`
  - Closes canvas if conversation no longer has canvas data
- [ ] Task: Call `update_canvas_button_visibility()` at end of `select_conversation()`

## Phase 5: Verification

- [ ] Task: Run `cargo check` and `cargo test`
- [ ] Task: Manual verification — test canvas toggle with a conversation that has canvas metadata
- [ ] Task: Verify thread pane state is preserved across canvas toggle
- [ ] Task: Verify resize handle visibility toggles correctly
