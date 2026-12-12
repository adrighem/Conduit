# Canvas Pane Implementation Plan (Revised)

## Overview

Add a canvas pane that slides in from the right, toggled by a header bar button. Canvas pane **replaces** the thread pane in the existing `AdwOverlaySplitView` sidebar slot — they share one overlay split and cannot be visible simultaneously. When canvas opens, thread closes (and vice versa).

**Product boundary:** Render references and summaries only. Open Slack for advanced interaction. No native canvas editor.

## Architecture Decision

**One `AdwOverlaySplitView` (`thread_split`), two sidebar widgets swapped via `GtkStack`.**

The existing `thread_split` sidebar slot holds a `GtkOverlay` containing the thread pane. Canvas pane uses the same overlay split but wraps both thread and canvas widgets in a `GtkStack` inside the sidebar slot, switching between them. This avoids:
- Adding a second overlay split (overcomplicated layout)
- Overlapping widgets (sibling placement in GtkOverlay)
- Independent toggle (thread and canvas are alternative right-side panels by design)

```
AdwOverlaySplitView (thread_split)
├── content: AdwToolbarView → message_pane
└── sidebar: GtkOverlay
    ├── child: GtkStack (surface_stack)
    │   ├── "thread" → thread toolbar + thread content
    │   └── "canvas" → canvas toolbar + canvas content
    └── overlay: thread_resize_handle (only visible in thread mode)
```

## Files Changed

| File | Action | Description |
|------|--------|-------------|
| `src/canvas_pane.rs` | New | Canvas pane struct, mirrors ThreadPane pattern |
| `src/models.rs` | Modify | Add `has_canvas()` method on `SlackConversation` |
| `src/window.rs` | Modify | Wire canvas toggle, surface stack, canvas pane lifecycle |
| `src/window.ui` | Modify | Wrap thread sidebar in GtkStack, add canvas widgets |
| `src/main.rs` | Modify | Export `canvas_pane` module |
| `src/store/tests.rs` | Modify | Test `has_canvas()` method |

## 1. New File: `src/canvas_pane.rs`

Mirrors `ThreadPane` (~90 lines). Canvas pane owns the visual lifecycle for canvas content.

```rust
pub(crate) struct CanvasPane {
    stack: gtk::Stack,           // The surface_stack in sidebar
    title: adw::WindowTitle,     // canvas_title
    view_box: gtk::Box,          // canvas_view_box
    content_widget: Rc<RefCell<Option<gtk::Widget>>>,
}
```

**Methods:**
- `new(stack, title, view_box) -> Self` — borrows GTK widgets
- `show_placeholder(text: &str)` — switches stack to "canvas", sets title, shows placeholder
- `close()` — hides sidebar via `stack` (caller controls this, see window.rs)
- `is_visible() -> bool` — returns `stack.get_visible_child_name() == Some("canvas")`

**Canvas content rendering:**
- Placeholder: "No canvas available for this conversation"
- When canvas data present: render title, last edited timestamp, participants, "Open in Slack" button
- Built as vertical `gtk::Box` with labels + button, no external deps

## 2. UI Changes: `src/window.ui`

### Wrap thread sidebar in GtkStack

Replace the existing sidebar `GtkOverlay` (window.ui lines 998-1216) with:

```xml
<property name="sidebar">
  <object class="GtkOverlay">
    <child>
      <object class="GtkStack" id="surface_stack">
        <property name="transition-type">slide-left-right</property>
        
        <!-- Thread page (existing content, restructured) -->
        <child>
          <object class="GtkStackPage">
            <property name="name">thread</property>
            <property name="child">
              <object class="AdwToolbarView">
                <!-- ... existing thread header bar (lines 1002-1018) ... -->
                <property name="content">
                  <object class="GtkBox" id="thread_pane">
                    <!-- ... existing thread content (lines 1020-1197) ... -->
                  </object>
                </property>
              </object>
            </property>
          </object>
        </child>
        
        <!-- Canvas page (new) -->
        <child>
          <object class="GtkStackPage">
            <property name="name">canvas</property>
            <property name="child">
              <object class="AdwToolbarView">
                <child type="top">
                  <object class="AdwHeaderBar">
                    <property name="show-start-title-buttons">False</property>
                    <property name="show-end-title-buttons">False</property>
                    <property name="title-widget">
                      <object class="AdwWindowTitle" id="canvas_title">
                        <property name="title" translatable="yes">Canvas</property>
                      </object>
                    </property>
                    <child type="end">
                      <object class="GtkButton" id="canvas_close_button">
                        <property name="icon-name">window-close-symbolic</property>
                        <property name="tooltip-text" translatable="yes">Close Canvas</property>
                      </object>
                    </child>
                  </object>
                </child>
                <property name="content">
                  <object class="GtkBox" id="canvas_view_box">
                    <property name="orientation">vertical</property>
                    <property name="hexpand">True</property>
                    <property name="vexpand">True</property>
                    <property name="margin-start">12</property>
                    <property name="margin-end">12</property>
                    <property name="margin-top">12</property>
                    <property name="margin-bottom">12</property>
                    <child>
                      <object class="GtkLabel" id="canvas_placeholder">
                        <property name="label" translatable="yes">No canvas available</property>
                        <property name="hexpand">True</property>
                        <property name="vexpand">True</property>
                        <property name="valign">center</property>
                        <property name="halign">center</property>
                        <style>
                          <class name="dim-label"/>
                        </style>
                      </object>
                    </child>
                  </object>
                </property>
              </object>
            </property>
          </object>
        </child>
      </object>
    </child>
    
    <!-- Resize handle: only visible in thread mode -->
    <child type="overlay">
      <object class="GtkSeparator" id="thread_resize_handle">
        <property name="orientation">vertical</property>
        <property name="halign">start</property>
        <property name="valign">fill</property>
        <property name="width-request">10</property>
        <property name="focusable">True</property>
        <property name="tooltip-text" translatable="yes">Resize Thread Pane</property>
        <style>
          <class name="wide"/>
        </style>
      </object>
    </child>
  </object>
</property>
```

