# Spec: Line-Level Canvas Editing

## Overview

Canvas tabs (track `canvas_tabs_20261124`) render Slack canvases read-only. This track makes them editable line by line: click a line to edit it as markdown in place, insert a line below, delete a line, toggle a check item. It also lets a channel without a canvas create its channel canvas. Anything Conduit cannot round-trip safely stays read-only, with **Open in Slack** for the rest.

## Status

Deferred on 2026-12-22, before any code was written. The design below is agreed, but it depends on Phase 0, which has not run.

- Done: research and design, live check that browser session tokens are refused, spike script (kept outside the repo, compiled but never run against Slack).
- Blocked on: a Slack user token with `canvases:read`, `canvases:write` and `files:read`, from a separate spike-only app.
- Open assumption: HTML `temp:C:...` ids work as `canvases.edit` section ids. If they do not, the section targeting in this spec has to change.
- Resume at: Phase 0 in `plan.md`. Phase 1 does not start before it.

## Decisions

| Topic | Decision |
|-------|----------|
| Auth | Editing only for OAuth sign-ins whose granted scopes (`StoredToken::scope`) include `canvases:read` and `canvases:write`. Browser sessions (`xoxc`) stay read-only: Slack answers `not_allowed_token_type` to canvas API calls (verified live). The canvas view shows a short "Sign in with OAuth to edit" hint instead of edit affordances. |
| Per-canvas gate | Edit affordances only when `files.info` reports `editable: true` and `access: "write"`. |
| Granularity | One block per edit: paragraph, heading (h1-h3), single leaf list item (bullet, numbered, check), whole code block. |
| Read-only blocks | Tables and cells, flexbox columns, callouts, block images, embedded file/link chips and unfurls, `default-content` placeholders, list items with nested children, quotes, and any block containing an inline Conduit cannot serialize (e.g. underline, unknown entity). |
| Interaction | Click an editable line: inline entry prefilled with its markdown; `Enter` saves (`replace`), `Esc` cancels. `Ctrl+Enter` or the row's add button inserts below (`insert_after`). Row menu **Delete line** (`delete`, with undo toast that re-inserts). Check item click toggles (`replace` with `- [ ]` / `- [x]`), no editor. Empty canvas: **Add text** (`insert_at_end`). |
| Writes | `canvases.edit` with exactly one change per call, always with a `section_id` for `replace` and `delete`. A `replace` without `section_id` replaces the whole canvas and is forbidden by construction (no code path can build it). One write in flight per canvas; others queue. |
| Conflicts | Slack has no compare-and-swap. Before each write: `files.info`; if `edit_timestamp` moved since the shown document, re-download, check the target section still exists with unchanged text; if not, keep the user's draft and show "Changed by someone else" with Reload / Overwrite. After each write: refetch and re-render (ids can change). `canvas_editing_locked`: retry with backoff (3 tries). |
| Channel canvas | **Create canvas** when the channel has no usable `properties.canvas` (missing or `is_empty`) and the auth gate passes. `conversations.canvases.create { channel_id }`; on `channel_canvas_already_exists` re-read `conversations.info`. New tab opens on the created canvas. |
| Scopes rollout | Adding `canvases:read` / `canvases:write` to the requested OAuth scopes breaks sign-in for apps not updated (Slack rejects unknown scopes). Request them only when the user opts in ("Enable canvas editing" in preferences), so existing setups keep working; README manifest lists them as optional. |

## Requirements

1. **Markdown serializer** (`src/canvas/markdown.rs`): `CanvasNode` block to Slack canvas markdown, pure. Inline: bold, italic, strike, code, links, emoji shortcodes, user/channel mentions (`<@U...>`, `<#C...>`; needs the entity id, see Requirement 2). Returns `None` for blocks that cannot round-trip, which makes them read-only. Round-trip tests against fixtures: serialize, parse the markdown Slack would render back, compare.
2. **Section ids and entities in the model**: `CanvasDocument` blocks keep the element `temp:C:...` id as `section_id` (one per paragraph, heading, list item, code block). Mentions keep their target id when the HTML carries one; if Slack's HTML has no id for a mention, a line containing it is read-only.
3. **Runtime**: commands `EditCanvas { file_id, op }` (`Replace { section_id, markdown }`, `InsertAfter { section_id, markdown }`, `InsertAtEnd { markdown }`, `Delete { section_id }`) and `CreateChannelCanvas { channel_id }`; events `CanvasEdited { file_id }` (followed by a forced reload), `CanvasEditFailed { file_id, error, draft }`, `CanvasEditConflict { file_id, draft }`, `ChannelCanvasCreated { channel_id, file_id }`. Typed errors map Slack codes (`canvas_editing_failed`, `canvas_editing_locked`, `canvas_not_found`, `canvas_too_large`, `restricted_action`, `missing_scope`, `not_allowed_token_type`, free-tier codes).
4. **UI**: edit affordances on hover/focus for editable lines only; inline `GtkEntry` (single line) or `GtkTextView` (code block); keyboard: `Enter`, `Esc`, `Ctrl+Enter`, `Delete` row action via menu; accessible labels. The poll and realtime reload never replace a line that is being edited; they defer until the edit ends.
5. **Preferences and auth**: "Enable canvas editing" switch adds the two scopes to the next OAuth connect; the canvas view explains when a reconnect is needed (`missing_scope`).
6. **Docs**: README (feature, optional scopes in manifest, limitations), `docs/slack-product-surfaces-design.md` boundary (line-level editing via the public API; no realtime co-editing), AGENTS.md (write path rules, no whole-canvas replace).

## Acceptance Criteria

- Browser session: no edit affordances, hint shown, zero canvas write calls.
- OAuth with scopes: editing a paragraph changes exactly that section in Slack; the rest of the canvas, its comments and other sections are untouched.
- Insert below, delete (with undo), check toggle and code block edit work and survive a reload.
- Read-only blocks show no edit affordance.
- A concurrent change to the same line by someone else is detected and the draft is kept.
- A channel without a canvas can create one; it appears as a tab.
- No code path can send `replace` without `section_id` (unit test on the request builder).

## Out of Scope

- Realtime character-level co-editing (Slack's internal Quip editor).
- Editing tables, columns, callouts, images, embeds.
- Standalone canvas creation, canvas deletion, renaming, comments.
- Editing with browser session tokens.

## Spike Findings

To fill in from Phase 0 (throwaway canvas, user approved): whether HTML `temp:C:` ids equal `section_id`s for `p`, `li`, `h*`, code blocks; whether a replaced section keeps its id; the error for a stale id; how mentions appear in the HTML after insertion.
