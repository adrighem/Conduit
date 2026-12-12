# Spec: Canvas Pane

## Overview

Add a canvas pane that slides in from the right when toggled by a header bar button. The canvas pane shares the existing `AdwOverlaySplitView` sidebar slot with the thread pane via a `GtkStack` — they are alternative right-side panels and cannot be visible simultaneously.

## Requirements

1. **Canvas toggle button** in the main header bar (between search and menu buttons) that opens/closes the canvas pane. Button is visible only when the current conversation has canvas data.

2. **Canvas pane** renders canvas metadata: title, last edited timestamp, participants list, and an "Open in Slack" button. Content is read-only.

3. **Canvas detection** via `SlackConversation::has_canvas()` method that reads `extra["properties"]["canvas"]` from the conversation payload.

4. **Shared sidebar slot**: Thread pane and canvas pane coexist in the existing `thread_split` (`AdwOverlaySplitView`) via a `GtkStack` wrapper. Switching between them does not close the thread pane's state — only the visible page changes.

5. **Resize handle** (`thread_resize_handle`) is hidden when canvas is visible (canvas is not resizable).

6. **Product boundary**: Conduit renders canvas references and summaries only. No native canvas editor. "Open in Slack" hands off to Slack for advanced interaction.

## Acceptance Criteria

- Canvas toggle button appears in header bar when current conversation has `properties.canvas` metadata.
- Toggling canvas opens a right-side panel with canvas metadata and "Open in Slack" button.
- Thread pane state is preserved when canvas is toggled (reopening thread after canvas toggle shows the same thread).
- Resize handle is hidden in canvas mode, visible in thread mode.
- Closing canvas (via close button or toggle) restores thread page.
- `SlackConversation::has_canvas()` correctly detects canvas metadata presence.
- No canvas button or pane for conversations without canvas data.

## Out of Scope

- Native canvas editor (deferred per design doc).
- Rendering actual canvas content from Slack API.
- Canvas notifications or real-time canvas updates.
- Simultaneous thread and canvas visibility.
- Canvas in huddle rooms (huddle canvas fields exist but are not consumed).

## Design Doc Reference

`docs/slack-product-surfaces-design.md` — Canvas is explicitly deferred as a native product surface. Conduit's boundary is to surface references and hand off to Slack.