### Add canvas toggle button in header bar

Insert between `message_search_button` (line 623-627) and `GtkMenuButton` (line 628-635):

```xml
<child type="end">
  <object class="GtkToggleButton" id="canvas_toggle_button">
    <property name="icon-name">x-office-document-symbolic</property>
    <property name="tooltip-text" translatable="yes">Show Canvas</property>
    <property name="visible">False</property>
  </object>
</child>
```

- Icon: `x-office-document-symbolic`
- Initially hidden; shown when current conversation has canvas
- Toggle button reflects open/closed state

## 3. Window Changes: `src/window.rs`

### Template child declarations (around line 391-447)

Add after existing thread_pane template children:

```rust
pub surface_stack: TemplateChild<gtk::Stack>,
pub canvas_toggle_button: TemplateChild<gtk::ToggleButton>,
pub canvas_title: TemplateChild<adw::WindowTitle>,
pub canvas_close_button: TemplateChild<gtk::Button>,
pub canvas_view_box: TemplateChild<gtk::Box>,
pub canvas_placeholder: TemplateChild<gtk::Label>,
```

### Canvas pane controller (around line 4320, after thread_pane creation)

```rust
let canvas_pane = CanvasPane::new(
    &self.imp().surface_stack.get(),
    &self.imp().canvas_title.get(),
    &self.imp().canvas_view_box.get(),
);
*self.imp().canvas_pane_controller.borrow_mut() = Some(canvas_pane);
```

Add to imp struct (around line 575):

```rust
pub(super) canvas_pane_controller: RefCell<Option<CanvasPane>>,
```

### Header bar toggle wiring (around line 5243, after search button wiring)

```rust
imp.canvas_toggle_button.connect_toggled(move |button| {
    if let Some(window) = weak_window.upgrade() {
        let visible = button.is_active();
        window.set_canvas_pane_visible(visible);
    }
});

imp.canvas_close_button.connect_clicked(move |button| {
    if let Some(window) = weak_window.upgrade() {
        window.set_canvas_pane_visible(false);
    }
});
```

### `set_canvas_pane_visible` method

```rust
fn set_canvas_pane_visible(&self, visible: bool) {
    let imp = self.imp();
    
    // Sync toggle button state
    if imp.canvas_toggle_button.is_active() != visible {
        imp.canvas_toggle_button.set_active(visible);
    }
    
    if visible {
        // Switch surface stack to canvas page
        imp.surface_stack.set_visible_child_name("canvas");
        
        // Show canvas content or placeholder
        imp.canvas_pane_controller
            .borrow()
            .as_ref()
            .unwrap()
            .show_placeholder("Canvas content coming from Slack...");
        
        // Ensure sidebar is visible (canvas needs sidebar open)
        imp.thread_split.set_show_sidebar(true);
        
        // Hide resize handle (canvas is not resizable)
        imp.thread_resize_handle.get().set_visible(false);
    } else {
        // Switch back to thread page
        imp.surface_stack.set_visible_child_name("thread");
        
        // Restore resize handle visibility
        imp.thread_resize_handle.get().set_visible(true);
        
        // Ensure sidebar is visible for thread
        imp.thread_split.set_show_sidebar(true);
    }
}
```

**Key design decision:** Canvas mode does NOT call `thread_pane.close()`. Both thread and canvas share the same sidebar visibility (`thread_split.set_show_sidebar`). The `GtkStack` page controls which content is shown; sidebar visibility is independent. When canvas opens, sidebar stays open and stack switches to canvas page. When canvas closes, stack switches back to thread page. Thread pane state (open/closed) is preserved across canvas toggle.

