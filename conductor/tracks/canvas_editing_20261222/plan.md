# Plan: Line-Level Canvas Editing

Status: deferred on 2026-12-22, no phase started. See "Status" in `spec.md`. Resume at Phase 0.

## Phase 0: Write Spike (hard gate)

Uses its own user token with `canvases:read`, `canvases:write` and `files:read` (user approved one throwaway canvas). Conduit's own sign-in cannot serve: its OAuth requests only `DEFAULT_USER_SCOPES`, without canvas scopes, until Phase 3.

- [ ] Task: User creates a spike-only Slack app with those three user scopes, installs it, and stores its user token in the keyring (`conduit-canvas-spike` / `token`)
- [ ] Task: Spike script (outside the repo): create a throwaway standalone canvas (`canvases.create`, visible only to the user), insert known markdown (paragraphs, headings, bullet/numbered/check lists, code block, mention, link), download its HTML, then:
  - `canvases.sections.lookup` and compare returned ids with HTML element ids
  - `replace`, `insert_after`, `delete` on HTML ids of `p`, `h*`, `li`, code block; record whether ids survive a replace
  - send an edit with a deleted id; record the error
  - check how mentions and links appear in the HTML (entity ids present?)
  - delete the throwaway canvas, then remove the keyring entry and the spike app
- [ ] Task: Record results in spec "Spike Findings" and adjust phases; stop if HTML ids are not usable section ids

## Phase 1: Model and Serializer

- [ ] Task: Keep `section_id` on editable `CanvasDocument` blocks and list items; keep mention target ids if the HTML has them
- [ ] Task: `src/canvas/markdown.rs`: block to canvas markdown, `None` for non-round-trippable blocks
- [ ] Task: Editability classification per block (`CanvasNode::edit_target()`), unit tests per fixture

## Phase 2: Runtime Write Path

- [ ] Task: `src/slack/canvas_edit.rs`: `canvases.edit` request builder that cannot express a whole-canvas replace (type-level), `conversations.canvases.create`
- [ ] Task: `EditCanvas` / `CreateChannelCanvas` commands and events, one write in flight per canvas, `canvas_editing_locked` backoff
- [ ] Task: Conflict check (`files.info` `edit_timestamp`, re-download, section text compare) and forced reload after a write
- [ ] Task: Runtime tests with the counting mock Slack: request bodies, no-section replace impossible, conflict detection, locked retry, error mapping

## Phase 3: Auth Gate and Preferences

- [ ] Task: Granted scope check from `StoredToken::scope`; per-canvas gate from `files.info` `editable` / `access`
- [ ] Task: "Enable canvas editing" preference that adds the scopes to the next OAuth connect; reconnect hint on `missing_scope`

## Phase 4: Editing UI

- [ ] Task: Hover/focus affordances on editable lines; inline entry editor (`Enter`, `Esc`, `Ctrl+Enter`); code block editor
- [ ] Task: Row menu delete with undo toast; check item toggle; empty canvas **Add text**
- [ ] Task: Conflict dialog (Reload / Overwrite), draft kept on failure
- [ ] Task: Poll and realtime reloads defer while a line is being edited
- [ ] Task: **Create canvas** for channels without one

## Phase 5: Tests

- [ ] Task: Graphical tests (`mod graphical`): gate off for session tokens, affordances only on editable lines, edit/insert/delete/toggle send the right commands, conflict keeps the draft, reload deferred while editing, create canvas opens the new tab
- [ ] Task: Perf guard: entering and leaving edit mode on one line rebuilds only that line's widgets

## Phase 6: Docs and Verification

- [ ] Task: README, `docs/slack-product-surfaces-design.md`, AGENTS.md
- [ ] Task: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, graphical suite under Xvfb, `meson compile -C _build`
- [ ] Task: Manual check on a test canvas: edit, insert, delete, toggle, conflict from Slack web, create channel canvas in a test channel
