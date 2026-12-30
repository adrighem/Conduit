# Maintainer Decisions

## 2026-06-17

- Initialized maintainer memory for `adrighem/Conduit`.
- Verified there are no open GitHub issues or pull requests at initialization time.
- Verified local CI-equivalent checks pass on the current working tree:
  - `cargo fmt --check`
  - `cargo test`
  - `meson compile -C _build`
  - `meson test -C _build`

## 2026-06-18

- Maintainer workflow continues with manual fallback because the installed skill package does not include its referenced triage script or reference files.
- Sidebar work should proceed as a structured architecture slice using `docs/sidebar-improvement-plan.md` rather than adding more list-rendering logic directly to `src/window.rs`.
- No public GitHub action is needed: there are no open issues or pull requests to triage.

## 2026-06-19

- Continued maintainer workflow with manual fallback because the installed skill package still does not include its referenced triage script or reference files.
- Verified live GitHub backlog remains empty: no open or historical issues or pull requests returned by `gh`.
- Verified recent GitHub Actions are healthy: latest CI and CodeQL runs on `main` completed successfully.
- Sidebar implementation is now the highest-priority local release-readiness slice to finish and commit: it restores native GTK navigation with tested grouping/sorting behavior and currently leaves the worktree dirty.
- No public GitHub action is needed today.

## 2026-06-19 Execution

- Committed the native GTK sidebar slice first as `b97419f`.
- Added preventive intake and contributor guidance in `0230dc5`: GitHub issue forms, PR template, and `CONTRIBUTING.md`.
- Did not add Clippy to CI yet. `cargo-clippy` is installed locally, but the installed `clippy-driver` is version `0.1.87` and behaves as Rust 1.87, while current resolved dependencies require Rust 1.88 or newer. The normal `cargo` and `rustc` are 1.95.

## 2026-06-19 Clippy Gate

- After `cargo-clippy` was upgraded to match Rust 1.95, enabled `cargo clippy --all-targets -- -D warnings` in CI.
- Fixed the current warning set before adding the gate, so the lint check is immediately actionable rather than aspirational.
- Updated contributor and pull request checklists to include the same Clippy command.

## 2026-06-19 Maintainer Activation

- Continued maintainer workflow with manual fallback because the installed skill package still lacks its referenced triage script and reference files.
- No public GitHub action is needed: the open issue and pull request backlog is empty.
- Treat the current local branch state as the immediate maintenance priority. The repo is six commits ahead of `origin/main` and has uncommitted sidebar follow-up work; remote CI has not validated that combined state yet.
- Keep the sidebar follow-up grouped as one reviewable local change set because the code, row behavior tests, README wording, and sidebar design docs describe the same UX contract.

## 2026-06-19 Recommendation Implementation

- Implemented the activation recommendations locally instead of opening public backlog items, because the requested work was directly actionable in the repository.
- Kept sidebar row activation polish, tests, README updates, and sidebar design docs in a single commit to preserve review context.
- Added a lightweight security reporting policy and issue-template redirect to reduce the chance of Slack tokens, OAuth codes, or private workspace data being posted publicly.
- Prepared the local stack for push after validation; no issue, pull request, label, release, or public comment action was taken.

## 2026-06-20 Maintainer Pass

- Continued maintainer workflow with manual fallback because the installed skill package still lacks its referenced triage script and reference files.
- No issue or PR triage action is needed: the open GitHub backlog is empty.
- Kept the session work split into focused local commits: cache behavior, debug diagnostics, and sidebar icon resources.
- Treated `--debug` conversation dumps as sensitive diagnostics and documented that they may include private workspace metadata while still avoiding access tokens and authorization codes.
- Did not push the local commits because pushing is a public repository action and needs explicit approval.

## 2026-06-20 Modernization Follow-up

- Continued maintainer workflow with manual fallback because the installed skill package still lacks its referenced triage script and reference files.
- No issue or PR triage action is needed: the open and fetched historical GitHub backlog is empty.
- Treat the post-modernization feature set as ready for release-readiness validation rather than more breadth-first feature work.
- Prioritize real-workspace smoke testing, OAuth scope migration notes, and Flatpak/release packaging because those reduce likely user setup and support failures.
- No issue, pull request, label, release, or public comment action was taken.

## 2026-07-03 Maintainer Pass

