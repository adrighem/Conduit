# Slack Product Surfaces Design

## Assessment

Most Slack product surfaces should not be implemented natively in Conduit.

Canvases, lists, workflows, clips, and similar surfaces are large Slack products with their own permissions, collaboration models, editors, realtime behavior, and enterprise policy. A lightweight GNOME desktop client should expose references to those surfaces clearly and open Slack for advanced interaction.

Huddles use a narrower hybrid boundary. Conduit can safely provide supported discovery, presence, preflight, notifications, native media infrastructure, and an exact external handoff. Production participation remains external until both Slack's unpublished bootstrap and the Amazon Chime bridge are verified compatible.

## Current Slice

This slice provides honest affordances for advanced surfaces:

- Block Kit action elements with URLs render as clickable action chips instead of inert labels.
- The existing external link handler opens those URLs in the user's browser or Slack-capable handler.
- Button labels show unicode `:shortcode:` emoji as glyphs (display only, the click path never reads the label). Workspace image emoji stay as `:name:` text.
- Block Kit and legacy attachment callback controls retain their labels and shape, then open the exact originating message in Slack through `chat.getPermalink`.
- Block Kit `table` blocks render as a bordered native grid (raw and rich text cells, bold header row) instead of being dropped.
- Slack remains responsible for confirmations, option loading, authorization, callback delivery, and message updates.

This keeps workflow buttons, menus, canvas/list links, and other Slack-hosted controls understandable and usable without fabricating another app's interaction payload.

## Boundary

Conduit should natively render references and summaries when Slack includes them in messages. It should not natively create, edit, administer, or run advanced Slack product surfaces.

Canvases are the one surface Conduit renders in full, read-only: a conversation's canvas tabs (Slack's `properties.tabs`) appear next to Messages, and each canvas is downloaded as Slack's Quip HTML, converted off the GTK thread into a native page model and shown with native widgets. Editing, comments and anything interactive stay in Slack through **Open in Slack**. See the canvas tabs track (`conductor/tracks/canvas_tabs_20261124/`) for the wire format.

For huddles, Conduit may render supported active-room metadata and maintain a generic, capability-gated media engine. That engine and its synthetic harness are not evidence of Slack huddle interoperability. See [Slack huddles](huddles.md) for the current boundary.

## Deferred

The following remains out of scope unless Slack provides stable lightweight APIs that fit Conduit:

- Native canvas editor.
- Native list/project-management UI.
- Native workflow builder.
- Starting huddles or enabling native production participation without verified Slack and Amazon Chime adapters.
- Slack AI authoring, recaps, or summaries.
- Admin-only Slack Connect or product-surface policy management.

## Tests

The implementation should keep unit coverage for:

- Block Kit action URL rendering.
- Non-URL action exact-message handoff.
- Legacy attachment content, bot identity, and callback-data redaction.
- External link safety checks.
- Huddle discovery scoping, capability gating, and exact HTTPS fallback construction.