### Surface stack initial state

In `setup_message_view()` or window construction, ensure initial state:

```rust
imp.surface_stack.set_visible_child_name("thread");
```

### Show/hide canvas button based on conversation state

In `select_conversation()` (around line 13602), after closing thread pane:

```rust
fn update_canvas_button_visibility(&self) {
    let imp = self.imp();
    let channel_id = imp.workspace.view.borrow().visible_channel_id();
    let has_canvas = channel_id
        .and_then(|id| imp.workspace.conversations.borrow().get(id))
        .map(|c| c.has_canvas())
        .unwrap_or(false);
    
    imp.canvas_toggle_button.set_visible(has_canvas);
    
    // Close canvas if conversation no longer has canvas
    if !has_canvas && imp.surface_stack.get_visible_child_name() == Some("canvas") {
        self.set_canvas_pane_visible(false);
    }
}
```

Call `update_canvas_button_visibility()` at end of `select_conversation()`.

### Update thread resize handle visibility

Add a `notify::visible-child-name` handler on `surface_stack`:

```rust
imp.surface_stack.connect_notify_local(Some("visible-child-name"), move |stack, _param| {
    let is_thread = stack.get_visible_child_name() == Some("thread");
    // thread_resize_handle is accessed via template child
    // Set its visible property based on thread mode
});
```

Or simpler: set `thread_resize_handle.visible` in `set_canvas_pane_visible`:

```rust
// In set_canvas_pane_visible, when switching to canvas:
imp.thread_resize_handle.get().set_visible(false);
// When switching back to thread:
imp.thread_resize_handle.get().set_visible(true);
```

### Focus handling (no change needed)

Canvas pane contains only labels and a button — no focusable editable content. Escape key handler (line 5054) checks `thread_split.shows_sidebar()`, which returns true when canvas is open (sidebar stays visible). However, the focus check `is_focus_in_conversation_or_thread` only looks at message_pane and thread_pane. Since canvas has no focusable content that needs Escape handling, no changes to this function.

### Paste focus (no change needed)

Canvas pane has no editable content — paste targets don't apply. Canvas pane widgets fall through to `ConversationPanePasteFocus::Outside` in the existing paste detection logic (line 9763-9772). No enum variant or paste handler changes needed.

## 4. Model Change: `src/models.rs`

Add `has_canvas()` method on `SlackConversation`, following `has_huddle_metadata()` pattern (line 78):

```rust
pub fn has_canvas(&self) -> bool {
    self.extra
        .get("properties")
        .and_then(|properties| properties.get("canvas"))
        .is_some_and(|canvas| !canvas.is_null())
}
```

## 5. Module Export: `src/main.rs`

Add:
```rust
mod canvas_pane;
```

## 6. Tests: `src/store/tests.rs`

Add test for `has_canvas()`:

```rust
#[test]
fn conversation_has_canvas_detection() {
    let with_canvas: SlackConversation = serde_json::from_value(serde_json::json!({
        "id": "C123",
        "properties": { "canvas": { "enabled": true } }
    }))
    .unwrap();
    assert!(with_canvas.has_canvas());

    let without_canvas: SlackConversation = serde_json::from_value(serde_json::json!({
        "id": "C456"
    }))
    .unwrap();
    assert!(!without_canvas.has_canvas());

    let null_canvas: SlackConversation = serde_json::from_value(serde_json::json!({
        "id": "C789",
        "properties": { "canvas": null }
    }))
    .unwrap();
    assert!(!null_canvas.has_canvas());
}
```

## Implementation Order

1. `src/models.rs` — add `has_canvas()` method
2. `src/canvas_pane.rs` — new file, mirror ThreadPane pattern
3. `src/window.ui` — wrap thread sidebar in GtkStack, add canvas widgets, add toggle button
4. `src/window.rs` — template children, surface stack wiring, canvas pane controller, toggle callbacks, focus/paste updates
5. `src/main.rs` — module export
6. `src/store/tests.rs` — test `has_canvas()` method

## Performance

- Canvas pane content is static metadata — no virtualization, no row pooling
- Canvas button visibility: O(1), single bool check
- No network calls for canvas metadata — data in conversation payload
- Surface stack switch: O(1), GTK internal widget visibility toggle
- Canvas pane widget tree: ~10 widgets (vs thread pane ~20 with timeline)

## Threading

- Canvas pane created on GTK thread during window setup
- Content rendered on GTK thread when conversation selected
- No worker threads needed

## Future Extensions (out of scope)

- Render actual canvas content from Slack API
- Canvas editor (deferred per design doc)
- Canvas notifications
- Simultaneous thread + canvas visibility (requires nested split)