- Continued maintainer workflow with manual fallback because the installed skill package still lacks its referenced triage script and reference files.
- No public triage action is needed: inbox notifications, issues, pull requests, Dependabot alerts, code scanning alerts, historical issues, and historical pull requests are all empty.
- Implemented the low-risk OAuth scope migration documentation locally instead of opening a tracking issue.
- Treat real-workspace OAuth reconnect smoke testing and Flatpak packaging validation as the next maintenance priorities.
- No issue, pull request, label, release, or public comment action was taken.

## 2026-07-10 CI Follow-up

- Diagnosed failed GitHub Actions run `29090777347` on `dee54bc`: formatting passed, while strict Clippy failed on `enum_variant_names` and `derivable_impls` in `src/sidebar.rs`.
- Fixed both lints locally by shortening internal placeholder variant names and deriving `Default` for `SidebarBuildOptions`; user-facing labels and behavior are unchanged.
- Verified the full CI sequence locally. No public GitHub action was taken; pushing remains subject to explicit approval.

## 2026-07-10 Architecture and UX Modernization

- The failed CI run `29090777347` was limited to two stable-Clippy findings and was already superseded by successful run `29091467301` for `227b099`.
- Kept exact search result context transient so opening an older result cannot replace the authoritative latest-history cache.
- Scoped notifications and drafts by Slack team and user; draft completion clears only unchanged submitted text.
- No issue, pull request, label, release, or public comment action is needed. The user explicitly authorized pushing the verified local stack.

## 2026-07-13 CI Follow-up

- Diagnosed CI run `29235054733`: formatting passed and strict Clippy 1.97 failed only on `assertions_on_constants` in the About-logo size test.
- Kept the invariant as a compile-time assertion instead of suppressing the lint.
- The checkout Node.js deprecation notice is unrelated to the failure and does not justify broadening this fix.
- No issue, pull request, label, release, or comment action was taken; the request authorizes pushing this focused CI fix.

## 2026-07-14 Maintainer Pass

- Ship the validated DM synchronization fix before starting another code change; it addresses observed message visibility loss but remains uncommitted and has no remote CI result.
- Treat ISSUE:1 as the next focused bug. Its quick-action toolbar is pinned by pointer focus through `:focus-within`; fix it without weakening keyboard access.
- Defer repository ruleset changes until explicit approval because they alter public repository policy. Update `actions/checkout` separately from product fixes.
- No issue comment, label, closure, pull request, release, or repository-setting change was made.

## 2026-07-14 Post-Feature Audit

- Do not bulk-close ISSUE:1–7 solely from commit footers. ISSUE:1, ISSUE:4, and ISSUE:6 are closure-ready once remote CI is green; ISSUE:2, ISSUE:3, ISSUE:5, and ISSUE:7 retain concrete acceptance gaps.
- Treat CI run `29325605695` as the immediate blocker: stable Clippy rejected three newly introduced patterns before tests or Meson validation ran.
- Keep the fix behavioral and local: use eager `then_some` and reduce picker function argument counts through context structures rather than lint suppression.
- CodeQL and enabled GitHub security scanning are clean. No public issue, label, closure, release, or repository-setting action was taken.

## 2026-07-14 Acceptance-Gap Follow-up

- Complete all four audited acceptance gaps before requesting closure: bound attachment-cache lifetime/size, route screenshot paste across the conversation surface, share a widget-independent emoji picker contract, and back GNOME search with a lightweight active-workspace index plus live D-Bus validation.
- Keep the GNOME provider single-workspace by design until Conduit supports real workspace switching; an explicit active marker prevents stale cached workspaces from producing unopenable results.
- Require remote stable Clippy, CI, and CodeQL before closing ISSUE:2, ISSUE:3, ISSUE:5, or ISSUE:7.
- No public issue, closure, comment, label, or push action was taken in this follow-up.

## 2026-07-21 Maintainer Pass

- Hold PR:8. Its diff and provenance are clean, but the Release Please bootstrap state fails the repository's own metadata test, its changelog misattributes ISSUE:7, its CI is awaiting approval, and merging would start the first real package publication run.
- Resolve ISSUE:14's native-media package policy and complete the manual first-release checklist before merging PR:8.
- Sequence the architecture backlog as ISSUE:11 then ISSUE:12, performing ISSUE:13 extractions inside those vertical slices. Keep ISSUE:9 in workspace-pipeline Phase 4 and treat ISSUE:10 as a separately measurable P0 optimization.
- Do not treat green CodeQL as equivalent to complete PR validation when the CI workflow has zero jobs.
- No issue, pull request, workflow approval, label, release, repository-setting change, or public comment was made.

## 2026-07-21 First-release Stabilization

- Conduit is intentionally a single-Slack-workspace application. This product boundary supersedes earlier notes that described multi-workspace support as a future possibility.
- Keep the workspace visible but insensitive during its initial live synchronization, even when cached data is available. Once the first sync completes, later reconnects remain interactive.
- Resolve emoji shortcodes only in semantically emoji-capable content such as Slack messages and profile status. Profile names, labels, dates, contact fields, and other structured metadata remain literal text, and localized profile expirations include their timezone exactly once.
- General Debian, RPM, and Flatpak releases disable native media and screen sharing until a production Slack/Chime join path exists; CI retains the opt-in feature matrix and users retain the exact external Slack fallback.
- Keep PR:8 on hold until these local changes are committed and remotely validated, its generated changelog attribution is corrected, and the first-release manual/package checks are complete.
- No issue, pull request, workflow approval, label, release, repository-setting change, public comment, or push was made.

## 2026-07-21 Approved Stabilization Push

- Shipped the stabilization work as four focused commits: initial-sync UX (`e3f1d08`), literal profile metadata (`1e6828c`), release packaging with `Refs #14` (`af7ed57`), and the single-workspace product contract (`a242401`).
- Remote `main` CI, the complete optional native-media matrix, both Meson configurations, Release Please, and all CodeQL languages pass on `a242401`.
- Corrected PR:8's generated ISSUE:7 attribution in both its changelog and public body. Its final head `517a45e` is clean, mergeable, and fully green.
- Keep PR:8 open and unmerged until the manual first-release checklist is complete. Merging remains the action that creates the first real Debian, RPM, and Flatpak package run.
- Keep ISSUE:14 open until the real package jobs validate the release definitions; no issue comment, label, closure, release, or merge was made.

## 2026-07-21 First-release Publication

- Merged PR:8 only after its corrected head and closure graph were fully green; the squash merge deliberately left ISSUE:14 open.
- Keep release recovery explicit and draft-tag-guarded. Normal pushes update Release Please without rebuilding an existing draft, while recovery must verify an existing stable-version draft before packaging.
- Fedora container release jobs must install Git before checkout and trust the checked-out `GITHUB_WORKSPACE` before creating source archives.
- Published `v0.1.0` from `8c16452` only after Debian, RPM, and Flatpak builds and independent installation validators passed; the public assets also match `SHA256SUMS`.
- Keep ISSUE:14 open because package behavior is now proven, but its acceptance criteria still require before/after dependency counts and clean-build timing evidence.

## 2026-07-25 CI Reliability

- Pin Rust 1.97.1, rustfmt, and Clippy in `rust-toolchain.toml`, CI, and release packaging.
- Preserve strict Clippy as a required gate. Observed failures were code that had not passed the
  exact CI lint; pinning separately removes future toolchain drift from that diagnosis.
- Add a repository regression check that fails when the three toolchain declarations diverge.
- Start automatic Release Please work only after successful main CI, so an invalid direct push
  cannot update and dispatch a second failing release-PR validation run.
- Make no packaging or CodeQL change: their historical failures do not show a current recurring
  defect.

## 2026-07-29 Maintainer Pass

- Defer PR:18 even though provenance, diff, mergeability, CI, and CodeQL are clean. Add the two omitted user-facing fixes to release notes and complete the manual 0.3.0 checklist before merging.
- Remove inactive `quinn-proto` and the Quinn stack before release. Slack accepts HTTP/3, but Reqwest 0.13 exposes it as an experimental forced transport without the automatic fallback Conduit needs.
- Keep ISSUE:9-14 open. Finish coordinator authority through ISSUE:11 before dependent ISSUE:12 presentation work, and perform ISSUE:13 extractions only inside those ownership migrations.
- Treat ISSUE:10 as a separate measured optimization and ISSUE:9 as the planned Phase 4 asset slice.
- No issue, pull request, comment, label, closure, merge, release, or push action was taken.

## 2026-07-29 HTTP Transport Cleanup

- Keep HTTP/3 disabled until Reqwest offers stable negotiation and safe fallback for blocked UDP and proxy environments.
- Replace Reqwest's provider-selecting `rustls` feature with `rustls-no-provider`, explicitly retain AWS-LC through Rustls, and centralize idempotent provider setup for every HTTP client constructor.
- Enable stable HTTP/2 explicitly. `default-features = false` had unintentionally limited Conduit's Reqwest traffic to HTTP/1.1.
- Remove Quinn rather than carrying or patching an unused transport stack.
- Keep PR:18 deferred. Its regenerated body still omits two user-facing fixes, lacks a completed manual pre-tag checklist, and now says it closes ISSUE:14 even though only the advisory portion is complete.

## 2026-07-29 Release 0.3.0 Preparation

- Measure ISSUE:14 with `1e6828c` and `af7ed57`. Their Rust source is identical, while their Cargo files isolate the three-dependency removal requested by the issue.
- Report the overlapping elapsed-time ranges without claiming a speedup. The supported improvement is a smaller graph, 9.53% lower median compiler user CPU, and 29 fewer Cargo `Compiling` entries.
- Correct PR:18 directly after all remaining main-branch content is final. This follows the proven PR:8 approach and avoids another generated closing reference.
- Keep PR:18 unmerged until the maintainer confirms the real-workspace, installed-desktop, sandbox, and privacy checks that CI cannot perform.

## 2026-07-29 Message Send Responsiveness

- Slack HTTP, Socket Mode, startup authentication, and initial synchronization already run outside GTK on the Tokio runtime. Do not create a second network architecture for this symptom.
- Remove local GTK work from the Enter-to-WebView path: do not synchronously flush GSettings, clone base64 asset caches, deep-copy workspace render catalogs, or rebuild message history for one realtime insertion.
- Publish Slack's accepted message to GTK before awaiting recoverable SQLite and thread-catalog persistence.
- Keep deferred draft deletion durable by marking it pending until GSettings confirms the write and forcing pending state through the close flush.
- Defer optimistic message rows until Conduit has a server-reconcilable `client_msg_id` design covering API responses, Socket Mode races, retries, and visible error state.

## 2026-08-03 Architecture Backlog Review

- Keep all five open architecture issues. No live implementation PR covers ISSUE:9-13; PR:19 is release metadata only.
- Continue the existing Conductor sequence instead of opening competing tracks: finish ISSUE:12 incremental presentation, implement ISSUE:9 at the asset seam, then complete ISSUE:11 and ISSUE:13 ownership cleanup. Resume ISSUE:10 after its live picker checkpoint.
- Fixed ISSUE:12's startup scheduler integration first because constant cancellation identity `0` deterministically rejected follow-up refresh and user-directory jobs.
- Established a pure keyed `SidebarProjection` before changing GTK widgets. Large-workspace tests require one row update or insertion to remain local.
- No public GitHub action was taken.

## 2026-08-31 Security Remediation

- Decided to remediate the high-severity CodeQL cleartext logging alerts in `src/auth.rs` and `src/runtime.rs` immediately by eliminating dynamic, tainted values from stderr/panic sinks.
- In `src/auth.rs`, replaced dynamic formatting of the OAuth callback `callback.error` parameter and token exchange properties (`team_id`, `user_id`, `scope`) with static log messages (`"Slack returned authorize error"`, `"token exchange succeeded"`). Returning the original error message in the return `Result` remains safe since the return value does not flow to a logging/stderr sink.
- In `src/runtime.rs`, replaced trace assertion failure formatting containing `{secret}` or `{output}` with static string failure messages (`"trace leaked confidential content"`, `"trace omitted expected stable trace category"`, `"attention trace leaked private input"`). This maintains test assertion logic while preventing the test panic from acting as a static-analysis logging leak.

## 2026-09-12 Emoji Reaction Alias Normalization

- Fixed duplicate reaction pills (`+1` vs `thumbsup`, custom emoji aliases like `:ohyou:` vs `:awesome:`) occurring when reacting via quick actions or picker.
- Resolved root cause: Conduit optimistic updates applied non-canonical alias names locally while Slack API server normalized aliases before emitting WebSocket `reaction_added` events, causing Conduit to store and render both as separate reactions.
- Added `EmojiCatalog::canonical_name` to follow custom emoji alias chains and map standard Slack emoji aliases (`thumbsup` -> `+1`, `thumbsdown` -> `-1`, preserving skin tone suffixes).
- Canonicalized reaction names at user action entry points (`conduit://reaction` handler, quick reaction bar), and ensured `SlackMessage::user_reacted` and `apply_reaction_to_message` recognize standard alias equivalence.

## 2026-12-30 Contributor PR Triage & PR 65 Merge

- Reviewed contributor PRs (#64-#69) by @L0GYKAL.
- Approved and merged PR 65 (`fix/oauth-user-scopes`): `channels:join` is a bot-only scope rejected by Slack API when requesting user OAuth tokens. Removing it fixes authentication while preserving channel operations via `conversations.join`.
- Deferred PRs 64 and 66-69 after a first pass. That pass described them wrongly (PRs 64 and 67 as SQLCipher, PRs 66, 68 and 69 as Ollama summarization); the correct mapping and per-PR findings are in the next entry.
- Keep maintainer tracking updated and clean inbox notifications.

## 2026-12-30 Contributor PR Review (second pass)

- Corrected mapping: PR:64 SQLCipher history (ISSUE:58), PR:66 OpenAI-compatible thread Q&A (ISSUE:60), PR:67 urgent and personal request highlighting (ISSUE:61), PR:68 idle cache reclaim and automatic low-memory mode (ISSUE:62), PR:69 copy on selection (ISSUE:63).
- All five are drafts, so none was merged. Full-diff review found nothing malicious and no workflow, build-script or OAuth scope changes.
- Policy change: external PRs are merged after review instead of being reimplemented (see `standing-rules.md`). PR:65 was the first.
- PR:68: closest to mergeable. The merge result passes 1668 tests and 152 graphical tests locally. The idle reclaim is sound. Open point: automatic low-memory mode at 8 GiB or less moves the Cairo renderer into the default path of every 8 GB machine, against the AGENTS.md rule that nothing in the default path depends on `--low-memory`. Also wanted: named constants for the compact limits, a debounce on repeated memory warnings, and the AGENTS.md Memory section.
- PR:69: request changes. `src/window/selection.rs` passes surface-relative event coordinates to `window.pick`, so client-side decoration shadows and popovers offset the pick (from GTK4 semantics, not reproduced). The test bypasses the controller.
- PR:66: request changes, and a scope question (`context.md` prefers stability over feature expansion). The thread is sent newest-first without timestamps, pagination (`next_cursor`) is ignored, plain `http://` is accepted for any host, and "Ask AI" has no off switch.
- PR:67: blocked on PR:66. It is stacked on it and carries the same LLM client (`src/local_ai.rs`); the ranking weights let bot posts evict direct mentions, muted channels are not excluded, and its `perf_guard_benchmark_*` test is not count-based.
- PR:64: request changes. CI fails because of the PR (`openssl/crypto.h` missing: `libssl-dev` is absent from `ci.yml`, and `libssl-dev` / `openssl-devel` from the deb and Fedora jobs in `release.yml`). `bundled-sqlcipher` replaces `bundled` for every user, not only for those who opt in. Key handling is sound (32 bytes from `OsRng`, fails closed, no migration of the plaintext store).
- PR:68 decision: drop the `/proc/meminfo` auto-detect. Low-memory mode becomes a preference, off by default, that command line options can force on or off for one launch. Feedback posted on the PR for the author to implement.
- PR:66 and PR:67 decision: an LLM client is in scope as an opt-in feature. Review feedback not posted yet.
- PR:64 decision: SQLCipher ships in every build, opt-in at runtime. SQLite3 Multiple Ciphers was compared and rejected: no feature in `rusqlite`, a single maintainer, an advisory of its own in 2026, and no smaller lag behind upstream SQLite than SQLCipher. The lag that mattered was the `rusqlite` pin (0.40 builds SQLCipher 4.14.0 on SQLite 3.51.3), so `main` moved to `rusqlite` 0.44 first (PR:70: SQLite 3.55.0, minimum Rust 1.89) and the author was asked to rebase and fix CI, the corruption path that reports `HistoryLocked`, and repeated keyring prompts.
- Keep `rusqlite` current: its bundled SQLite and SQLCipher versions are what Conduit ships.
- Public actions, each approved by the maintainer: review comments on PR:68 and PR:64, PR:70 opened and squash-merged.
