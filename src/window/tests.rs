use super::*;

#[test]
fn font_family_is_extracted_from_pango_descriptions() {
    assert_eq!(
        font_family_from_description("Monospace 10").as_deref(),
        Some("Monospace")
    );
    assert_eq!(
        font_family_from_description("JetBrains Mono Bold 11").as_deref(),
        Some("JetBrains Mono")
    );
    assert_eq!(font_family_from_description("").as_deref(), None);
}

#[test]
fn executable_message_controls_require_fresh_callback_and_publisher_metadata() {
    let mut message: SlackMessage = serde_json::from_value(serde_json::json!({
        "ts": "1710000000.000100",
        "user": "U_BOT",
        "bot_id": "B_APP",
        "app_id": "A_APP",
        "blocks": [{
            "type": "actions",
            "block_id": "request-actions",
            "elements": [{
                "type": "button",
                "action_id": "approve",
                "value": "opaque",
                "text": {"type": "plain_text", "text": "Approve"}
            }]
        }]
    }))
    .expect("synthetic app message should deserialize");
    message.refresh_canonical_content();

    assert_eq!(message_action_control_keys(&message, true).len(), 1);
    assert!(message_action_control_keys(&message, false).is_empty());
    let cached: SlackMessage =
        serde_json::from_str(&serde_json::to_string(&message).expect("message should serialize"))
            .expect("cached message should deserialize");
    assert!(message_action_control_keys(&cached, true).is_empty());

    message.author = crate::rich_message::MessageAuthor::Unknown {
        display_name: "App".to_string(),
    };
    assert!(message_action_control_keys(&message, true).is_empty());
}

#[test]
fn composer_completion_description_announces_person_and_position() {
    let entry = ComposerCompletionEntry::Mention(MentionCandidate {
        user_id: "U1".to_string(),
        display_name: "Ada".to_string(),
        full_name: Some("Ada Lovelace".to_string()),
        username: Some("ada.dev".to_string()),
        search_aliases: Vec::new(),
        is_bot: false,
    });

    assert_eq!(
        composer_completion_description(&entry, 1, 4),
        "Person suggestion 2 of 4: Ada, Ada Lovelace, @ada.dev"
    );
}

#[test]
fn composer_completion_description_announces_group_mentions() {
    let entry = ComposerCompletionEntry::Mention(MentionCandidate {
        user_id: "S1".to_string(),
        display_name: "devs".to_string(),
        full_name: Some("Developers".to_string()),
        username: None,
        search_aliases: Vec::new(),
        is_bot: false,
    });

    assert_eq!(
        composer_completion_description(&entry, 0, 2),
        "Group suggestion 1 of 2: devs, Developers"
    );
}

fn visit(history: &mut NavigationHistory<u32>, current: u32, target: u32) {
    history.visit(current, &target);
}

#[test]
fn navigation_history_keeps_distinct_bounded_visits() {
    let mut history = NavigationHistory::default();
    visit(&mut history, 1, 0);
    visit(&mut history, 1, 0);
    assert_eq!(history.back, vec![1]);
    visit(&mut history, 5, 5);
    assert_eq!(history.back, vec![1]);

    for index in 2..=(MAX_NAVIGATION_HISTORY as u32 + 2) {
        visit(&mut history, index, 0);
    }
    assert_eq!(history.back.len(), MAX_NAVIGATION_HISTORY);
    assert_eq!(
        history.back.last(),
        Some(&(MAX_NAVIGATION_HISTORY as u32 + 2))
    );
}

#[test]
fn navigation_history_goes_back_and_forward_and_drops_forward_on_new_visit() {
    let mut history = NavigationHistory::default();
    // Visited A(1) B(2) C(3), now on D(4).
    visit(&mut history, 1, 2);
    visit(&mut history, 2, 3);
    visit(&mut history, 3, 4);
    assert_eq!(
        history.back_entries().copied().collect::<Vec<_>>(),
        [3, 2, 1]
    );

    assert_eq!(history.go_back(Some(4), 1), Some(3));
    assert_eq!(history.go_forward(Some(3), 1), Some(4));
    assert_eq!(history.go_forward(Some(4), 1), None);

    // Three steps back equals three single steps.
    let seeded = || NavigationHistory {
        back: vec![1, 2, 3],
        ..NavigationHistory::default()
    };
    let (mut stepped, mut jumped) = (seeded(), seeded());
    assert_eq!(jumped.go_back(Some(4), 3), Some(1));
    let mut current = 4;
    for _ in 0..3 {
        current = stepped.go_back(Some(current), 1).unwrap();
    }
    assert_eq!(current, 1);
    assert_eq!(jumped.back, stepped.back);
    assert_eq!(jumped.forward, stepped.forward);
    assert_eq!(jumped.go_back(Some(1), 1), None);
    assert_eq!(jumped.go_back(Some(1), 9), None);

    // Forward walks the same way, then a new visit replaces it.
    assert_eq!(jumped.go_forward(Some(1), 2), Some(3));
    assert_eq!(jumped.back, vec![1, 2]);
    assert_eq!(jumped.forward, vec![4]);
    visit(&mut jumped, 3, 9);
    assert!(jumped.forward.is_empty());
    assert_eq!(jumped.back, vec![1, 2, 3]);
}

#[test]
fn channel_names_follow_slack_creation_rules() {
    assert!(valid_channel_name("project_alpha-2"));
    assert!(valid_channel_name("  general  "));
    assert!(!valid_channel_name(""));
    assert!(!valid_channel_name("Project Alpha"));
    assert!(!valid_channel_name("127.0.0.1"));
    assert!(!valid_channel_name(&"a".repeat(81)));
}

#[test]
fn lifecycle_presentation_owns_connection_surface_and_status() {
    let cases = [
        (
            WorkspaceLifecycle::Disconnected,
            WorkspaceLifecycleSurface::Connect,
            "Choose a workspace to continue",
            false,
            false,
        ),
        (
            WorkspaceLifecycle::Connecting,
            WorkspaceLifecycleSurface::Loading,
            "Connecting to Slack…",
            false,
            false,
        ),
        (
            WorkspaceLifecycle::Syncing,
            WorkspaceLifecycleSurface::Loading,
            "Syncing workspace…",
            false,
            false,
        ),
        (
            WorkspaceLifecycle::Ready,
            WorkspaceLifecycleSurface::Workspace,
            "",
            false,
            true,
        ),
        (
            WorkspaceLifecycle::Degraded,
            WorkspaceLifecycleSurface::Workspace,
            "Connection interrupted. Retrying…",
            true,
            true,
        ),
        (
            WorkspaceLifecycle::AuthenticationRequired,
            WorkspaceLifecycleSurface::Connect,
            "Slack authentication failed. Sign in again.",
            false,
            false,
        ),
        (
            WorkspaceLifecycle::StartupFailed,
            WorkspaceLifecycleSurface::Connect,
            "Conduit could not start.",
            false,
            false,
        ),
    ];

    for (lifecycle, surface, status, initial_sync_complete, workspace_interactive) in cases {
        assert_eq!(
            workspace_lifecycle_presentation(lifecycle, true, initial_sync_complete),
            WorkspaceLifecyclePresentation {
                surface,
                status,
                workspace_interactive,
            }
        );
    }

    assert_eq!(
        workspace_lifecycle_presentation(WorkspaceLifecycle::Degraded, false, false).surface,
        WorkspaceLifecycleSurface::Connect
    );
}

#[test]
fn initial_sync_uses_movable_loading_surface_but_recovery_keeps_workspace() {
    let initial_sync = workspace_lifecycle_presentation(WorkspaceLifecycle::Syncing, true, false);
    assert_eq!(initial_sync.surface, WorkspaceLifecycleSurface::Loading);
    assert!(!initial_sync.workspace_interactive);

    let ready = workspace_lifecycle_presentation(WorkspaceLifecycle::Ready, true, false);
    assert!(ready.workspace_interactive);

    let recovery = workspace_lifecycle_presentation(WorkspaceLifecycle::Syncing, true, true);
    assert!(recovery.workspace_interactive);
    let degraded = workspace_lifecycle_presentation(WorkspaceLifecycle::Degraded, true, true);
    assert!(degraded.workspace_interactive);

    let initial_failure =
        workspace_lifecycle_presentation(WorkspaceLifecycle::Degraded, true, false);
    assert_eq!(initial_failure.surface, WorkspaceLifecycleSurface::Loading);
    assert!(!initial_failure.workspace_interactive);
}

#[test]
fn initial_sync_completion_is_latched_only_for_the_active_session() {
    assert!(!initial_sync_completion(false, WorkspaceLifecycle::Syncing));
    assert!(initial_sync_completion(false, WorkspaceLifecycle::Ready));
    assert!(initial_sync_completion(true, WorkspaceLifecycle::Syncing));
    assert!(initial_sync_completion(true, WorkspaceLifecycle::Degraded));
    assert!(!initial_sync_completion(
        true,
        WorkspaceLifecycle::AuthenticationRequired
    ));
    assert!(!initial_sync_completion(
        true,
        WorkspaceLifecycle::Disconnected
    ));
}

#[test]
fn repeated_ui_invalidations_require_only_one_scheduled_flush() {
    let mut pending = UiInvalidations::default();
    let schedules = (0..100)
        .filter(|_| pending.insert(UiInvalidations::MAIN | UiInvalidations::THREAD))
        .count();

    assert_eq!(schedules, 1);
    assert!(pending.contains(UiInvalidations::MAIN));
    assert!(pending.contains(UiInvalidations::THREAD));
}

#[test]
fn perf_guard_full_sidebar_renders_only_come_from_the_frame_flush() {
    // A full sidebar render rebuilds every conversation row (40-95 ms with
    // ~1500 conversations). Callers queue `UiInvalidations::SIDEBAR` so a
    // burst of changes costs one render per frame.
    let source = include_str!("../window.rs");
    assert_eq!(
        source.matches("self.render_conversations()").count(),
        1,
        "only flush_ui_invalidations may render the sidebar directly; queue \
         UiInvalidations::SIDEBAR instead"
    );
}

#[test]
fn perf_guard_external_opens_never_wait_on_a_launcher_process() {
    // `open::that` blocks until the launcher process exits (hundreds of
    // milliseconds with xdg-open). Links, permalinks and downloads go through
    // the asynchronous GtkUriLauncher / GtkFileLauncher instead.
    let source = include_str!("../window.rs");
    assert!(!source.contains(concat!("open::", "that(")));
    assert_eq!(source.matches("gtk::UriLauncher::new(").count(), 1);
    assert_eq!(source.matches("gtk::FileLauncher::new(").count(), 1);
}

#[test]
fn external_launch_distinguishes_failures_from_a_dismissed_chooser() {
    assert_eq!(ExternalLaunch::from(Ok(())), ExternalLaunch::Opened);
    let failure = glib::Error::new(gio::IOErrorEnum::NotFound, "no handler");
    assert_eq!(
        ExternalLaunch::from(Err(failure)),
        ExternalLaunch::Failed("no handler".to_string())
    );
    let dismissed = glib::Error::new(gtk::DialogError::Dismissed, "dismissed");
    assert_eq!(
        ExternalLaunch::from(Err(dismissed)),
        ExternalLaunch::Dismissed
    );
    let cancelled = glib::Error::new(gio::IOErrorEnum::Cancelled, "cancelled");
    assert_eq!(
        ExternalLaunch::from(Err(cancelled)),
        ExternalLaunch::Dismissed
    );
}

#[test]
fn perf_guard_pasted_screenshots_encode_off_the_gtk_thread() {
    // PNG-encoding a large screenshot takes tens of milliseconds. The
    // encode and write run inside `gio::spawn_blocking`; only
    // `write_screenshot_png` (called from the worker) may encode.
    let source = include_str!("../window.rs");
    assert!(!source.contains(concat!(".save_to_", "png(")));
    assert_eq!(
        source.matches(concat!(".save_to_", "png_bytes(")).count(),
        1
    );
    assert!(source.contains("gio::spawn_blocking({"));
    assert_eq!(source.matches("write_screenshot_png(&texture").count(), 1);
}

/// The full source of the `ConduitWindow` method `name`, parsed by balanced
/// brace depth from its opening `{` so nested `fn` helpers never truncate it.
fn window_method_source(name: &str) -> &'static str {
    let source = include_str!("../window.rs");
    let pattern = format!("\n    fn {name}(");
    let sig_start = source
        .find(&pattern)
        .unwrap_or_else(|| panic!("window method {name} not found"))
        + 1;
    let body_open_rel = source[sig_start..]
        .find("{\n")
        .unwrap_or_else(|| panic!("opening brace for {name} not found"));
    let bytes = source.as_bytes();
    let mut i = sig_start + body_open_rel;
    let mut depth = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            }
            b'\'' if i + 2 < bytes.len() && bytes[i + 2] == b'\'' => {
                i += 3;
            }
            b'\'' if i + 3 < bytes.len() && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' => {
                i += 4;
            }
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return &source[sig_start..i];
                }
            }
            _ => i += 1,
        }
    }
    panic!("unclosed method body for {name}");
}

#[test]
fn perf_guard_workspace_patches_only_queue_derived_view_renders() {
    // Each socket event is its own workspace patch. Rebuilding the Threads
    // list, re-rendering Search or Saved, moving unread separators, updating
    // sidebar rows, or recounting badges per patch made a burst of K events
    // cost K updates; the handlers queue invalidations so the frame flush
    // renders each surface once.
    for method in [
        "apply_workspace_patch",
        "apply_workspace_timeline_projection",
        "sync_changed_conversations",
        "sync_workspace_user_projection",
        "sync_conversations_from_catalog",
    ] {
        let body = window_method_source(method);
        for direct in [
            "self.render_conversations()",
            "self.populate_threads()",
            "self.rerender_current_main_messages()",
            "self.refresh_unread_separators()",
            "self.recheck_visible_reads(",
            "self.render_changed_conversations(",
            "self.refresh_activity_badge()",
            "self.refresh_threads_badge()",
        ] {
            assert!(
                !body.contains(direct),
                "{method} calls {direct} directly; queue a UiInvalidations flag"
            );
        }
    }
    let source = include_str!("../window.rs");
    assert_eq!(
        source.matches("self.render_changed_conversations(").count(),
        1,
        "only flush_ui_invalidations may render incremental sidebar rows directly"
    );
}

#[test]
fn perf_guard_mailbox_patch_drain_fast_path_burst_coalescing_and_causal_barriers() {
    use crate::runtime::{OperationContext, RuntimeEventMeta, SessionId};
    use crate::runtime_mailbox::runtime_event_channel;
    use crate::workspace_pipeline::{MessageChange, TimelineTarget, WorkspaceChange};

    let session_a = SessionId(1);
    let session_b = SessionId(2);
    let patch_meta = |session| RuntimeEventMeta {
        session,
        request: None,
        context: OperationContext::new(RuntimeOperation::Conversations, RuntimeTarget::Workspace),
    };
    let rev = |n: u64| {
        let mut r = WorkspaceRevision::INITIAL;
        for _ in 0..n {
            r = r.successor();
        }
        r
    };
    let msg_patch = |n: u64, ts: &str, text: &str| {
        WorkspacePatch::new(
            rev(n),
            vec![WorkspaceChange::TimelineChanged {
                target: TimelineTarget::Channel("C1".to_string()),
                changes: vec![MessageChange::Upsert(Box::new(SlackMessage {
                    ts: ts.to_string(),
                    text: Some(text.to_string()),
                    ..SlackMessage::default()
                }))],
            }],
        )
        .expect("non-empty test patch")
    };

    let (sender, mut receiver) = runtime_event_channel();
    let mut patch_batch = Vec::new();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("current-thread runtime");

    // 1. Single-patch fast path: zero extra allocation or coalescing wrapper.
    sender
        .send(RuntimeEvent {
            meta: patch_meta(session_a),
            kind: RuntimeEventKind::WorkspacePatch(msg_patch(1, "1.0", "single")),
        })
        .expect("send single patch");
    let first = rt
        .block_on(receiver.recv())
        .expect("receive single patch immediately");
    let drained = coalesce_runtime_event(
        first,
        true,
        WorkspaceRevision::INITIAL,
        &mut receiver,
        &mut patch_batch,
    );
    assert!(matches!(drained, DrainedRuntimeEvent::Single(_)));
    assert_eq!(patch_batch.capacity(), 0);

    // 2. 32-patch burst on the same channel: drained in one batch and merged
    // into 1 WorkspacePatch application and 1 TimelineProjectionApplication.
    let session_state = crate::workspace_state::WorkspaceSessionState::default();
    session_state.view.borrow_mut().select_conversation("C1");
    for i in 2..=33u64 {
        let ts = format!("{}.0", (i % 8) + 1);
        sender
            .send(RuntimeEvent {
                meta: patch_meta(session_a),
                kind: RuntimeEventKind::WorkspacePatch(msg_patch(i, &ts, &format!("v{i}"))),
            })
            .expect("send burst patch");
    }
    let burst_head = rt.block_on(receiver.recv()).expect("receive burst head");
    let coalesced = coalesce_runtime_event(
        burst_head,
        true,
        WorkspaceRevision::INITIAL,
        &mut receiver,
        &mut patch_batch,
    );
    match coalesced {
        DrainedRuntimeEvent::CoalescedWorkspacePatch {
            merged,
            patch_count,
            ..
        } => {
            assert_eq!(patch_count, 32);
            let merged = merged.expect("32 newer patches merge into one");
            assert_eq!(merged.revision(), rev(33));
            assert_eq!(merged.changes().len(), 1);
            let app = session_state
                .apply_workspace_patch(&merged)
                .expect("merged patch applies once");
            assert_eq!(app.timeline_changes().len(), 1);
        }
        DrainedRuntimeEvent::Single(_) => panic!("expected coalesced workspace patch burst"),
    }
    assert_eq!(sender.snapshot().depth, 0);
    assert_eq!(sender.snapshot().admitted, sender.snapshot().dequeued);

    // 3. Causal barrier + session boundary: [P34..P36, Status, P37..P38, P_session_b].
    for i in 34..=36u64 {
        sender
            .send(RuntimeEvent {
                meta: patch_meta(session_a),
                kind: RuntimeEventKind::WorkspacePatch(msg_patch(i, &format!("{i}.0"), "pre")),
            })
            .expect("send pre-barrier patch");
    }
    sender
        .send(RuntimeEvent {
            meta: patch_meta(session_a),
            kind: RuntimeEventKind::Status("barrier".to_string()),
        })
        .expect("send non-patch causal barrier");
    for i in 37..=38u64 {
        sender
            .send(RuntimeEvent {
                meta: patch_meta(session_a),
                kind: RuntimeEventKind::WorkspacePatch(msg_patch(i, &format!("{i}.0"), "post")),
            })
            .expect("send post-barrier patch");
    }
    sender
        .send(RuntimeEvent {
            meta: patch_meta(session_b),
            kind: RuntimeEventKind::WorkspacePatch(msg_patch(1, "99.0", "next-session")),
        })
        .expect("send next-session patch");

    // Segment before Status barrier (P34..P36 -> 3 patches).
    let pre_head = rt.block_on(receiver.recv()).expect("pre-barrier head");
    match coalesce_runtime_event(
        pre_head,
        true,
        session_state.workspace_patch_revision(),
        &mut receiver,
        &mut patch_batch,
    ) {
        DrainedRuntimeEvent::CoalescedWorkspacePatch {
            merged: Some(merged),
            patch_count: 3,
            ..
        } => {
            assert_eq!(merged.revision(), rev(36));
            session_state.apply_workspace_patch(&merged);
        }
        _ => panic!("expected 3 pre-barrier patches coalesced"),
    }

    // Non-patch Status barrier arrives next in exact causal order.
    let barrier = rt.block_on(receiver.recv()).expect("barrier event");
    assert!(matches!(
        coalesce_runtime_event(
            barrier,
            true,
            session_state.workspace_patch_revision(),
            &mut receiver,
            &mut patch_batch,
        ),
        DrainedRuntimeEvent::Single(RuntimeEvent {
            kind: RuntimeEventKind::Status(status),
            ..
        }) if status == "barrier"
    ));

    // Segment after Status barrier stops before session_b (P37..P38 -> 2 patches).
    let post_head = rt.block_on(receiver.recv()).expect("post-barrier head");
    match coalesce_runtime_event(
        post_head,
        true,
        session_state.workspace_patch_revision(),
        &mut receiver,
        &mut patch_batch,
    ) {
        DrainedRuntimeEvent::CoalescedWorkspacePatch {
            merged: Some(merged),
            patch_count: 2,
            ..
        } => {
            assert_eq!(merged.revision(), rev(38));
            session_state.apply_workspace_patch(&merged);
        }
        _ => panic!("expected 2 post-barrier patches coalesced before session_b"),
    }

    // Remaining event belongs to session_b.
    let next_session_event = rt.block_on(receiver.recv()).expect("session_b event");
    assert_eq!(next_session_event.meta.session, session_b);
    assert_eq!(sender.snapshot().depth, 0);

    // 4. Request boundary symmetry: neither a head WorkspacePatch carrying
    // `request: Some(...)` nor a queued `request: Some(...)` patch merges
    // across a request boundary.
    let request_meta = |id| RuntimeEventMeta {
        session: session_a,
        request: Some(crate::runtime::RequestId(id)),
        context: OperationContext::new(RuntimeOperation::Conversations, RuntimeTarget::Workspace),
    };
    sender
        .send(RuntimeEvent {
            meta: request_meta(7),
            kind: RuntimeEventKind::WorkspacePatch(msg_patch(39, "39.0", "req-head")),
        })
        .expect("send request-tagged head patch");
    sender
        .send(RuntimeEvent {
            meta: patch_meta(session_a),
            kind: RuntimeEventKind::WorkspacePatch(msg_patch(40, "40.0", "plain-1")),
        })
        .expect("send plain patch 1");
    sender
        .send(RuntimeEvent {
            meta: patch_meta(session_a),
            kind: RuntimeEventKind::WorkspacePatch(msg_patch(41, "41.0", "plain-2")),
        })
        .expect("send plain patch 2");
    sender
        .send(RuntimeEvent {
            meta: request_meta(8),
            kind: RuntimeEventKind::WorkspacePatch(msg_patch(42, "42.0", "req-tail")),
        })
        .expect("send request-tagged tail patch");

    let req_head = rt.block_on(receiver.recv()).expect("request head patch");
    assert!(matches!(
        coalesce_runtime_event(
            req_head,
            true,
            session_state.workspace_patch_revision(),
            &mut receiver,
            &mut patch_batch,
        ),
        DrainedRuntimeEvent::Single(RuntimeEvent {
            meta: RuntimeEventMeta {
                request: Some(crate::runtime::RequestId(7)),
                ..
            },
            ..
        })
    ));

    let plain_head = rt.block_on(receiver.recv()).expect("plain head patch");
    match coalesce_runtime_event(plain_head, true, rev(39), &mut receiver, &mut patch_batch) {
        DrainedRuntimeEvent::CoalescedWorkspacePatch {
            merged: Some(merged),
            patch_count: 2,
            ..
        } => assert_eq!(merged.revision(), rev(41)),
        _ => panic!("expected plain patches 40..=41 to coalesce before request=Some(8)"),
    }

    let req_tail = rt.block_on(receiver.recv()).expect("request tail patch");
    assert_eq!(req_tail.meta.request, Some(crate::runtime::RequestId(8)));
    assert_eq!(sender.snapshot().depth, 0);
}

#[test]
fn perf_guard_sidebar_rows_and_badges_coalesce_in_frame_invalidations() {
    let mut pending = PendingUiInvalidations::default();
    assert!(pending.is_empty());

    // Incremental row updates and badge invalidations accumulate dirty IDs and flags.
    for _ in 0..20 {
        assert!(pending.queue_sidebar_rows(&["C1".to_string(), "C2".to_string()]));
        assert!(pending.queue(UiInvalidations::ACTIVITY_BADGE | UiInvalidations::THREADS_BADGE));
    }
    assert!(pending.flags().contains(UiInvalidations::SIDEBAR_ROWS));
    assert!(pending.flags().contains(UiInvalidations::ACTIVITY_BADGE));
    assert!(pending.flags().contains(UiInvalidations::THREADS_BADGE));
    assert_eq!(pending.dirty_sidebar_conversation_ids().len(), 2);

    // Queueing a full SIDEBAR invalidation supersedes SIDEBAR_ROWS and clears dirty IDs.
    assert!(pending.queue(UiInvalidations::SIDEBAR));
    assert!(pending.flags().contains(UiInvalidations::SIDEBAR));
    assert!(!pending.flags().contains(UiInvalidations::SIDEBAR_ROWS));
    assert!(pending.dirty_sidebar_conversation_ids().is_empty());

    // Subsequent SIDEBAR_ROWS requests while SIDEBAR is pending are ignored.
    assert!(!pending.queue_sidebar_rows(&["C3".to_string()]));
    assert!(!pending.queue(UiInvalidations::SIDEBAR_ROWS));
    assert!(!pending.flags().contains(UiInvalidations::SIDEBAR_ROWS));
    assert!(pending.dirty_sidebar_conversation_ids().is_empty());

    let (flushed, dirty_ids) = pending.take();
    assert!(flushed.contains(UiInvalidations::SIDEBAR));
    assert!(!flushed.contains(UiInvalidations::SIDEBAR_ROWS));
    assert!(flushed.contains(UiInvalidations::ACTIVITY_BADGE));
    assert!(flushed.contains(UiInvalidations::THREADS_BADGE));
    assert!(dirty_ids.is_empty());
    assert!(pending.is_empty());

    // `reset` drops both queued flags and dirty row IDs.
    assert!(pending.queue_sidebar_rows(&["C9".to_string()]));
    assert!(pending.queue(UiInvalidations::MAIN));
    pending.reset();
    assert!(pending.is_empty());
    assert!(pending.dirty_sidebar_conversation_ids().is_empty());
}

#[test]
fn perf_guard_burst_of_thread_patches_schedules_one_threads_rebuild() {
    let mut pending = UiInvalidations::default();
    let schedules = (0..25)
        .filter(|_| {
            pending.insert(
                UiInvalidations::SIDEBAR
                    | UiInvalidations::MAIN
                    | UiInvalidations::THREAD_READ_MARKS,
            )
        })
        .count();
    assert_eq!(schedules, 1);
    let flushed = pending.take();
    assert!(flushed.contains(UiInvalidations::MAIN));
    assert!(flushed.contains(UiInvalidations::THREAD_READ_MARKS));
    assert!(!flushed.contains(UiInvalidations::MAIN_READ_MARKS));
    assert!(pending.is_empty());
}

#[test]
fn perf_guard_timeline_renders_share_message_lists() {
    // Renders take the shared list (`*_messages_shared`) instead of a deep
    // copy of every message on each main or thread re-render.
    let squashed = include_str!("../window.rs")
        .split_whitespace()
        .collect::<String>();
    for copy in [
        concat!("current_thread_messages()", ".to_vec()"),
        concat!("channel_messages(channel_id)", ".to_vec()"),
        concat!("channel_messages(&channel_id)", ".to_vec()"),
        concat!("channel_messages(location.channel_id())", ".to_vec()"),
    ] {
        assert!(!squashed.contains(copy), "{copy} deep-copies a timeline");
    }
}

#[test]
fn perf_guard_timeline_renders_register_no_message_control_handles() {
    // Fresh per-render handle tokens made every render context differ, so
    // every re-render rebound every timeline row. Handles are registered on
    // click instead.
    let source = include_str!("../window.rs");
    assert!(!source.contains("replace_message_control_handles("));
    assert!(!source.contains("message_control_handles:"));
}

#[test]
fn perf_guard_synchronous_sidebar_render_clears_only_the_pending_sidebar_flag() {
    let mut pending = UiInvalidations::default();
    pending.insert(UiInvalidations::SIDEBAR | UiInvalidations::MAIN);

    pending.remove(UiInvalidations::SIDEBAR);

    assert!(!pending.contains(UiInvalidations::SIDEBAR));
    assert!(pending.contains(UiInvalidations::MAIN));
    pending.remove(UiInvalidations::MAIN);
    assert!(pending.is_empty());
    pending.remove(UiInvalidations::SIDEBAR);
    assert!(pending.is_empty());
}

#[test]
fn coalesced_ui_invalidation_flush_drains_each_surface_once() {
    let mut pending = UiInvalidations::default();
    assert!(pending.insert(UiInvalidations::SIDEBAR));
    assert!(!pending.insert(UiInvalidations::MAIN | UiInvalidations::PICKER));
    assert!(!pending.insert(UiInvalidations::SIDEBAR | UiInvalidations::TITLE));

    let drained = pending.take();
    for surface in [
        UiInvalidations::SIDEBAR,
        UiInvalidations::MAIN,
        UiInvalidations::TITLE,
        UiInvalidations::PICKER,
    ] {
        assert!(drained.contains(surface));
    }
    assert!(!drained.contains(UiInvalidations::THREAD));
    assert_eq!(pending, UiInvalidations::default());
    assert!(pending.insert(UiInvalidations::THREAD));
}

#[test]
fn media_zoom_scales_below_fit_size_without_distorting_aspect_ratio() {
    assert_eq!(media_zoom_size((1600, 900), (800, 600), 1.0), (800, 450));
    assert_eq!(media_zoom_size((1600, 900), (800, 600), 0.5), (400, 225));
    assert_eq!(media_zoom_size((400, 200), (800, 600), 0.25), (100, 50));
}
use crate::runtime::{RuntimeOperation, RuntimeTarget};
use crate::sidebar::ConversationKind;

#[test]
fn image_asset_key_sets_bound_count_and_bytes() {
    let mut keys = BoundedImageAssetKeys::default();
    for index in 0..=IMAGE_ASSET_KEY_SET_MAX_ENTRIES {
        assert_eq!(
            keys.try_insert(format!("asset-{index}")),
            index < IMAGE_ASSET_KEY_SET_MAX_ENTRIES
        );
    }
    assert_eq!(keys.len(), IMAGE_ASSET_KEY_SET_MAX_ENTRIES);

    let mut oversized = BoundedImageAssetKeys::default();
    assert!(!oversized.try_insert("x".repeat(IMAGE_ASSET_SOURCE_MAX_BYTES + 1)));

    let mut evicting = BoundedImageAssetKeys::default();
    for index in 0..=IMAGE_ASSET_KEY_SET_MAX_ENTRIES {
        assert!(evicting.insert_evicting(format!("asset-{index}")));
    }
    assert_eq!(evicting.len(), IMAGE_ASSET_KEY_SET_MAX_ENTRIES);
    assert!(!evicting.contains("asset-0"));
    assert!(evicting.contains(&format!("asset-{}", IMAGE_ASSET_KEY_SET_MAX_ENTRIES)));

    let mut byte_bounded = BoundedImageAssetKeys::default();
    let entries_by_bytes = IMAGE_ASSET_KEY_SET_MAX_BYTES / IMAGE_ASSET_SOURCE_MAX_BYTES;
    for index in 0..=entries_by_bytes {
        let key = format!(
            "{}{:020}",
            "x".repeat(IMAGE_ASSET_SOURCE_MAX_BYTES - 20),
            index
        );
        assert!(byte_bounded.insert_evicting(key));
    }
    assert_eq!(byte_bounded.len(), entries_by_bytes);
}

fn sidebar_row(id: &str, title: &str) -> SidebarRowModel {
    SidebarRowModel {
        id: id.to_string(),
        title: title.to_string(),
        kind: ConversationKind::DirectMessage,
        unread: false,
        mention_count: 0,
        selected: false,
        starred: false,
        starred_member: false,
        private: true,
        muted: false,
        external: false,
        huddle_active: false,
        user_deleted: false,
        search_aliases: Vec::new(),
        status: None,
        avatar_url: None,
        latest_ts: None,
        has_draft: false,
    }
}

#[test]
fn incremental_sidebar_membership_falls_back_at_the_recent_dm_boundary() {
    let mut direct = sidebar_row("D1", "Ada");
    assert!(!sidebar_row_has_stable_incremental_membership(&direct));

    direct.selected = true;
    assert!(sidebar_row_has_stable_incremental_membership(&direct));
    direct.selected = false;
    direct.starred = true;
    assert!(sidebar_row_has_stable_incremental_membership(&direct));

    direct.starred = false;
    direct.starred_member = true;
    direct.kind = ConversationKind::GroupDirectMessage;
    assert!(!sidebar_row_has_stable_incremental_membership(&direct));
    direct.starred = true;
    assert!(sidebar_row_has_stable_incremental_membership(&direct));

    direct.starred = false;
    direct.kind = ConversationKind::PublicChannel;
    assert!(sidebar_row_has_stable_incremental_membership(&direct));
}

fn picker_item(id: &str, title: &str) -> ConversationPickerItem {
    ConversationPickerItem {
        row: sidebar_row(id, title),
        action: ConversationPickerAction::OpenConversation,
    }
}

fn keyed_sidebar_row(id: &str, title: &str, selected: bool) -> KeyedSidebarItem {
    let mut row = sidebar_row(id, title);
    row.selected = selected;
    KeyedSidebarItem {
        key: SidebarItemKey::Conversation {
            section: None,
            id: id.to_string(),
        },
        model: SidebarItemModel::Conversation(row),
    }
}

#[test]
fn sidebar_list_store_replaces_only_updated_projection_items() {
    let store = sidebar_list_store();
    let mut projection = SidebarProjection::default();
    let initial = (0..1_430)
        .map(|index| {
            keyed_sidebar_row(
                &format!("C{index}"),
                &format!("Channel {index}"),
                index == 700,
            )
        })
        .collect::<Vec<_>>();
    let operations = projection.reconcile(initial.clone());
    apply_sidebar_store_operations(&store, projection.items(), &operations);
    let retained_before = store.item(699).unwrap();
    let updated_before = store.item(700).unwrap();

    let mut changed = sidebar_row("C700", "Channel 700");
    changed.selected = true;
    changed.muted = true;
    let operations = projection
        .update_conversation_rows(&[changed])
        .expect("presentation-only update should preserve projection structure");
    apply_sidebar_store_operations(&store, projection.items(), &operations);

    assert_eq!(store.n_items(), 1_430);
    assert_eq!(store.item(699).unwrap(), retained_before);
    assert_ne!(store.item(700).unwrap(), updated_before);
    assert_eq!(sidebar_selected_position(projection.items()), 700);
}

#[test]
fn thread_summary_label_text_pluralizes_responses_and_unread_independently() {
    assert_eq!(
        crate::sidebar::thread_summary_label_text(1, 1),
        "Thread (1 response) (1 unread)"
    );
    assert_eq!(
        crate::sidebar::thread_summary_label_text(1, 0),
        "Thread (1 response) (0 unread)"
    );
    assert_eq!(
        crate::sidebar::thread_summary_label_text(5, 2),
        "Thread (5 responses) (2 unread)"
    );
    assert_eq!(
        crate::sidebar::thread_summary_label_text(0, 0),
        "Thread (0 responses) (0 unread)"
    );
}

#[test]
fn sidebar_list_store_splice_preserves_selection_by_model_identity() {
    let store = sidebar_list_store();
    let mut projection = SidebarProjection::default();
    let initial = vec![
        keyed_sidebar_row("C1", "One", false),
        keyed_sidebar_row("C2", "Two", true),
        keyed_sidebar_row("C3", "Three", false),
    ];
    let operations = projection.reconcile(initial.clone());
    apply_sidebar_store_operations(&store, projection.items(), &operations);
    let selected_before = store.item(1).unwrap();
    let suffix_before = store.item(2).unwrap();

    let next = vec![
        keyed_sidebar_row("C0", "Zero", false),
        keyed_sidebar_row("C1", "One", false),
        keyed_sidebar_row("C2", "Two", true),
        keyed_sidebar_row("C3", "Three", false),
    ];
    let operations = projection.reconcile(next.clone());
    apply_sidebar_store_operations(&store, projection.items(), &operations);

    assert_eq!(store.n_items(), 4);
    assert_eq!(store.item(2).unwrap(), selected_before);
    assert_eq!(store.item(3).unwrap(), suffix_before);
    assert_eq!(sidebar_selected_position(projection.items()), 2);
}

#[test]
fn picker_population_flattens_sections_in_order() {
    let sections = ConversationPickerSections {
        conversations: (0..30)
            .map(|index| picker_item(&format!("C{index}"), &format!("Channel {index}")))
            .collect(),
        channels: vec![picker_item("C_JOIN", "Join me")],
        people: vec![picker_item("U1", "Ada")],
        search_results: None,
    };
    let entries = conversation_picker_population_entries(&sections);
    assert!(matches!(
        entries.first(),
        Some(ConversationPickerListEntry::Header(title)) if title == "Conversations"
    ));
    assert!(entries.iter().any(
        |entry| matches!(entry, ConversationPickerListEntry::Header(title) if title == "Channels you can join")
    ));
    assert!(entries.iter().any(
        |entry| matches!(entry, ConversationPickerListEntry::Header(title) if title == "People")
    ));
    assert_eq!(entries.len(), 3 + 30 + 1 + 1);
}

#[test]
fn picker_population_lists_search_results_without_headers() {
    let sections = ConversationPickerSections {
        search_results: Some(vec![picker_item("C1", "General")]),
        ..Default::default()
    };
    let entries = conversation_picker_population_entries(&sections);
    assert!(entries
        .iter()
        .all(|entry| matches!(entry, ConversationPickerListEntry::Item(_))));
}

#[test]
fn request_coordinator_rejects_superseded_and_previous_session_responses() {
    let mut coordinator = RequestCoordinator::default();
    let first = coordinator.begin_session(&RuntimeCommand::SearchMessages {
        query: "first".to_string(),
    });
    let second = coordinator.issue(&RuntimeCommand::SearchMessages {
        query: "second".to_string(),
    });
    let context = OperationContext::new(RuntimeOperation::Search, RuntimeTarget::Workspace);

    assert!(!coordinator.accepts(&RuntimeEventMeta::new(first, context.clone())));
    assert!(coordinator.accepts(&RuntimeEventMeta::new(second, context.clone())));

    let signed_out = coordinator.begin_session(&RuntimeCommand::SignOut);
    assert!(!coordinator.accepts(&RuntimeEventMeta::new(second, context)));
    assert!(!coordinator.accepts(&RuntimeEventMeta {
        session: second.session,
        request: None,
        context: OperationContext::new(RuntimeOperation::SocketMode, RuntimeTarget::Workspace,),
    }));
    assert!(coordinator.accepts(&RuntimeEventMeta::new(
        signed_out,
        OperationContext::new(RuntimeOperation::SignOut, RuntimeTarget::Workspace),
    )));
}

#[test]
fn request_coordinator_checkpoint_restores_rejected_admission() {
    let mut coordinator = RequestCoordinator::default();
    let accepted = coordinator.begin_session(&RuntimeCommand::SearchMessages {
        query: "accepted".to_string(),
    });
    let context = OperationContext::new(RuntimeOperation::Search, RuntimeTarget::Workspace);

    let before_replacement = coordinator.clone();
    let replacement = coordinator.issue(&RuntimeCommand::SearchMessages {
        query: "rejected".to_string(),
    });
    assert!(!coordinator.accepts(&RuntimeEventMeta::new(accepted, context.clone())));
    assert!(coordinator.accepts(&RuntimeEventMeta::new(replacement, context.clone())));
    coordinator = before_replacement;
    assert!(coordinator.accepts(&RuntimeEventMeta::new(accepted, context.clone())));

    let before_session = coordinator.clone();
    let _rejected_session = coordinator.begin_session(&RuntimeCommand::Disconnect);
    assert!(!coordinator.accepts(&RuntimeEventMeta::new(accepted, context.clone())));
    coordinator = before_session;
    assert!(coordinator.accepts(&RuntimeEventMeta::new(accepted, context)));
}

#[test]
fn request_coordinator_accepts_cached_and_fresh_events_for_current_request() {
    let mut coordinator = RequestCoordinator::default();
    let identity = coordinator.begin_session(&RuntimeCommand::LoadHistory {
        channel_id: "C123".to_string(),
    });
    let context = OperationContext::new(
        RuntimeOperation::History,
        RuntimeTarget::Channel("C123".to_string()),
    );

    let cached = RuntimeEventMeta::new(identity, context.clone());
    let fresh = RuntimeEventMeta::new(identity, context);

    assert!(coordinator.accepts(&cached));
    assert!(coordinator.accepts(&fresh));
}

#[test]
fn request_coordinator_accepts_a_session_scoped_recovered_workspace_patch() {
    let mut coordinator = RequestCoordinator::default();
    let first = coordinator.begin_session(&RuntimeCommand::RefreshConversations);
    let second = coordinator.issue(&RuntimeCommand::RefreshConversations);
    let patch = crate::workspace_pipeline::WorkspacePatch::new(
        crate::workspace_pipeline::WorkspaceRevision::INITIAL.successor(),
        vec![
            crate::workspace_pipeline::WorkspaceChange::ConversationUpsert(SlackConversation {
                id: "C1".to_string(),
                ..Default::default()
            }),
        ],
    )
    .unwrap();
    let recovered = RuntimeEvent {
        meta: RuntimeEventMeta {
            session: first.session,
            request: None,
            context: OperationContext::new(
                RuntimeOperation::Conversations,
                RuntimeTarget::Workspace,
            ),
        },
        kind: RuntimeEventKind::WorkspacePatch(patch),
    };

    assert!(!coordinator.accepts(&RuntimeEventMeta::new(
        first,
        OperationContext::new(RuntimeOperation::Conversations, RuntimeTarget::Workspace)
    )));
    assert!(coordinator.accepts(&RuntimeEventMeta::new(
        second,
        OperationContext::new(RuntimeOperation::Conversations, RuntimeTarget::Workspace)
    )));
    assert!(coordinator.accepts(&recovered.meta));
    let state = WorkspaceSessionState::default();
    let RuntimeEventKind::WorkspacePatch(patch) = recovered.kind else {
        unreachable!();
    };
    state.apply_workspace_patch(&patch).unwrap();
    assert!(state.conversations.borrow().get("C1").is_some());
}

#[test]
fn typed_workspace_patch_applies_on_its_owning_main_context() {
    let context = glib::MainContext::new();
    context.block_on(async {
        assert!(context.is_owner());
        let state = WorkspaceSessionState::default();
        let patch = crate::workspace_pipeline::WorkspacePatch::new(
            crate::workspace_pipeline::WorkspaceRevision::INITIAL.successor(),
            vec![
                crate::workspace_pipeline::WorkspaceChange::ConversationUpsert(SlackConversation {
                    id: "C1".to_string(),
                    name: Some("general".to_string()),
                    ..Default::default()
                }),
            ],
        )
        .unwrap();
        let event = RuntimeEventKind::WorkspacePatch(patch);
        let RuntimeEventKind::WorkspacePatch(patch) = event else {
            unreachable!();
        };

        assert!(state
            .apply_workspace_patch(&patch)
            .unwrap()
            .conversation_changed());
        assert_eq!(
            state
                .conversations
                .borrow()
                .get("C1")
                .and_then(|conversation| conversation.name.as_deref()),
            Some("general")
        );
    });
}

#[test]
fn conversation_sync_completion_initializes_an_empty_workspace_once() {
    assert!(conversation_sync_completion_needs_catalog_sync(false));
    assert!(!conversation_sync_completion_needs_catalog_sync(true));
}

#[test]
fn conversation_catalog_updates_after_typed_patch_adoption() {
    let state = WorkspaceSessionState::default();
    let patch = crate::workspace_pipeline::WorkspacePatch::new(
        crate::workspace_pipeline::WorkspaceRevision::INITIAL.successor(),
        vec![
            crate::workspace_pipeline::WorkspaceChange::ConversationUpsert(SlackConversation {
                id: "C1".to_string(),
                name: Some("authoritative".to_string()),
                ..Default::default()
            }),
        ],
    )
    .unwrap();
    state.apply_workspace_patch(&patch).unwrap();
    state.view.borrow_mut().select_conversation("C1");
    assert_eq!(
        state
            .conversations
            .borrow()
            .get("C1")
            .and_then(|conversation| conversation.name.as_deref()),
        Some("authoritative")
    );
    assert_eq!(state.view.borrow().visible_channel_id(), Some("C1"));
}

#[test]
fn typed_private_conversation_removal_preserves_discovery_cleanup() {
    let state = WorkspaceSessionState::default();
    let private = SlackConversation {
        id: "C_PRIVATE".to_string(),
        is_channel: Some(true),
        is_private: Some(true),
        ..Default::default()
    };
    let public = SlackConversation {
        id: "C_PUBLIC".to_string(),
        is_channel: Some(true),
        ..Default::default()
    };
    let first_revision = crate::workspace_pipeline::WorkspaceRevision::INITIAL.successor();
    state
        .apply_workspace_patch(
            &crate::workspace_pipeline::WorkspacePatch::new(
                first_revision,
                vec![
                    crate::workspace_pipeline::WorkspaceChange::ConversationsReset(vec![
                        private.clone(),
                        public.clone(),
                    ]),
                ],
            )
            .unwrap(),
        )
        .unwrap();
    let removal = state
        .apply_workspace_patch(
            &crate::workspace_pipeline::WorkspacePatch::new(
                first_revision.successor(),
                vec![
                    crate::workspace_pipeline::WorkspaceChange::ConversationRemoved {
                        channel_id: private.id.clone(),
                    },
                ],
            )
            .unwrap(),
        )
        .unwrap();
    let mut discovered = vec![private, public];

    remove_patch_departures_from_discovery(&mut discovered, removal.removals());

    assert_eq!(
        discovered
            .iter()
            .map(|conversation| conversation.id.as_str())
            .collect::<Vec<_>>(),
        vec!["C_PUBLIC"]
    );
}

#[test]
fn request_coordinator_accepts_all_mutation_completions() {
    let mut coordinator = RequestCoordinator::default();
    let first = coordinator.begin_session(&RuntimeCommand::SetSaved {
        channel_id: "C123".to_string(),
        ts: "1.0".to_string(),
        add: true,
        thread_ts: None,
    });
    let second = coordinator.issue(&RuntimeCommand::SetSaved {
        channel_id: "C123".to_string(),
        ts: "2.0".to_string(),
        add: true,
        thread_ts: None,
    });
    let context = OperationContext::new(
        RuntimeOperation::Saved,
        RuntimeTarget::Message {
            channel_id: "C123".to_string(),
            thread_ts: None,
        },
    );

    assert!(coordinator.accepts(&RuntimeEventMeta::new(first, context.clone())));
    assert!(coordinator.accepts(&RuntimeEventMeta::new(second, context)));
}

#[test]
fn startup_runtime_error_is_terminal_for_event_delivery() {
    let event = RuntimeEvent {
        meta: RuntimeEventMeta::new(
            RuntimeIdentity {
                session: SessionId::default().next(),
                request: RequestId::new(1),
            },
            OperationContext::new(RuntimeOperation::Startup, RuntimeTarget::Workspace),
        ),
        kind: RuntimeEventKind::RuntimeStartFailed(RuntimeFailure::validation(
            "runtime construction failed",
        )),
    };

    assert!(runtime_event_is_start_failure(&event));

    let ordinary_error = RuntimeEvent {
        meta: RuntimeEventMeta::new(
            RuntimeIdentity {
                session: SessionId::default().next(),
                request: RequestId::new(2),
            },
            OperationContext::new(RuntimeOperation::Startup, RuntimeTarget::Workspace),
        ),
        kind: RuntimeEventKind::Error(RuntimeFailure::validation("stored token failed")),
    };
    assert!(!runtime_event_is_start_failure(&ordinary_error));
}

#[test]
fn authentication_failures_always_recover_at_the_session_surface() {
    let failure = RuntimeFailure {
        category: RuntimeFailureCategory::Authentication,
        message: "Sign in again".to_string(),
    };
    let context = OperationContext::new(
        RuntimeOperation::History,
        RuntimeTarget::Channel("C123".to_string()),
    );

    assert_eq!(
        runtime_failure_recovery_for_failure(&context, &failure),
        RuntimeFailureRecovery::Session
    );
}

#[test]
fn runtime_failure_policy_maps_operations_and_targets_to_local_recovery() {
    let channel = RuntimeTarget::Channel("C123".to_string());
    let thread = RuntimeTarget::Thread {
        channel_id: "C123".to_string(),
        thread_ts: "1.0".to_string(),
    };
    let main_message = RuntimeTarget::Message {
        channel_id: "C123".to_string(),
        thread_ts: None,
    };
    let thread_message = RuntimeTarget::Message {
        channel_id: "C123".to_string(),
        thread_ts: Some("1.0".to_string()),
    };
    let exact_message = RuntimeTarget::ExactMessage {
        channel_id: "C123".to_string(),
        ts: "2.0".to_string(),
    };

    let cases = [
        (
            RuntimeOperation::Startup,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::Session,
        ),
        (
            RuntimeOperation::Authenticate,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::Session,
        ),
        (
            RuntimeOperation::SignOut,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::Session,
        ),
        (
            RuntimeOperation::Disconnect,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::Session,
        ),
        (
            RuntimeOperation::Conversations,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::Sidebar,
        ),
        (
            RuntimeOperation::History,
            channel.clone(),
            RuntimeFailureRecovery::History("C123".to_string()),
        ),
        (
            RuntimeOperation::OlderHistory,
            channel,
            RuntimeFailureRecovery::History("C123".to_string()),
        ),
        (
            RuntimeOperation::Thread,
            thread.clone(),
            RuntimeFailureRecovery::Thread {
                channel_id: "C123".to_string(),
                thread_ts: "1.0".to_string(),
            },
        ),
        (
            RuntimeOperation::OlderThread,
            thread,
            RuntimeFailureRecovery::Thread {
                channel_id: "C123".to_string(),
                thread_ts: "1.0".to_string(),
            },
        ),
        (
            RuntimeOperation::Search,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::Search,
        ),
        (
            RuntimeOperation::Files,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::Files,
        ),
        (
            RuntimeOperation::Files,
            RuntimeTarget::File("F123".to_string()),
            RuntimeFailureRecovery::Files,
        ),
        (
            RuntimeOperation::SavedItems,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::SavedItems,
        ),
        (
            RuntimeOperation::FollowedThreads,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::FollowedThreads,
        ),
        (
            RuntimeOperation::User,
            RuntimeTarget::User("U123".to_string()),
            RuntimeFailureRecovery::User("U123".to_string()),
        ),
        (
            RuntimeOperation::ConversationDetails,
            RuntimeTarget::Channel("C123".to_string()),
            RuntimeFailureRecovery::ConversationDetails("C123".to_string()),
        ),
        (
            RuntimeOperation::ConversationEdit,
            RuntimeTarget::Channel("C123".to_string()),
            RuntimeFailureRecovery::ConversationDetails("C123".to_string()),
        ),
        (
            RuntimeOperation::ImageAsset,
            RuntimeTarget::Image("asset".to_string()),
            RuntimeFailureRecovery::Image("asset".to_string()),
        ),
        (
            RuntimeOperation::AttachmentDownload,
            RuntimeTarget::Attachment("https://files.slack.com/file.pdf".to_string()),
            RuntimeFailureRecovery::Attachment,
        ),
        (
            RuntimeOperation::PostMessage,
            main_message.clone(),
            RuntimeFailureRecovery::PostMessage {
                channel_id: "C123".to_string(),
                thread_ts: None,
            },
        ),
        (
            RuntimeOperation::PostMessage,
            thread_message.clone(),
            RuntimeFailureRecovery::PostMessage {
                channel_id: "C123".to_string(),
                thread_ts: Some("1.0".to_string()),
            },
        ),
        (
            RuntimeOperation::ExecuteSlashCommand,
            main_message.clone(),
            RuntimeFailureRecovery::PostMessage {
                channel_id: "C123".to_string(),
                thread_ts: None,
            },
        ),
        (
            RuntimeOperation::ExecuteSlashCommand,
            thread_message.clone(),
            RuntimeFailureRecovery::PostMessage {
                channel_id: "C123".to_string(),
                thread_ts: Some("1.0".to_string()),
            },
        ),
        (
            RuntimeOperation::UpdateMessage,
            exact_message,
            RuntimeFailureRecovery::UpdateMessage {
                channel_id: "C123".to_string(),
                message_ts: "2.0".to_string(),
            },
        ),
        (
            RuntimeOperation::Reaction,
            main_message.clone(),
            RuntimeFailureRecovery::Reaction {
                channel_id: "C123".to_string(),
                thread_ts: None,
            },
        ),
        (
            RuntimeOperation::Saved,
            main_message,
            RuntimeFailureRecovery::Saved {
                channel_id: "C123".to_string(),
                thread_ts: None,
            },
        ),
        (
            RuntimeOperation::ConversationStar,
            RuntimeTarget::Channel("C123".to_string()),
            RuntimeFailureRecovery::ConversationStar,
        ),
        (
            RuntimeOperation::UserStatus,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::UserStatus,
        ),
        (
            RuntimeOperation::FileUpload,
            RuntimeTarget::Upload {
                channel_id: "C123".to_string(),
                thread_ts: Some("1.0".to_string()),
            },
            RuntimeFailureRecovery::Upload {
                channel_id: "C123".to_string(),
                thread_ts: Some("1.0".to_string()),
            },
        ),
        (
            RuntimeOperation::SocketMode,
            RuntimeTarget::Workspace,
            RuntimeFailureRecovery::NonDisruptive,
        ),
    ];

    for (operation, target, expected) in cases {
        let context = OperationContext::new(operation, target);
        assert_eq!(runtime_failure_recovery(&context), expected);
    }

    assert_eq!(
        runtime_failure_recovery(&OperationContext::new(
            RuntimeOperation::User,
            RuntimeTarget::Workspace,
        )),
        RuntimeFailureRecovery::NonDisruptive
    );
}

#[test]
fn message_title_opens_details_only_for_channels_and_group_dms() {
    let conversation = |json: serde_json::Value| -> SlackConversation {
        serde_json::from_value(json).expect("conversation fixture")
    };
    let channel = conversation(serde_json::json!({"id": "C1", "is_channel": true}));
    let group = conversation(serde_json::json!({"id": "G1", "is_mpim": true}));
    let direct = conversation(serde_json::json!({"id": "D1", "is_im": true, "user": "U1"}));
    let view = MainMessageView::Conversation;
    assert!(message_title_opens_details(view, false, Some(&channel)));
    assert!(message_title_opens_details(view, false, Some(&group)));
    assert!(!message_title_opens_details(view, false, Some(&direct)));
    assert!(!message_title_opens_details(view, true, Some(&channel)));
    assert!(!message_title_opens_details(view, false, None));
}

#[test]
fn message_title_shows_private_lock_only_for_private_channels() {
    let conversation = |json: serde_json::Value| -> SlackConversation {
        serde_json::from_value(json).expect("conversation fixture")
    };
    let public_channel =
        conversation(serde_json::json!({"id": "C1", "is_channel": true, "is_private": false}));
    let private_channel =
        conversation(serde_json::json!({"id": "C2", "is_channel": true, "is_private": true}));
    let legacy_private_group = conversation(serde_json::json!({"id": "G1", "is_group": true}));
    let group_dm = conversation(serde_json::json!({"id": "G2", "is_mpim": true}));
    let direct = conversation(serde_json::json!({"id": "D1", "is_im": true, "user": "U1"}));
    let view = MainMessageView::Conversation;

    assert!(message_title_shows_private_lock(
        view,
        false,
        Some(&private_channel)
    ));
    assert!(message_title_shows_private_lock(
        view,
        false,
        Some(&legacy_private_group)
    ));
    assert!(!message_title_shows_private_lock(
        view,
        false,
        Some(&public_channel)
    ));
    assert!(!message_title_shows_private_lock(
        view,
        false,
        Some(&group_dm)
    ));
    assert!(!message_title_shows_private_lock(
        view,
        false,
        Some(&direct)
    ));
    assert!(!message_title_shows_private_lock(
        view,
        true,
        Some(&private_channel)
    ));
    assert!(!message_title_shows_private_lock(view, false, None));
    assert!(!message_title_shows_private_lock(
        MainMessageView::Files,
        false,
        Some(&private_channel)
    ));
    assert!(!message_title_shows_private_lock(
        MainMessageView::Saved,
        false,
        Some(&private_channel)
    ));
}

#[test]
fn status_permission_failure_explains_profile_reauthorization() {
    let failure = RuntimeFailure {
        category: RuntimeFailureCategory::Validation,
        message: "Slack does not allow this action for this conversation.".to_string(),
    };

    let message = current_user_status_error_message(&failure);
    assert!(message.contains("change your status"));
    assert!(message.contains("profile access"));
    assert!(!message.contains("conversation"));
}

#[test]
fn internal_status_failure_does_not_assume_reauthorization_is_needed() {
    let failure = RuntimeFailure {
        category: RuntimeFailureCategory::Internal,
        message: "unexpected response".to_string(),
    };

    let message = current_user_status_error_message(&failure);
    assert!(message.contains("Try again"));
    assert!(!message.contains("OAuth"));
    assert!(!message.contains("Reconnect"));
}

#[test]
fn mutation_target_unreads_requires_the_channel_and_optional_thread() {
    assert!(mutation_target_is_active(
        Some("C1"),
        Some("T1"),
        "C1",
        None
    ));
    assert!(mutation_target_is_active(
        Some("C1"),
        Some("T1"),
        "C1",
        Some("T1")
    ));
    assert!(!mutation_target_is_active(
        Some("C2"),
        Some("T1"),
        "C1",
        None
    ));
    assert!(!mutation_target_is_active(
        Some("C1"),
        Some("T2"),
        "C1",
        Some("T1")
    ));
    assert!(!mutation_target_is_active(
        Some("C1"),
        None,
        "C1",
        Some("T1")
    ));
}

fn message(ts: &str, text: &str) -> SlackMessage {
    SlackMessage {
        ts: ts.to_string(),
        text: Some(text.to_string()),
        ..Default::default()
    }
}

#[test]
fn earliest_unread_ts_finds_first_message_after_last_read() {
    let messages = [
        message("1710000000.000100", "old"),
        message("1710000003.000100", "newest"),
        message("1710000001.000100", "first unread"),
        message("1710000002.000100", "second unread"),
    ];
    assert_eq!(
        earliest_unread_ts(Some("1710000000.000100"), &messages),
        Some("1710000001.000100".to_string())
    );
}

#[test]
fn earliest_unread_ts_is_none_without_last_read() {
    let messages = [message("1710000000.000100", "hi")];
    assert_eq!(earliest_unread_ts(None, &messages), None);
}

#[test]
fn earliest_unread_ts_is_none_when_everything_is_read() {
    let messages = [message("1710000000.000100", "hi")];
    assert_eq!(
        earliest_unread_ts(Some("1710000005.000100"), &messages),
        None
    );
}

#[test]
fn read_hold_lasts_until_another_conversation_is_selected() {
    let mut hold = ReadHold::default();
    assert!(!hold.holds("C1"));

    hold.hold("C1");
    hold.select("C1");
    assert!(
        hold.holds("C1"),
        "reselecting the held conversation keeps it"
    );
    assert!(!hold.holds("C2"));

    hold.select("C2");
    assert!(!hold.holds("C1"), "switching away resumes auto-read");
}

#[test]
fn read_hold_ends_on_explicit_mark_read_of_that_conversation_only() {
    let mut hold = ReadHold::default();
    hold.hold("C1");
    hold.release("C2");
    assert!(hold.holds("C1"));
    hold.release("C1");
    assert!(!hold.holds("C1"));
}

#[test]
fn earliest_unread_ts_is_none_for_empty_messages() {
    let empty: &[SlackMessage] = &[];
    assert_eq!(
        earliest_unread_ts::<SlackMessage>(Some("1710000000.000100"), empty),
        None
    );
}

#[test]
fn sidebar_section_state_toggles_independently() {
    let mut collapsed = HashSet::from([SidebarSectionKind::Channels]);

    toggle_sidebar_section_state(&mut collapsed, SidebarSectionKind::DirectMessages);
    assert!(collapsed.contains(&SidebarSectionKind::Channels));
    assert!(collapsed.contains(&SidebarSectionKind::DirectMessages));

    toggle_sidebar_section_state(&mut collapsed, SidebarSectionKind::Channels);
    assert!(!collapsed.contains(&SidebarSectionKind::Channels));
    assert!(collapsed.contains(&SidebarSectionKind::DirectMessages));
}

#[test]
fn sidebar_section_accessibility_describes_the_available_action() {
    assert_eq!(
        sidebar_section_accessible_label("Channels", false),
        "Collapse Channels"
    );
    assert_eq!(
        sidebar_section_accessible_label("Channels", true),
        "Expand Channels"
    );
}

#[test]
fn sidebar_error_change_preserves_populated_list() {
    assert!(sidebar_error_change_needs_render(false));
    assert!(!sidebar_error_change_needs_render(true));
}

#[test]
fn status_expiration_scheduler_selects_nearest_future_expiration() {
    let statuses = HashMap::from([
        (
            "expired".to_string(),
            SlackUserStatus {
                expiration: 90,
                ..Default::default()
            },
        ),
        (
            "later".to_string(),
            SlackUserStatus {
                expiration: 200,
                ..Default::default()
            },
        ),
        (
            "next".to_string(),
            SlackUserStatus {
                expiration: 150,
                ..Default::default()
            },
        ),
    ]);

    assert_eq!(nearest_status_expiration(&statuses, 100), Some(150));
}

#[test]
fn status_snapshots_replace_stale_values_without_overwriting_newer_users() {
    let current_status = SlackUserStatus {
        text: "Current".to_string(),
        ..Default::default()
    };
    let stale_status = SlackUserStatus {
        text: "Stale".to_string(),
        ..Default::default()
    };
    let new_status = SlackUserStatus {
        text: "New".to_string(),
        ..Default::default()
    };
    let mut statuses = HashMap::from([
        ("U_CHANGED".to_string(), current_status.clone()),
        ("U_REMOVED".to_string(), stale_status.clone()),
    ]);

    let changed = apply_user_status_snapshot(
        &mut statuses,
        HashMap::from([
            ("U_CHANGED".to_string(), stale_status.clone()),
            ("U_NEW".to_string(), new_status.clone()),
        ]),
        true,
        &HashSet::from(["U_CHANGED".to_string()]),
    );

    assert_eq!(statuses.get("U_CHANGED"), Some(&current_status));
    assert_eq!(statuses.get("U_NEW"), Some(&new_status));
    assert!(!statuses.contains_key("U_REMOVED"));
    assert!(!changed.contains(&"U_CHANGED".to_string()));
    assert!(changed.contains(&"U_NEW".to_string()));
    assert!(changed.contains(&"U_REMOVED".to_string()));

    statuses.remove("U_CHANGED");
    apply_user_status_snapshot(
        &mut statuses,
        HashMap::from([
            ("U_CHANGED".to_string(), stale_status),
            ("U_NEW".to_string(), new_status.clone()),
        ]),
        true,
        &HashSet::from(["U_CHANGED".to_string()]),
    );
    assert!(!statuses.contains_key("U_CHANGED"));

    apply_user_status_snapshot(
        &mut statuses,
        HashMap::from([
            ("U_NEW".to_string(), current_status),
            ("U_CACHED".to_string(), new_status.clone()),
        ]),
        false,
        &HashSet::new(),
    );
    assert_eq!(statuses.get("U_NEW"), Some(&new_status));
    assert_eq!(statuses.get("U_CACHED"), Some(&new_status));
}

#[test]
fn current_user_header_prefers_display_name_and_falls_back_to_workspace() {
    let names = HashMap::from([("U123".to_string(), "Vincent".to_string())]);

    assert_eq!(
        current_user_header_title(Some("U123"), &names, Some("Signicat")),
        "Vincent"
    );
    assert_eq!(
        current_user_header_title(Some("U999"), &names, Some("Signicat")),
        "Signicat"
    );
    assert_eq!(
        current_user_header_title(None, &names, None),
        gettext("Workspace")
    );
}

#[test]
fn localized_placeholder_error_templates_are_complete_per_surface() {
    for (surface, title, expected) in [
        (
            PlaceholderSurface::Messages,
            "Messages",
            "Could not load messages. Try again. token <expired>",
        ),
        (
            PlaceholderSurface::SearchResults,
            "Search results",
            "Could not load search results. Try again. token <expired>",
        ),
        (
            PlaceholderSurface::Files,
            "Files",
            "Could not load files. Try again. token <expired>",
        ),
        (
            PlaceholderSurface::SavedItems,
            "Later",
            "Could not load saved items. Try again. token <expired>",
        ),
        (
            PlaceholderSurface::Threads,
            "Threads",
            "Could not load threads. Try again. token <expired>",
        ),
    ] {
        assert_eq!(surface.title(), title);
        assert_eq!(surface.error_message("token <expired>"), expected);
    }

    assert_eq!(
        localized_replies_error("request failed"),
        "Could not load replies. Try again. request failed"
    );
}

#[test]
fn user_projection_invalidations_target_only_affected_surfaces() {
    let dm = SlackConversation {
        id: "D123".to_string(),
        user: Some("U123".to_string()),
        is_im: Some(true),
        ..Default::default()
    };
    let group_dm: SlackConversation = serde_json::from_value(serde_json::json!({
        "id": "G123",
        "is_mpim": true,
        "members": ["U456", "U789"]
    }))
    .expect("failed to parse group direct message");
    let channel = SlackConversation {
        id: "C123".to_string(),
        name: Some("general".to_string()),
        is_channel: Some(true),
        ..Default::default()
    };
    let conversations = vec![dm, group_dm, channel];

    let dm_flags = user_projection_invalidations(
        &conversations,
        &["U123".to_string()],
        Some("U999"),
        Some("D123"),
        None,
    );
    assert!(dm_flags.contains(UiInvalidations::SIDEBAR));
    assert!(dm_flags.contains(UiInvalidations::TITLE));
    assert!(!dm_flags.contains(UiInvalidations::PICKER));

    let group_flags = user_projection_invalidations(
        &conversations,
        &["U456".to_string()],
        None,
        Some("C123"),
        None,
    );
    assert!(group_flags.contains(UiInvalidations::SIDEBAR));
    assert!(!group_flags.contains(UiInvalidations::TITLE));

    let current_user_flags = user_projection_invalidations(
        &conversations,
        &["U999".to_string()],
        Some("U999"),
        Some("C123"),
        None,
    );
    assert_eq!(current_user_flags, UiInvalidations::TITLE);

    let picker_flags = user_projection_invalidations(
        &conversations,
        &["U000".to_string()],
        None,
        None,
        Some(true),
    );
    assert_eq!(picker_flags, UiInvalidations::PICKER);

    let known_only_picker_flags = user_projection_invalidations(
        &conversations,
        &["U000".to_string()],
        None,
        None,
        Some(false),
    );
    assert!(known_only_picker_flags.is_empty());

    let known_only_dm_flags = user_projection_invalidations(
        &conversations,
        &["U123".to_string()],
        None,
        None,
        Some(false),
    );
    assert!(known_only_dm_flags.contains(UiInvalidations::PICKER));
}

#[test]
fn browser_session_input_requires_both_tokens() {
    assert_eq!(
        browser_session_input("xoxc-token", "").unwrap_err(),
        "Enter XOXC and XOXD tokens"
    );
    assert_eq!(
        browser_session_input("", "xoxd-token").unwrap_err(),
        "Enter XOXC and XOXD tokens"
    );
}

#[test]
fn browser_session_input_trims_token_values() {
    assert_eq!(
        browser_session_input(" xoxc-token ", " xoxd-token ").unwrap(),
        ("xoxc-token".to_string(), "xoxd-token".to_string())
    );
}

#[test]
fn attention_notification_last_mile_blocks_active_and_muted_conversations() {
    assert!(attention_notification_should_deliver(
        false,
        Some("C123"),
        "C123",
        false
    ));
    assert!(attention_notification_should_deliver(
        true,
        Some("C999"),
        "C123",
        false
    ));
    assert!(!attention_notification_should_deliver(
        true,
        Some("C123"),
        "C123",
        false
    ));
    assert!(!attention_notification_should_deliver(
        false, None, "C123", true
    ));
}

#[test]
fn notification_conversation_waits_for_direct_message_names() {
    let direct_message = SlackConversation {
        id: "D123".into(),
        user: Some("U456".into()),
        is_im: Some(true),
        ..Default::default()
    };
    assert_eq!(
        message_notification_conversation(
            Some(&direct_message),
            &HashMap::new(),
            &HashMap::new(),
            Some("U123"),
        ),
        None
    );
    let resolved = message_notification_conversation(
        Some(&direct_message),
        &HashMap::from([("U456".into(), "Ada".into())]),
        &HashMap::new(),
        Some("U123"),
    )
    .unwrap();
    assert_eq!(resolved, ("Ada".into(), false));
    assert!(!resolved.0.contains("U456"));
}

#[test]
fn notification_conversation_waits_for_every_group_dm_name() {
    let group_message: SlackConversation = serde_json::from_value(serde_json::json!({
        "id": "G123",
        "is_mpim": true,
        "users": ["U123", "U456", "U789"]
    }))
    .unwrap();
    assert!(message_notification_conversation(
        Some(&group_message),
        &HashMap::from([("U456".into(), "Ada".into())]),
        &HashMap::new(),
        Some("U123"),
    )
    .is_none());
    assert_eq!(
        message_notification_conversation(
            Some(&group_message),
            &HashMap::from([
                ("U456".into(), "Ada".into()),
                ("U789".into(), "Grace".into()),
            ]),
            &HashMap::new(),
            Some("U123"),
        ),
        Some(("Ada, Grace".into(), false))
    );
}

#[test]
fn notification_body_uses_fallback_for_empty_message_text() {
    assert_eq!(
        message_notification_body(None, &HashMap::new(), &HashMap::new()),
        Some("New message".into())
    );
    assert_eq!(
        message_notification_body(
            Some(&SlackMessage {
                ts: "1710000100.000000".to_string(),
                text: Some("   ".to_string()),
                ..Default::default()
            }),
            &HashMap::new(),
            &HashMap::new(),
        ),
        Some("New message".into())
    );
    assert_eq!(
        message_notification_body(
            Some(&message("1710000200.000000", "Hello")),
            &HashMap::new(),
            &HashMap::new(),
        ),
        Some("Hello".into())
    );
}

#[test]
fn notification_body_uses_attachment_text() {
    let message = SlackMessage {
        attachments: Some(vec![crate::models::SlackAttachment {
            text: Some("Review with <@U123>".to_string()),
            ..Default::default()
        }]),
        ..Default::default()
    };

    assert_eq!(
        message_notification_body(
            Some(&message),
            &HashMap::from([("U123".to_string(), "Ada".to_string())]),
            &HashMap::new(),
        )
        .as_deref(),
        Some("Review with @Ada")
    );
}

#[test]
fn channel_notification_content_waits_for_and_includes_sender_display_name() {
    let mut incoming = message("1710000200.000000", "Hello <@U789>");
    incoming.user = Some("U456".into());
    assert_eq!(
        message_notification_content("general", true, &incoming, &HashMap::new(), &HashMap::new()),
        None
    );
    assert_eq!(
        message_notification_content(
            "general",
            true,
            &incoming,
            &HashMap::from([("U456".into(), "Ada".into())]),
            &HashMap::new(),
        ),
        None
    );
    assert_eq!(
        message_notification_content(
            "general",
            true,
            &incoming,
            &HashMap::from([
                ("U456".into(), "Ada".into()),
                ("U789".into(), "Grace".into()),
            ]),
            &HashMap::new(),
        ),
        Some(("general".into(), "Ada: Hello @Grace".into()))
    );
    assert_eq!(
        message_notification_content(
            "general",
            true,
            &incoming,
            &HashMap::from([
                ("U456".into(), "ada".into()),
                ("U789".into(), "grace".into()),
            ]),
            &HashMap::from([
                ("U456".into(), "Ada Lovelace".into()),
                ("U789".into(), "Grace Hopper".into()),
            ]),
        ),
        Some(("general".into(), "Ada Lovelace: Hello @Grace Hopper".into()))
    );
    assert_eq!(
        message_notification_content(
            "Ada",
            false,
            &incoming,
            &HashMap::from([("U789".into(), "Grace".into())]),
            &HashMap::new(),
        ),
        Some(("Ada".into(), "Hello @Grace".into()))
    );
}

#[test]
fn notification_targets_wait_for_the_workspace_and_conversations() {
    let target = NotificationTarget {
        workspace_id: "T123".into(),
        channel_id: "C123".into(),
        thread_ts: Some("1710000000.000100".into()),
    };

    assert_eq!(
        notification_target_resolution(None, false, &target),
        NotificationTargetResolution::Wait
    );
    assert_eq!(
        notification_target_resolution(Some("T123"), false, &target),
        NotificationTargetResolution::Wait
    );
    assert_eq!(
        notification_target_resolution(Some("T123"), true, &target),
        NotificationTargetResolution::Open
    );
    assert_eq!(
        notification_target_resolution(Some("T999"), true, &target),
        NotificationTargetResolution::RejectWorkspace
    );
}

#[test]
fn conversation_targets_select_known_channels_and_open_prospective_dms() {
    let conversations = [
        SlackConversation {
            id: "D999".into(),
            user: Some("U123".into()),
            is_im: Some(true),
            ..Default::default()
        },
        SlackConversation {
            id: "D123".into(),
            user: Some("U123".into()),
            is_im: Some(true),
            ..Default::default()
        },
    ];

    assert_eq!(
        conversation_target_action("C123", &conversations),
        ConversationTargetAction::SelectConversation("C123".into())
    );
    assert_eq!(
        conversation_target_action("U123", &conversations),
        ConversationTargetAction::SelectConversation("D123".into())
    );
    assert_eq!(
        conversation_target_action("U456", &conversations),
        ConversationTargetAction::OpenDirectMessage("U456".into())
    );
}

#[test]
fn workspace_identity_prefers_stable_team_id_with_fallbacks() {
    assert_eq!(
        workspace_identity(&AuthInfo {
            team_id: Some(" T123 ".into()),
            user_id: Some(" U123 ".into()),
            url: Some("https://workspace.slack.com".into()),
            team: Some("Workspace".into()),
            ..Default::default()
        }),
        Some("T123:U123".into())
    );
    assert_eq!(
        workspace_identity(&AuthInfo {
            url: Some("https://workspace.slack.com".into()),
            ..Default::default()
        }),
        Some("https://workspace.slack.com".into())
    );
    assert_eq!(workspace_identity(&AuthInfo::default()), None);
}

#[test]
fn latest_editable_message_skips_newer_foreign_and_ineligible_messages() {
    let messages = vec![
        SlackMessage {
            user: Some("UOTHER".into()),
            text: Some("newer foreign".into()),
            ts: "5.0".into(),
            ..Default::default()
        },
        SlackMessage {
            user: Some("USELF".into()),
            text: Some("thread reply".into()),
            ts: "4.0".into(),
            thread_ts: Some("1.0".into()),
            ..Default::default()
        },
        SlackMessage {
            user: Some("USELF".into()),
            text: Some("unsupported subtype".into()),
            ts: "3.0".into(),
            subtype: Some("channel_join".into()),
            ..Default::default()
        },
        SlackMessage {
            user: Some("USELF".into()),
            text: Some("last editable".into()),
            ts: "2.0".into(),
            ..Default::default()
        },
        SlackMessage {
            user: Some("USELF".into()),
            text: Some("older".into()),
            ts: "1.0".into(),
            ..Default::default()
        },
    ];

    let selected =
        latest_editable_message(ComposerTarget::Message, &messages, Some("USELF")).unwrap();
    assert_eq!(selected.ts, "2.0");
    assert_eq!(
        latest_editable_message(ComposerTarget::Message, &messages, None),
        None
    );

    let selected_thread =
        latest_editable_message(ComposerTarget::Thread, &messages, Some("USELF")).unwrap();
    assert_eq!(selected_thread.ts, "4.0");
    assert_eq!(
        latest_editable_message(ComposerTarget::Thread, &messages, None),
        None
    );
}

#[test]
fn sent_drafts_clear_only_while_the_submitted_text_is_unchanged() {
    assert!(submitted_draft_matches(
        Some(" hello \n"),
        Some("hello"),
        "hello"
    ));
    assert!(submitted_draft_matches(None, Some("hello"), "hello"));
    assert!(!submitted_draft_matches(
        Some("hello, edited"),
        Some("hello"),
        "hello"
    ));
    assert!(!submitted_draft_matches(None, None, "hello"));
}

#[test]
fn completed_upload_removes_sent_attachments_but_keeps_new_draft_edits() {
    let sent = ComposerAttachmentDraft {
        path: PathBuf::from("sent.png"),
        remove_after_upload: true,
    };
    let added_later = ComposerAttachmentDraft {
        path: PathBuf::from("later.mp4"),
        remove_after_upload: false,
    };
    let submitted = RichComposerDraft {
        text: "first message".to_string(),
        attachments: vec![sent.clone()],
        ..Default::default()
    };
    let mut current = RichComposerDraft {
        text: "next message".to_string(),
        attachments: vec![sent, added_later.clone()],
        ..Default::default()
    };

    assert!(remove_submitted_attachments(&mut current, &submitted));
    assert_eq!(current.text, "next message");
    assert_eq!(current.attachments, vec![added_later]);
    assert!(!remove_submitted_attachments(&mut current, &submitted));
}

#[test]
fn pending_draft_deletion_forces_shutdown_persistence() {
    assert!(draft_persist_required(false, true));
    assert!(draft_persist_required(true, false));
    assert!(!draft_persist_required(false, false));
}

#[test]
fn last_conversation_restore_handles_cache_authority_and_navigation_precedence() {
    let conversations = vec![SlackConversation {
        id: "C_RESTORED".to_string(),
        name: Some("restored".to_string()),
        is_channel: Some(true),
        ..Default::default()
    }];
    let restored = LastConversation::new("T_TEST:U_TEST", "C_RESTORED").unwrap();
    let missing = LastConversation::new("T_TEST:U_TEST", "C_MISSING").unwrap();

    assert_eq!(
        last_conversation_restore_decision(
            &restored,
            Some("T_TEST:U_TEST"),
            None,
            false,
            false,
            &conversations,
        ),
        LastConversationRestoreDecision::Select("C_RESTORED".to_string())
    );
    assert_eq!(
        last_conversation_restore_decision(
            &missing,
            Some("T_TEST:U_TEST"),
            None,
            false,
            false,
            &conversations,
        ),
        LastConversationRestoreDecision::Wait
    );
    assert_eq!(
        last_conversation_restore_decision(
            &missing,
            Some("T_TEST:U_TEST"),
            None,
            true,
            false,
            &conversations,
        ),
        LastConversationRestoreDecision::Discard
    );
    assert_eq!(
        last_conversation_restore_decision(
            &restored,
            Some("T_TEST:U_TEST"),
            Some("C_NEW"),
            false,
            false,
            &conversations,
        ),
        LastConversationRestoreDecision::Superseded
    );
    assert_eq!(
        last_conversation_restore_decision(
            &restored,
            Some("T_TEST:U_TEST"),
            None,
            false,
            true,
            &conversations,
        ),
        LastConversationRestoreDecision::Superseded
    );
    assert_eq!(
        last_conversation_restore_decision(
            &restored,
            Some("T_OTHER:U_TEST"),
            None,
            false,
            false,
            &conversations,
        ),
        LastConversationRestoreDecision::Discard
    );
    assert_eq!(
        restored.to_settings_value(),
        ("T_TEST:U_TEST".to_string(), "C_RESTORED".to_string())
    );
    assert_eq!(
        LastConversation::new(" ", "C_RESTORED"),
        None,
        "empty workspace identities are never persisted"
    );
    assert_eq!(
        LastConversation::new("T_TEST:U_TEST", " "),
        None,
        "empty conversation IDs are never persisted"
    );
}

#[test]
fn only_one_submission_can_be_in_flight_for_each_draft() {
    let key = DraftKey::new("T123:U123", "C123", None);
    let other = DraftKey::new("T123:U123", "C999", None);
    let mut pending = HashMap::new();

    assert!(record_draft_submission(&mut pending, key.clone(), "first"));
    assert!(!record_draft_submission(&mut pending, key, "duplicate"));
    assert!(record_draft_submission(&mut pending, other, "parallel"));
    assert_eq!(pending.len(), 2);

    let mut uploads = HashMap::new();
    assert!(record_upload_submission(
        &mut uploads,
        DraftKey::new("T123:U123", "C123", None),
        Some("comment".into())
    ));
    assert!(!record_upload_submission(
        &mut uploads,
        DraftKey::new("T123:U123", "C123", None),
        Some("replacement".into())
    ));
    assert!(record_upload_submission(
        &mut uploads,
        DraftKey::new("T123:U123", "C123", Some("1.0")),
        None
    ));
    assert!(record_upload_submission(
        &mut uploads,
        DraftKey::new("T123:U123", "C999", None),
        None
    ));
}

#[test]
fn clipboard_image_detection_does_not_intercept_text_paste() {
    assert!(clipboard_mime_type_is_image("image/png"));
    assert!(clipboard_mime_type_is_image("image/jpeg; charset=binary"));
    assert!(!clipboard_mime_type_is_image("text/plain"));
    assert!(!clipboard_mime_type_is_image("application/pdf"));
}

#[test]
fn composer_attachment_previews_distinguish_images_videos_and_files() {
    assert_eq!(
        composer_attachment_preview_kind(Path::new("diagram.PNG")),
        ComposerAttachmentPreviewKind::Image
    );
    assert_eq!(
        composer_attachment_preview_kind(Path::new("demo.webm")),
        ComposerAttachmentPreviewKind::Video
    );
    assert_eq!(
        composer_attachment_preview_kind(Path::new("notes.pdf")),
        ComposerAttachmentPreviewKind::File
    );
}

#[test]
fn composer_attachment_previews_skip_images_over_the_decode_budget() {
    let image = Path::new("bomb.gif");
    assert_eq!(
        composer_attachment_preview(image, |_| true),
        ComposerAttachmentPreviewKind::Image
    );
    assert_eq!(
        composer_attachment_preview(image, |_| false),
        ComposerAttachmentPreviewKind::File
    );
    // Only images are probed: other kinds never decode.
    let never_probed = |path: &Path| panic!("probed {}", path.display());
    assert_eq!(
        composer_attachment_preview(Path::new("demo.webm"), never_probed),
        ComposerAttachmentPreviewKind::Video
    );
    assert_eq!(
        composer_attachment_preview(Path::new("notes.pdf"), never_probed),
        ComposerAttachmentPreviewKind::File
    );
}

#[test]
fn stale_staging_cleanup_preserves_files_referenced_by_drafts() {
    let directory = PathBuf::from("/tmp/conduit-staging");
    let retained = directory.join("retained.png");
    let draft = RichComposerDraft {
        attachments: vec![
            ComposerAttachmentDraft {
                path: retained.clone(),
                remove_after_upload: true,
            },
            ComposerAttachmentDraft {
                path: directory.join("source.png"),
                remove_after_upload: false,
            },
            ComposerAttachmentDraft {
                path: PathBuf::from("/tmp/external.png"),
                remove_after_upload: true,
            },
        ],
        ..Default::default()
    };
    let mut drafts = Drafts::default();
    drafts.upsert(
        DraftKey::new("T1:U1", "C1", None),
        &encode_rich_composer_draft(&draft),
    );

    assert_eq!(
        referenced_staged_uploads(&drafts, &directory),
        HashSet::from([retained])
    );
}

#[test]
fn test_host_cache_guards_and_upload_staging_cleanup() {
    let theme = crate::slack::SidebarTheme {
        column_bg: "#123456".into(),
        menu_bg_hover: "#234567".into(),
        active_item: "#345678".into(),
        active_item_text: "#ffffff".into(),
        hover_item: "#456789".into(),
        text_color: "#dddddd".into(),
        active_presence: "#00ff00".into(),
        mention_badge: None,
        top_nav_bg: None,
        top_nav_text: None,
    };
    save_cached_theme_file(&theme);
    assert!(
        load_cached_theme_file().is_none(),
        "cfg(test) must never read or persist host cached_theme.json"
    );

    let staging_dir = std::env::temp_dir().join(format!(
        "conduit-upload-staging-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&staging_dir).expect("create temp upload staging dir");
    let retained = staging_dir.join("retained.png");
    let stale = staging_dir.join("stale.png");
    std::fs::write(&retained, b"keep").expect("write retained file");
    std::fs::write(&stale, b"remove").expect("write stale file");

    let draft = RichComposerDraft {
        attachments: vec![ComposerAttachmentDraft {
            path: retained.clone(),
            remove_after_upload: true,
        }],
        ..Default::default()
    };
    let mut drafts = Drafts::default();
    drafts.upsert(
        DraftKey::new("T1:U1", "C1", None),
        &encode_rich_composer_draft(&draft),
    );

    clear_stale_upload_staging_in_dir(&drafts, &staging_dir);
    assert!(retained.exists(), "referenced staged upload must survive");
    assert!(
        !stale.exists(),
        "unreferenced staged upload must be removed"
    );
    let _ = std::fs::remove_dir_all(&staging_dir);
}

#[test]
fn sidebar_leave_action_is_only_available_for_active_channels() {
    let public_channel = SlackConversation {
        is_channel: Some(true),
        ..Default::default()
    };
    let private_channel = SlackConversation {
        is_private: Some(true),
        ..Default::default()
    };
    let direct_message = SlackConversation {
        is_im: Some(true),
        is_private: Some(true),
        ..Default::default()
    };
    let group_direct_message = SlackConversation {
        is_mpim: Some(true),
        is_group: Some(true),
        ..Default::default()
    };
    let archived_channel = SlackConversation {
        is_channel: Some(true),
        is_archived: Some(true),
        ..Default::default()
    };

    assert!(sidebar_conversation_can_leave(&public_channel));
    assert!(sidebar_conversation_can_leave(&private_channel));
    assert!(!sidebar_conversation_can_leave(&direct_message));
    assert!(!sidebar_conversation_can_leave(&group_direct_message));
    assert!(!sidebar_conversation_can_leave(&archived_channel));
    assert!(!sidebar_conversation_leave_requires_confirmation(
        &public_channel
    ));
    assert!(sidebar_conversation_leave_requires_confirmation(
        &private_channel
    ));
}

#[test]
fn sidebar_star_action_toggles_supported_conversations() {
    let public_channel = SlackConversation {
        is_channel: Some(true),
        ..Default::default()
    };
    let starred_direct_message = SlackConversation {
        is_im: Some(true),
        is_starred: Some(true),
        ..Default::default()
    };
    let unsupported = SlackConversation::default();

    let star = sidebar_conversation_star_action(&public_channel).unwrap();
    assert_eq!(star.label(), "Star");
    assert!(star.starred);

    let unstar = sidebar_conversation_star_action(&starred_direct_message).unwrap();
    assert_eq!(unstar.label(), "Unstar");
    assert!(!unstar.starred);

    assert_eq!(sidebar_conversation_star_action(&unsupported), None);
}

#[test]
fn profile_action_targets_only_one_to_one_dm_people() {
    let direct_message = SlackConversation {
        is_im: Some(true),
        user: Some("U123".into()),
        ..Default::default()
    };
    let group_direct_message = SlackConversation {
        is_mpim: Some(true),
        user: Some("U123".into()),
        ..Default::default()
    };
    let channel = SlackConversation {
        is_channel: Some(true),
        user: Some("U123".into()),
        ..Default::default()
    };
    let missing_user = SlackConversation {
        is_im: Some(true),
        ..Default::default()
    };
    let blank_user = SlackConversation {
        is_im: Some(true),
        user: Some("  ".into()),
        ..Default::default()
    };

    let action = conversation_profile_action(&direct_message).unwrap();
    assert_eq!(action.label(), "Profile");
    assert_eq!(action.user_id, "U123");
    assert_eq!(conversation_profile_action(&group_direct_message), None);
    assert_eq!(conversation_profile_action(&channel), None);
    assert_eq!(conversation_profile_action(&missing_user), None);
    assert_eq!(conversation_profile_action(&blank_user), None);

    let title_action = message_title_profile_action(
        MainMessageView::Conversation,
        false,
        false,
        Some(&direct_message),
    )
    .unwrap();
    assert_eq!(title_action.user_id, "U123");
    assert_eq!(message_title_profile_label("Ada"), "Open profile for Ada");
    let status = message_title_profile_status_description("Working remotely");
    assert_eq!(status, "Status: Working remotely");
    assert_eq!(
        message_title_profile_tooltip("Open profile for Ada", Some(&status)),
        "Open profile for Ada\nStatus: Working remotely"
    );
    assert_eq!(
        message_title_profile_tooltip("Open profile for Ada", None),
        "Open profile for Ada"
    );
    assert_eq!(
        message_title_profile_action(
            MainMessageView::Conversation,
            true,
            false,
            Some(&direct_message),
        ),
        None
    );
    assert_eq!(
        message_title_profile_action(
            MainMessageView::Conversation,
            false,
            true,
            Some(&direct_message),
        ),
        None
    );
    for view in [
        MainMessageView::Placeholder,
        MainMessageView::Threads,
        MainMessageView::Search,
        MainMessageView::Files,
        MainMessageView::Saved,
    ] {
        assert_eq!(
            message_title_profile_action(view, false, false, Some(&direct_message)),
            None
        );
    }
}

#[test]
fn profile_completion_requires_visible_matching_request() {
    assert!(accepts_user_profile_completion(true, Some("U123"), "U123"));
    assert!(!accepts_user_profile_completion(
        false,
        Some("U123"),
        "U123"
    ));
    assert!(!accepts_user_profile_completion(true, None, "U123"));
    assert!(!accepts_user_profile_completion(true, Some("U456"), "U123"));
}

#[test]
fn sidebar_context_menu_opens_from_standard_keyboard_shortcuts() {
    assert!(sidebar_context_menu_key(
        gtk::gdk::Key::Menu,
        gtk::gdk::ModifierType::empty(),
    ));
    assert!(sidebar_context_menu_key(
        gtk::gdk::Key::F10,
        gtk::gdk::ModifierType::SHIFT_MASK,
    ));
    assert!(!sidebar_context_menu_key(
        gtk::gdk::Key::F10,
        gtk::gdk::ModifierType::empty(),
    ));
}

#[test]
fn conversation_pane_image_paste_targets_the_originating_pane() {
    let control = gtk::gdk::ModifierType::CONTROL_MASK;
    assert_eq!(
        conversation_pane_image_paste_target(
            ConversationPanePasteFocus::MainPane,
            true,
            gtk::gdk::Key::v,
            control,
        ),
        Some(ComposerTarget::Message)
    );
    assert_eq!(
        conversation_pane_image_paste_target(
            ConversationPanePasteFocus::ThreadPane,
            true,
            gtk::gdk::Key::v,
            control,
        ),
        Some(ComposerTarget::Thread)
    );
}

#[test]
fn conversation_pane_image_paste_excludes_inputs_and_unrelated_widgets() {
    let control = gtk::gdk::ModifierType::CONTROL_MASK;
    for focus in [
        ConversationPanePasteFocus::Composer,
        ConversationPanePasteFocus::TextInput,
        ConversationPanePasteFocus::Outside,
    ] {
        assert_eq!(
            conversation_pane_image_paste_target(focus, true, gtk::gdk::Key::v, control),
            None
        );
    }
}

#[test]
fn conversation_pane_image_paste_preserves_normal_paste_shortcuts() {
    let control = gtk::gdk::ModifierType::CONTROL_MASK;
    let main = ConversationPanePasteFocus::MainPane;
    assert_eq!(
        conversation_pane_image_paste_target(main, false, gtk::gdk::Key::v, control),
        None
    );
    assert_eq!(
        conversation_pane_image_paste_target(
            main,
            true,
            gtk::gdk::Key::v,
            control | gtk::gdk::ModifierType::SHIFT_MASK,
        ),
        None
    );
    assert_eq!(
        conversation_pane_image_paste_target(main, true, gtk::gdk::Key::c, control,),
        None
    );
}

#[test]
fn screenshot_staging_names_are_safe_png_files() {
    let first = screenshot_filename();

    assert!(first.starts_with("Screenshot-"));
    assert!(first.ends_with(".png"));
    assert!(!first.contains('/'));
}

#[test]
fn workspace_navigation_selection_follows_authoritative_main_view() {
    assert_eq!(
        workspace_navigation_selection(MainMessageView::Conversation),
        Some(WorkspaceNavigationSelection::Messages)
    );
    assert_eq!(
        workspace_navigation_selection(MainMessageView::Threads),
        Some(WorkspaceNavigationSelection::Threads)
    );
    assert_eq!(
        workspace_navigation_selection(MainMessageView::Files),
        Some(WorkspaceNavigationSelection::Files)
    );
    assert_eq!(
        workspace_navigation_selection(MainMessageView::Saved),
        Some(WorkspaceNavigationSelection::Saved)
    );
    assert_eq!(
        workspace_navigation_selection(MainMessageView::Placeholder),
        None
    );
    assert_eq!(
        workspace_navigation_selection(MainMessageView::Search),
        None
    );
}

#[test]
fn messages_keeps_a_conversation_that_activity_only_covered() {
    // Back from Activity: the conversation (and its thread pane) stays.
    assert_eq!(
        messages_return(MainMessageView::Conversation, Some("C1")),
        MessagesReturn::Keep
    );
    // Back from a view that replaced the conversation: reopen it.
    for main_view in [
        MainMessageView::Threads,
        MainMessageView::Files,
        MainMessageView::Saved,
        MainMessageView::Search,
        MainMessageView::Placeholder,
    ] {
        assert_eq!(
            messages_return(main_view, Some("C1")),
            MessagesReturn::Reopen("C1".to_string())
        );
    }
    assert_eq!(
        messages_return(MainMessageView::Conversation, None),
        MessagesReturn::Placeholder
    );
}

#[test]
fn the_activity_sidebar_owns_the_rail_selection_whatever_the_main_view() {
    for main_view in [
        MainMessageView::Conversation,
        MainMessageView::Threads,
        MainMessageView::Search,
        MainMessageView::Placeholder,
    ] {
        assert_eq!(
            navigation_selection(SidebarMode::Activity, main_view),
            Some(WorkspaceNavigationSelection::Activity)
        );
    }
    assert_eq!(
        navigation_selection(SidebarMode::Conversations, MainMessageView::Threads),
        Some(WorkspaceNavigationSelection::Threads)
    );
    assert_eq!(
        WorkspaceNavigationSelection::from_toggle_name("activity"),
        Some(WorkspaceNavigationSelection::Activity)
    );
    assert_eq!(
        WorkspaceNavigationSelection::Activity.toggle_name(),
        "activity"
    );
}

#[test]
fn activity_invalidation_has_its_own_bit() {
    let others = [
        UiInvalidations::SIDEBAR,
        UiInvalidations::MAIN,
        UiInvalidations::THREAD,
        UiInvalidations::TITLE,
        UiInvalidations::PICKER,
        UiInvalidations::PEOPLE_PICKER,
        UiInvalidations::COMPLETION,
    ]
    .into_iter()
    .fold(UiInvalidations::default(), |all, bit| all | bit);
    assert!(!others.contains(UiInvalidations::ACTIVITY));
    assert_eq!(UiInvalidations::ACTIVITY.0, 0x80);
}

#[test]
fn perf_guard_activity_closed_view_queues_no_rebuild() {
    // `queue_activity_refresh` asks the gate first: a sidebar that shows the
    // conversations only marks the list stale, and showing it rebuilds once.
    let mut gate = PickerRefreshGate::default();
    let mut pending = UiInvalidations::default();
    for _ in 0..100 {
        if gate.request(false) {
            pending.insert(UiInvalidations::ACTIVITY);
        }
    }
    assert!(pending.is_empty());
    assert!(gate.shown(), "the stale list rebuilds when it is shown");
    assert!(!gate.shown());
}

#[test]
fn perf_guard_activity_event_burst_queues_one_rebuild() {
    let mut gate = PickerRefreshGate::default();
    let mut pending = UiInvalidations::default();
    let schedules = (0..100)
        .filter(|_| gate.request(true) && pending.insert(UiInvalidations::ACTIVITY))
        .count();
    assert_eq!(schedules, 1, "one frame callback for the whole burst");
    assert!(pending.take().contains(UiInvalidations::ACTIVITY));
    assert!(pending.is_empty());
}

#[test]
fn perf_guard_activity_rebuilds_only_come_from_the_frame_flush() {
    let source = include_str!("../window.rs");
    assert_eq!(
        source.matches("self.rebuild_activity()").count(),
        1,
        "only flush_ui_invalidations may rebuild the Activity list; queue \
         UiInvalidations::ACTIVITY through queue_activity_refresh instead"
    );
}

#[test]
fn composer_is_only_visible_for_conversations() {
    assert!(workspace_composer_visible(MainMessageView::Conversation));
    for view in [
        MainMessageView::Placeholder,
        MainMessageView::Threads,
        MainMessageView::Search,
        MainMessageView::Files,
        MainMessageView::Saved,
    ] {
        assert!(!workspace_composer_visible(view));
    }
}

#[test]
fn window_template_preserves_adaptive_and_accessible_boundaries() {
    let template = include_str!("../window.ui");

    for required in [
        "AdwNavigationSplitView\" id=\"workspace_split",
        "AdwOverlaySplitView\" id=\"thread_split",
        "AdwPasswordEntryRow\" id=\"xoxc_token_entry",
        "AdwPasswordEntryRow\" id=\"xoxd_token_entry",
        "AdwToggleGroup\" id=\"navigation_toggle_group",
        "<property name=\"name\">messages</property>",
        "<property name=\"name\">threads</property>",
        "<property name=\"name\">files</property>",
        "<property name=\"name\">saved</property>",
        "GtkSwitch\" id=\"sidebar_unread_filter_switch",
        "Show Only Unread Conversations",
        "GtkLabel\" id=\"message_status_label",
        "AdwToggleGroup\" id=\"conversation_tab_bar",
        "GtkStack\" id=\"conversation_view_stack",
        "<property name=\"name\">canvas</property>",
        "GtkStack\" id=\"canvas_state_stack",
        "AdwStatusPage\" id=\"canvas_status_page",
    ] {
        assert!(
            template.contains(required),
            "missing window contract {required}"
        );
    }

    let message_status = template
        .split_once("GtkLabel\" id=\"message_status_label\"")
        .and_then(|(_, rest)| rest.split_once("</object>"))
        .map(|(object, _)| object)
        .expect("message status label should be a complete template object");
    assert!(message_status.contains("<property name=\"accessible-role\">status</property>"));

    let message_title_stack = template
        .find("GtkStack\" id=\"message_title_stack\"")
        .expect("message title should have passive and profile-action modes");
    let message_title = template
        .find("AdwWindowTitle\" id=\"message_title\"")
        .expect("message title should keep a passive presentation");
    let message_title_button = template
        .find("GtkButton\" id=\"message_title_button\"")
        .expect("DM title should have a profile button");
    let message_title_action = template
        .find("AdwWindowTitle\" id=\"message_title_action\"")
        .expect("profile button should preserve title and subtitle layout");
    assert!(message_title_stack < message_title);
    assert!(message_title < message_title_button);
    assert!(message_title_button < message_title_action);
    let message_title_lock = template
        .find("GtkImage\" id=\"message_title_lock\"")
        .expect("title button should contain lock image for private channels");
    assert!(message_title_button < message_title_lock);
    assert!(message_title_lock < message_title_action);
    let title_lock_contract = template[message_title_lock..]
        .split_once("</object>")
        .map(|(object, _)| object)
        .expect("message title lock should be a complete template object");
    assert!(title_lock_contract.contains("channel-secure-symbolic"));
    assert!(title_lock_contract.contains("<property name=\"visible\">False</property>"));
    assert!(title_lock_contract
        .contains("<property name=\"tooltip-text\" translatable=\"yes\">Private</property>"));
    let title_button_contract = &template[message_title_button..message_title_action];
    assert!(title_button_contract.contains("<class name=\"flat\"/>"));
    assert!(!title_button_contract.contains("accessible-role"));
    let title_action_contract = template[message_title_action..]
        .split_once("</object>")
        .map(|(object, _)| object)
        .expect("profile button title should be a complete template object");
    assert!(title_action_contract.starts_with("AdwWindowTitle\" id=\"message_title_action\""));
    assert!(title_action_contract
        .contains("<property name=\"accessible-role\">presentation</property>"));

    let status_action = template
        .find("<attribute name=\"action\">win.change-status</attribute>")
        .expect("workspace menu should expose the status dialog");
    let new_message_action = template
        .find("<attribute name=\"action\">win.new-message</attribute>")
        .expect("workspace menu should expose new message");
    assert!(status_action < new_message_action);
}

#[test]
fn both_composers_host_the_complete_rich_formatting_bar() {
    let template = include_str!("../window.ui");
    for host in ["message_format_toolbar", "thread_format_toolbar"] {
        assert!(template.contains(host), "missing composer toolbar {host}");
    }
    for breakpoint in ["message_format_breakpoint", "thread_format_breakpoint"] {
        assert!(
            template.contains(&format!("AdwBreakpointBin\" id=\"{breakpoint}")),
            "missing responsive composer toolbar {breakpoint}"
        );
    }
    for overflow in ["message_format_overflow", "thread_format_overflow"] {
        assert!(
            template.contains(overflow),
            "missing toolbar overflow {overflow}"
        );
    }
    assert!(!template.contains("GtkFlowBox\" id=\"message_format_toolbar"));
    assert!(!template.contains("GtkFlowBox\" id=\"thread_format_toolbar"));

    assert_eq!(
        composer_format_controls()
            .iter()
            .map(|control| control.accessible_name)
            .collect::<Vec<_>>(),
        vec![
            "Bold",
            "Italic",
            "Underline",
            "Strikethrough",
            "Inline code",
            "Bulleted list",
            "Numbered list",
            "Quote",
            "Code block",
        ]
    );

    let source = include_str!("../window.rs");
    let setup = source
        .split_once("fn setup_composer_toolbar")
        .and_then(|(_, source)| source.split_once("fn insert_composer_emoji"))
        .map(|(source, _)| source)
        .expect("composer toolbar setup should be bounded");
    assert!(setup.contains("connect_changed"));
    assert!(!setup.contains("idle_add_local_once"));
    assert!(setup.contains("configure_composer_format_control"));
}

#[test]
fn composer_tools_follow_submission_edit_and_draft_state() {
    let source = include_str!("../window.rs");
    let body = source
        .split_once("fn refresh_composer_tool_sensitivity")
        .and_then(|(_, rest)| rest.split_once("fn refresh_composer_placeholders"))
        .map(|(body, _)| body)
        .expect("tool sensitivity should be bounded");
    assert!(body.contains("thread_broadcast_check.set_sensitive(idle && !editing)"));
    for control in ["toggle", "emoji", "mention"] {
        assert!(body.contains(&format!("{control}.set_sensitive(idle)")));
    }
    let submission = source
        .split_once("fn set_message_edit_submission_state")
        .and_then(|(_, rest)| rest.split_once("fn sync_message_edit_presentation"))
        .map(|(body, _)| body)
        .expect("submission state should be bounded");
    assert!(submission.contains("refresh_composer_tool_sensitivity(target)"));
    assert!(source.contains("connect_preedit_changed"));
    assert!(source.contains("surface.connect_layout"));
}

#[test]
fn composer_format_controls_are_square_and_overflow_at_exact_width() {
    assert_eq!(COMPOSER_FORMAT_CONTROL_SIZE, 34);
    assert_eq!(composer_format_toolbar_width(0), 0);
    assert_eq!(composer_format_toolbar_width(1), 34);
    assert_eq!(composer_format_toolbar_width(6), 214);
    assert_eq!(composer_format_toolbar_width(10), 358);

    let source = include_str!("../window.rs");
    let sizing = source
        .split_once("fn configure_composer_format_control")
        .and_then(|(_, source)| source.split_once("fn configure_composer_format_menu_control"))
        .map(|(source, _)| source)
        .expect("composer control sizing should be bounded");
    assert!(sizing.contains("set_size_request("));
    assert_eq!(sizing.matches("COMPOSER_FORMAT_CONTROL_SIZE").count(), 2);
    assert!(sizing.contains("composer-format-control"));

    let css = source
        .split_once("fn ensure_composer_format_control_css")
        .and_then(|(_, source)| source.split_once("fn setup_composer_toolbar"))
        .map(|(source, _)| source)
        .expect("composer control CSS setup should be bounded");
    assert!(css.contains("COMPOSER_FORMAT_CONTROL_CSS"));
    assert!(css.contains("style_context_add_provider_for_display"));

    let setup = source
        .split_once("fn setup_composer_toolbar")
        .and_then(|(_, source)| source.split_once("fn insert_composer_emoji"))
        .map(|(source, _)| source)
        .expect("composer toolbar setup should be bounded");
    assert!(setup.contains("composer_format_toolbar_width(compact_control_count)"));
    assert!(setup.contains("composer_format_toolbar_width(full_control_count)"));
    assert!(setup.contains("adw::LengthUnit::Px"));
}

#[test]
fn composer_attachments_stage_in_both_panes_and_submit_as_one_batch() {
    let template = include_str!("../window.ui");
    for required in [
        "message_attachment_previews",
        "thread_attachment_previews",
        "thread_upload_button",
        "thread_upload_progress",
    ] {
        assert!(
            template.contains(required),
            "missing attachment UI {required}"
        );
    }

    let message_composer = template
        .find("GtkBox\" id=\"message_composer")
        .expect("message composer should exist");
    let message_previews = template
        .find("GtkFlowBox\" id=\"message_attachment_previews")
        .expect("message attachment previews should exist");
    let message_entry = template
        .find("GtkTextView\" id=\"message_entry")
        .expect("message entry should exist");
    assert!(message_composer < message_previews && message_previews < message_entry);

    let thread_pane = template
        .find("GtkBox\" id=\"thread_pane")
        .expect("thread pane should exist");
    let thread_previews = template
        .find("GtkFlowBox\" id=\"thread_attachment_previews")
        .expect("thread attachment previews should exist");
    let thread_entry = template
        .find("GtkTextView\" id=\"thread_entry")
        .expect("thread entry should exist");
    assert!(thread_pane < thread_previews && thread_previews < thread_entry);

    let source = include_str!("../window.rs");
    let chooser = source
        .split_once("fn choose_file_for_upload")
        .and_then(|(_, source)| source.split_once("fn connect_image_paste"))
        .map(|(source, _)| source)
        .expect("attachment chooser should be bounded");
    assert!(chooser.contains("stage_composer_attachment"));
    assert!(!chooser.contains("RuntimeCommand::UploadFile"));

    let submit = source
        .split_once("fn post_current_message")
        .and_then(|(_, source)| source.split_once("fn choose_file_for_upload"))
        .map(|(source, _)| source)
        .expect("composer submission should be bounded");
    assert!(submit.contains("RuntimeCommand::UploadFiles"));
}

#[test]
fn composer_success_state_starts_only_after_runtime_admission() {
    let source = include_str!("../window.rs");
    let submit = source
        .split_once("fn submit_composer")
        .and_then(|(_, source)| source.split_once("fn choose_file_for_upload"))
        .map(|(source, _)| source)
        .expect("composer submission should be bounded");

    let slash_admission = submit
        .find("if !self.send_command(RuntimeCommand::ExecuteSlashCommand")
        .expect("slash command execution should check runtime admission");
    let post_admission = submit
        .find("if !self.send_command(RuntimeCommand::PostMessage")
        .expect("message posting should check runtime admission");
    let upload_admission = submit
        .find("if !self.send_command(RuntimeCommand::UploadFiles")
        .expect("file uploading should check runtime admission");
    let upload_progress = submit
        .find("progress.set_visible(true)")
        .expect("admitted upload should reveal progress");

    let slash_branch = &submit[slash_admission..post_admission];
    assert!(slash_branch.contains("self.set_composer_submission_sensitive(target, false)"));

    let post_branch = &submit[post_admission..upload_admission];
    assert!(post_branch.contains("self.set_composer_submission_sensitive(target, false)"));

    assert!(upload_admission < upload_progress);
}

#[test]
fn completed_upload_hides_and_resets_progress() {
    let source = include_str!("../window.rs");
    let completed = source
        .split_once("RuntimeEventKind::FileUploaded")
        .and_then(|(_, source)| source.split_once("log_performance"))
        .map(|(source, _)| source)
        .expect("completed upload handler should be bounded");

    assert!(completed.contains("upload_progress.set_visible(false)"));
    assert!(completed.contains("upload_progress.set_fraction(0.0)"));
    assert!(!completed.contains("set_text(Some(\"Upload complete\"))"));
}

#[test]
fn composer_is_a_card_with_auto_height_and_no_resize_handle() {
    let template = include_str!("../window.ui");
    for required in [
        "GtkRevealer\" id=\"message_format_revealer",
        "GtkRevealer\" id=\"thread_format_revealer",
        "GtkToggleButton\" id=\"message_format_toggle",
        "GtkToggleButton\" id=\"thread_format_toggle",
        "GtkButton\" id=\"message_emoji_button",
        "GtkButton\" id=\"message_mention_button",
        "GtkButton\" id=\"thread_emoji_button",
        "GtkButton\" id=\"thread_mention_button",
        "GtkCheckButton\" id=\"thread_broadcast_check",
        "GtkLabel\" id=\"message_placeholder",
        "GtkLabel\" id=\"thread_placeholder",
        "GtkScrolledWindow\" id=\"message_scrolled_window",
        "GtkScrolledWindow\" id=\"thread_scrolled_window",
        "class name=\"composer-card\"",
        "property name=\"propagate-natural-height\">True",
    ] {
        assert!(
            template.contains(required),
            "missing composer card UI {required}"
        );
    }
    assert!(!template.contains("slash_button"));
    assert!(!template.contains("composer_resize_handle"));
    assert!(!template.contains("composer-resize-handle"));

    let revealer = template
        .find("id=\"message_format_revealer")
        .expect("format revealer should exist");
    let toolbar = template
        .find("id=\"message_format_toolbar")
        .expect("format toolbar should exist");
    let entry = template
        .find("id=\"message_entry")
        .expect("message entry should exist");
    assert!(revealer < toolbar && toolbar < entry);

    assert_eq!(COMPOSER_MIN_CONTENT_HEIGHT, 34);
    assert_eq!(COMPOSER_FALLBACK_MAX_HEIGHT, 132);
    assert!(COMPOSER_FORMAT_CONTROL_CSS.contains(".composer-card:focus-within"));
    assert!(!COMPOSER_FORMAT_CONTROL_CSS.contains("composer-resize-handle"));

    let source = include_str!("../window.rs");
    assert!(!source.contains(concat!("fn setup_single", "_composer_resizing")));
    assert!(!source.contains(concat!("fn reset_all", "_composer_heights")));

    let cap = source
        .split_once("fn update_composer_max_heights")
        .and_then(|(_, source)| source.split_once("fn composer_attachments"))
        .map(|(source, _)| source)
        .expect("composer height cap should be bounded");
    assert!(cap.contains("* 2 / 3"));
    assert!(cap.contains("max_content_height() != cap"));
}

#[test]
fn submit_composer_validates_slash_commands_before_posting() {
    let source = include_str!("../window.rs");
    let submit = source
        .split_once("fn submit_composer")
        .and_then(|(_, source)| source.split_once("fn choose_file_for_upload"))
        .map(|(source, _)| source)
        .expect("composer submission should be bounded");

    let slash_check = submit
        .find("validate_slash_command(&draft.text)")
        .expect("composer submission should validate slash commands");
    let post_admission = submit
        .find("if !self.send_command(RuntimeCommand::PostMessage")
        .expect("message posting should check runtime admission");

    assert!(slash_check < post_admission);
}

#[test]
fn submit_composer_dispatches_supported_slash_commands_via_runtime() {
    let source = include_str!("../window.rs");
    let submit = source
        .split_once("fn submit_composer")
        .and_then(|(_, source)| source.split_once("fn choose_file_for_upload"))
        .map(|(source, _)| source)
        .expect("composer submission should be bounded");

    let slash_dispatch = submit
        .find("if !self.send_command(RuntimeCommand::ExecuteSlashCommand")
        .expect("slash command execution should check runtime admission");
    let post_admission = submit
        .find("if !self.send_command(RuntimeCommand::PostMessage")
        .expect("message posting should check runtime admission");

    assert!(slash_dispatch < post_admission);
    assert!(submit.contains("Executing /"));

    let event_handling = source
        .split_once("RuntimeEventKind::SlashCommandExecuted")
        .and_then(|(_, source)| source.split_once("RuntimeEventKind::MessageUpdateCompleted"))
        .map(|(source, _)| source)
        .expect("slash command event handler should be bounded");

    assert!(event_handling.contains("complete_submitted_draft"));
    assert!(event_handling.contains("set_composer_submission_sensitive"));
}

#[test]
fn thread_sidebar_resize_follows_end_edge_and_clamps() {
    assert_eq!(
        resized_end_sidebar_fraction(400.0, -100.0, 1_000.0),
        Some(0.5)
    );
    assert_eq!(
        resized_end_sidebar_fraction(400.0, 100.0, 1_000.0),
        Some(0.3)
    );
    assert_eq!(
        resized_end_sidebar_fraction(400.0, -1_000.0, 1_000.0),
        Some(THREAD_PANE_MAX_FRACTION)
    );
    assert_eq!(
        resized_end_sidebar_fraction(400.0, 1_000.0, 1_000.0),
        Some(0.2)
    );
    assert_eq!(
        resized_end_sidebar_fraction(THREAD_PANE_MAX_FRACTION * 1_000.0, 0.0, 1_000.0,),
        Some(THREAD_PANE_MAX_FRACTION)
    );
    assert_eq!(resized_end_sidebar_fraction(400.0, 0.0, 0.0), None);
}

#[test]
fn recent_reaction_history_keeps_duplicates_and_latest_uses_up_to_limit() {
    let limit = config::RECENT_REACTION_HISTORY_LIMIT;
    let existing = (0..limit)
        .map(|index| format!("emoji_{index}"))
        .collect::<Vec<_>>();
    let history =
        promoted_recent_reactions(existing.iter().map(String::as_str), existing[0].as_str());
    let mut expected = vec![existing[0].clone()];
    expected.extend(existing[..limit - 1].iter().cloned());

    assert_eq!(history, expected);
    assert_eq!(history.len(), limit);
}

#[test]
fn bot_avatar_requests_deduplicate_and_refresh_only_matching_messages() {
    let mut bot = SlackMessage {
        ts: "1".into(),
        bot_id: Some("B123".into()),
        ..Default::default()
    };
    bot.refresh_canonical_content();
    let mut other = bot.clone();
    other.ts = "2".into();
    let messages = [bot, other, SlackMessage::default()];
    let requests = message_image_asset_requests(&messages, &HashMap::new(), &HashMap::new());
    assert_eq!(
        requests,
        vec![("bot-avatar:B123".into(), "bot-avatar:B123".into())]
    );
    assert_eq!(
        messages_showing_image_asset(
            &messages,
            &HashMap::new(),
            |k| k == "bot-avatar:B123",
            &HashSet::new()
        ),
        HashSet::from(["1".into(), "2".into()])
    );
}

#[test]
fn bot_without_an_icon_requests_and_follows_the_slackbot_picture() {
    let mut bot = SlackMessage {
        ts: "1".into(),
        bot_id: Some("B123".into()),
        ..Default::default()
    };
    bot.refresh_canonical_content();
    let person = SlackMessage {
        ts: "2".into(),
        user: Some("U404".into()),
        ..Default::default()
    };
    let slackbot_url = "https://avatars.slack-edge.com/slackbot.png";
    let avatars = HashMap::from([("USLACKBOT".to_string(), slackbot_url.to_string())]);
    let messages = [bot, person];
    let keys = message_image_asset_requests(&messages, &avatars, &HashMap::new())
        .into_iter()
        .map(|(key, _)| key)
        .collect::<Vec<_>>();
    assert_eq!(keys, ["bot-avatar:B123", slackbot_url]);

    // Slackbot's picture arriving redraws the bot's row, not the person's.
    assert_eq!(
        messages_showing_image_asset(
            &messages,
            &HashMap::new(),
            |key| key == slackbot_url,
            &HashSet::from(["USLACKBOT".to_string()]),
        ),
        HashSet::from(["1".to_string()])
    );
}

#[test]
fn message_image_requests_include_each_cached_avatar_once() {
    let messages = [
        SlackMessage {
            user: Some("U123".to_string()),
            ..Default::default()
        },
        SlackMessage {
            user: Some("U123".to_string()),
            ..Default::default()
        },
    ];
    let avatar_url = "https://avatars.slack-edge.com/ada.png".to_string();
    let requests = message_image_asset_requests(
        &messages,
        &HashMap::from([("U123".to_string(), avatar_url.clone())]),
        &HashMap::new(),
    );

    assert_eq!(requests, vec![(avatar_url.clone(), avatar_url)]);
}

#[test]
fn message_image_requests_reject_oversized_source_keys() {
    let messages = [SlackMessage {
        user: Some("U123".to_string()),
        ..Default::default()
    }];
    let oversized_url = format!(
        "https://avatars.slack-edge.com/{}",
        "x".repeat(IMAGE_ASSET_SOURCE_MAX_BYTES)
    );

    assert!(message_image_asset_requests(
        &messages,
        &HashMap::from([("U123".to_string(), oversized_url)]),
        &HashMap::new(),
    )
    .is_empty());
}

#[test]
fn image_asset_request_collection_is_entry_bounded() {
    let mut requests = HashMap::new();
    for index in 0..=CONDUIT_ASSET_REGISTRY_MAX_ENTRIES {
        let key = format!("asset-{index}");
        retain_image_asset_request(&mut requests, Some((key.clone(), key)));
    }

    assert_eq!(requests.len(), CONDUIT_ASSET_REGISTRY_MAX_ENTRIES);
    assert!(!requests.contains_key(&format!("asset-{}", CONDUIT_ASSET_REGISTRY_MAX_ENTRIES)));
}

#[test]
fn message_image_requests_include_bot_and_attachment_images() {
    let bot_avatar = "https://avatars.slack-edge.com/bot.png".to_string();
    let attachment_image = "https://files.slack.com/request.png".to_string();
    let messages = [SlackMessage {
        bot_profile: Some(crate::models::SlackBotProfile {
            icons: Some(crate::models::SlackIcons {
                image_72: Some(bot_avatar.clone()),
                ..Default::default()
            }),
            ..Default::default()
        }),
        attachments: Some(vec![crate::models::SlackAttachment {
            image_url: Some(attachment_image.clone()),
            ..Default::default()
        }]),
        ..Default::default()
    }];

    assert_eq!(
        message_image_asset_requests::<SlackMessage>(&messages, &HashMap::new(), &HashMap::new()),
        vec![
            (bot_avatar.clone(), bot_avatar),
            (attachment_image.clone(), attachment_image),
        ]
    );
}

#[test]
fn external_attachment_images_are_requested_through_the_image_proxy() {
    let attachment = |url: &str| SlackMessage {
        attachments: Some(vec![crate::models::SlackAttachment {
            image_url: Some(url.to_string()),
            ..Default::default()
        }]),
        ..Default::default()
    };
    let external = "https://images.example.test/card.png";
    let requests = message_image_asset_requests::<SlackMessage>(
        &[attachment(external)],
        &HashMap::new(),
        &HashMap::new(),
    );
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, external);
    assert!(
        requests[0]
            .1
            .starts_with("https://slack-imgs.com/?c=1&o1=ro&url="),
        "{}",
        requests[0].1
    );
    for private in [
        "http://localhost/a.png",
        "https://10.0.0.1/a.png",
        "http://192.168.1.2/a.png",
    ] {
        assert!(
            message_image_asset_requests::<SlackMessage>(
                &[attachment(private)],
                &HashMap::new(),
                &HashMap::new()
            )
            .is_empty(),
            "{private}"
        );
    }
}

#[test]
fn canonical_link_unfurl_images_remain_native_asset_requests() {
    let image_url = "https://files.slack.com/files-pri/T123-F123/card.png".to_string();
    let message = crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
        "ts": "1710000000.000200",
        "attachments": [{
            "title": "Private preview",
            "image_url": image_url
        }]
    }))
    .into_message()
    .expect("message should normalize");
    let message = crate::slack_message_wire::normalize_cached_message(message);

    assert!(message.attachments.is_none());
    assert_eq!(
        message_image_asset_requests::<SlackMessage>(&[message], &HashMap::new(), &HashMap::new()),
        vec![(image_url.clone(), image_url)]
    );
}

/// The native renderer shows a download placeholder only for URLs it
/// expects to land; every such URL must actually be requested here.
#[test]
fn document_images_are_requested_exactly_when_the_renderer_waits_for_them() {
    let message = crate::slack_message_wire::normalize_cached_message(
        crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
            "ts": "1710000003.000100",
            "text": "mixed media",
            "blocks": [
                {"type": "image", "alt_text": "chart",
                 "image_url": "https://cdn.example.test/chart.png"},
                {"type": "image", "alt_text": "shot",
                 "image_url": "https://files.slack.com/files-pri/T1-F1/shot.png"},
                {"type": "context", "elements": [
                    {"type": "image", "alt_text": "icon",
                     "image_url": "https://a.slack-edge.com/icon.png"},
                    {"type": "image", "alt_text": "ext icon",
                     "image_url": "https://example.test/icon.png"},
                    {"type": "image", "alt_text": "local",
                     "image_url": "http://localhost/icon.png"}
                ]}
            ],
            "attachments": [
                {"title": "Site", "image_url": "https://example.test/og.png",
                 "footer_icon": "https://example.test/favicon.ico"},
                {"title": "GIF", "image_url": "https://media1.giphy.com/media/a/giphy.gif"}
            ]
        }))
        .into_message()
        .expect("message should normalize"),
    );
    let requests = message_image_asset_requests([&message], &HashMap::new(), &HashMap::new());
    let requested: HashSet<String> = requests.iter().map(|(key, _)| key.clone()).collect();
    let urls: Vec<&str> = message.document.image_urls().collect();
    assert_eq!(urls.len(), 8);

    // External images keep their original URL as cache key but are
    // fetched through the proxy; allowlisted ones are fetched directly.
    let fetch_for = |key: &str| {
        requests
            .iter()
            .find(|(candidate, _)| candidate == key)
            .map(|(_, fetch)| fetch.as_str())
    };
    assert_eq!(
        fetch_for("https://files.slack.com/files-pri/T1-F1/shot.png"),
        Some("https://files.slack.com/files-pri/T1-F1/shot.png")
    );
    let proxied = fetch_for("https://example.test/og.png").expect("og image requested");
    assert!(
        proxied.starts_with("https://slack-imgs.com/?c=1&o1=ro&url="),
        "{proxied}"
    );
    assert_eq!(fetch_for("http://localhost/icon.png"), None);

    for url in urls {
        let image = crate::rich_message::MessageImage::new(Some(url.to_string()), "", None);
        assert_eq!(
            crate::timeline_media::fetchable_url(&image).is_some(),
            requested.contains(url),
            "{url}"
        );
    }
}

#[test]
fn gif_file_requests_animated_thumbnail_instead_of_static_preview() {
    let animated_url = "https://files.slack.com/files-tmb/F1/animated-480.gif";
    let message: SlackMessage = serde_json::from_value(serde_json::json!({
        "ts": "1710000001.000200",
        "thread_ts": "1710000000.000100",
        "text": "shared a GIF",
        "files": [{
            "id": "F1",
            "mimetype": "image/gif",
            "url_private": "https://files.slack.com/files-pri/F1/original.gif",
            "thumb_480": "https://files.slack.com/files-tmb/F1/static-480.png",
            "thumb_480_gif": animated_url
        }]
    }))
    .unwrap();

    assert_eq!(
        message_image_asset_requests::<SlackMessage>(&[message], &HashMap::new(), &HashMap::new()),
        vec![(animated_url.to_string(), animated_url.to_string())]
    );
}

#[test]
fn custom_emoji_reactions_are_requested() {
    let emoji_url = "https://emoji.example.com/pepe-robot.png".to_string();
    let custom_emojis = HashMap::from([("pepe-robot".to_string(), emoji_url.clone())]);
    let message = SlackMessage {
        ts: "1710000002.000100".to_string(),
        reactions: Some(vec![crate::models::SlackReaction {
            name: Some(":pepe-robot:".to_string()),
            count: Some(1),
            ..Default::default()
        }]),
        ..Default::default()
    };

    assert_eq!(
        message_image_asset_requests::<SlackMessage>(&[message], &HashMap::new(), &custom_emojis),
        vec![(emoji_url.clone(), emoji_url)]
    );
}

#[test]
fn cached_canonical_image_remains_eligible_for_dom_asset_patch() {
    let image_url = "https://files.slack.com/files-pri/F1/animated.gif";
    let message = crate::slack_message_wire::normalize_cached_message(
        crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
            "ts": "1710000001.000200",
            "blocks": [{
                "type": "image",
                "slack_file": {"url": image_url},
                "alt_text": "shared a GIF"
            }]
        }))
        .into_message()
        .expect("GIF block should normalize"),
    );

    assert!(messages_use_image_asset(
        &[message],
        &HashMap::new(),
        |candidate| candidate == image_url
    ));
}

#[test]
fn forwarded_quote_files_feed_gallery_notifications_and_asset_requests() {
    let outer_url = "https://files.slack.com/files-pri/T1-FOUTER/download/outer.png";
    let quote_download = "https://files.slack.com/files-pri/T1-FQUOTE/download/quoted.png";
    let quote_preview = "https://files.slack.com/files-tmb/T1-FQUOTE/quoted_480.png";
    let video_download = "https://files.slack.com/files-pri/T1-FVID/download/clip.mp4";
    let video_poster = "https://files.slack.com/files-tmb/T1-FVID/poster.png";
    let video_motion = "https://files.slack.com/files-tmb/T1-FVID/motion.mp4";
    let gif_download = "https://files.slack.com/files-pri/T1-FGIF/download/anim.gif";
    let gif_preview = "https://files.slack.com/files-tmb/T1-FGIF/anim_480.gif";
    let gif_mp4 = "https://files.slack.com/files-tmb/T1-FGIF/gif.mp4";

    let forwarded_media = crate::slack_message_wire::normalize_cached_message(
        crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
            "ts": "1710000010.000100",
            "user": "U123",
            "text": "",
            "files": [{
                "id": "F_OUTER",
                "title": "Outer Photo",
                "mimetype": "image/png",
                "url_private_download": outer_url,
                "thumb_480": "https://files.slack.com/files-tmb/T1-FOUTER/outer_480.png"
            }],
            "attachments": [{
                "is_share": true,
                "fallback": "[no preview available]",
                "files": [
                    {
                        "id": "F_QUOTE",
                        "title": "Quoted Photo",
                        "mimetype": "image/png",
                        "url_private_download": quote_download,
                        "thumb_480": quote_preview
                    },
                    {
                        "id": "F_VID",
                        "title": "Quoted Clip",
                        "mimetype": "video/mp4",
                        "url_private_download": video_download,
                        "url_static_preview": video_poster,
                        "thumb_video": video_motion
                    },
                    {
                        "id": "F_GIF",
                        "title": "Quoted Reaction GIF",
                        "mimetype": "image/gif",
                        "url_private_download": gif_download,
                        "thumb_480_gif": gif_preview,
                        "thumb_video": gif_mp4
                    },
                    {
                        "id": "F_PDF",
                        "title": "Quoted Spec",
                        "mimetype": "application/pdf",
                        "url_private_download": "https://files.slack.com/files-pri/T1-FPDF/download/spec.pdf"
                    }
                ]
            }]
        }))
        .into_message()
        .expect("forwarded media message should normalize"),
    );
    assert!(forwarded_media.attachments.is_none());

    let gallery = media_gallery_items(&[Arc::new(forwarded_media.clone())]);
    assert_eq!(gallery.len(), 4);
    assert_eq!(gallery[0].url, outer_url);
    assert_eq!(gallery[0].name, "Outer Photo");
    assert_eq!(gallery[0].kind, MediaKind::Image);
    assert_eq!(gallery[1].url, quote_download);
    assert_eq!(gallery[1].name, "Quoted Photo");
    assert_eq!(gallery[1].kind, MediaKind::Image);
    assert_eq!(gallery[2].url, video_download);
    assert_eq!(gallery[2].name, "Quoted Clip");
    assert_eq!(gallery[2].kind, MediaKind::Video);
    assert_eq!(gallery[3].url, gif_download);
    assert_eq!(gallery[3].name, "Quoted Reaction GIF");
    assert_eq!(gallery[3].kind, MediaKind::Image);

    let requests = message_image_asset_requests::<SlackMessage>(
        &[forwarded_media],
        &HashMap::new(),
        &HashMap::new(),
    );
    assert!(
        requests.contains(&(quote_preview.to_string(), quote_preview.to_string())),
        "expected forwarded image preview in requests: {requests:?}"
    );
    assert!(
        requests.contains(&(video_poster.to_string(), video_poster.to_string())),
        "expected static video poster in requests: {requests:?}"
    );
    assert!(
        !requests.iter().any(|(key, _)| key == video_motion),
        "video with static preview should not request motion mp4: {requests:?}"
    );
    assert!(
        requests.contains(&(gif_preview.to_string(), gif_preview.to_string())),
        "expected animated gif preview in requests: {requests:?}"
    );
    assert!(
        !requests.iter().any(|(key, _)| key == gif_mp4),
        "gif with thumb_video must request gif preview rather than mp4: {requests:?}"
    );

    let textless_forward = crate::slack_message_wire::normalize_cached_message(
        crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
            "ts": "1710000010.000200",
            "user": "U123",
            "text": "",
            "attachments": [{
                "is_share": true,
                "fallback": "[no preview available]",
                "files": [{
                    "id": "F_ONLY",
                    "name": "handout.pdf",
                    "mimetype": "application/pdf"
                }]
            }]
        }))
        .into_message()
        .expect("textless file forward should normalize"),
    );
    assert_eq!(
        message_notification_body(Some(&textless_forward), &HashMap::new(), &HashMap::new())
            .as_deref(),
        Some("Shared a file")
    );
}

#[test]
fn message_user_ids_cover_author_mentions_and_reactions() {
    let message = SlackMessage {
        ts: "1710000000.000100".to_string(),
        user: Some("U1".to_string()),
        text: Some("hi <@U2|bob>".to_string()),
        reactions: Some(vec![crate::models::SlackReaction {
            name: Some("eyes".to_string()),
            users: Some(vec!["U3".to_string()]),
            ..Default::default()
        }]),
        ..Default::default()
    };
    let mut ids = HashSet::new();
    collect_message_user_ids::<SlackMessage>(&[message], &mut ids);
    let expected = ["U1", "U2", "U3"].map(String::from).into_iter().collect();
    assert_eq!(ids, expected);
}

#[test]
fn thread_root_user_ids_include_reply_users() {
    let root = SlackMessage {
        ts: "1710000000.000100".to_string(),
        user: Some("U1".to_string()),
        reply_users: Some(vec!["U4".to_string()]),
        ..Default::default()
    };
    let mut ids = HashSet::new();
    collect_thread_root_user_ids(&root, &mut ids);
    assert!(ids.contains("U1") && ids.contains("U4"));
}

#[test]
fn search_result_user_ids_include_author_and_mentions() {
    let result = SearchMatch {
        user: Some("U1".to_string()),
        text: Some("ping <@U9> and <@U8|al>".to_string()),
        ..Default::default()
    };
    let mut ids = HashSet::new();
    collect_search_result_user_ids(&result, &mut ids);
    let expected = ["U1", "U8", "U9"].map(String::from).into_iter().collect();
    assert_eq!(ids, expected);
}

#[test]
fn messages_showing_image_asset_lists_only_rows_using_the_key() {
    let emoji_url = "https://emoji.slack-edge.com/T1/party/abc.png".to_string();
    let custom_emojis = HashMap::from([("party".to_string(), emoji_url.clone())]);
    let message = |ts: &str, user: &str, text: &str| SlackMessage {
        ts: ts.to_string(),
        user: Some(user.to_string()),
        text: Some(text.to_string()),
        ..Default::default()
    };
    let messages = [
        message("1.0", "U1", "plain"),
        message("2.0", "U2", "party :party: time"),
        message("3.0", "U3", "plain"),
    ];
    let showing = |key: &str, users: &[&str]| {
        let users = users
            .iter()
            .map(ToString::to_string)
            .collect::<HashSet<_>>();
        messages_showing_image_asset::<SlackMessage>(
            &messages,
            &custom_emojis,
            |c| c == key,
            &users,
        )
    };

    assert_eq!(showing(&emoji_url, &[]), HashSet::from(["2.0".to_string()]));
    assert_eq!(
        showing("https://avatars.example/u3.png", &["U3"]),
        HashSet::from(["3.0".to_string()])
    );
    assert!(showing("https://example.com/unused.png", &[]).is_empty());

    // One pass serves a batch of arrived keys.
    let batch = HashSet::from([emoji_url.clone(), "https://avatars.example/u1.png".into()]);
    let users = HashSet::from(["U1".to_string()]);
    assert_eq!(
        messages_showing_image_asset::<SlackMessage>(
            &messages,
            &custom_emojis,
            |c| batch.contains(c),
            &users
        ),
        HashSet::from(["1.0".to_string(), "2.0".to_string()])
    );
}

#[test]
fn perf_guard_avatar_user_index_builds_once_per_avatar_map() {
    // An arriving avatar used to scan every user's avatar URL. The reverse
    // index is rebuilt only when the shared avatar map's `Arc` changes.
    let avatars = Arc::new(HashMap::from([
        ("U1".to_string(), "https://a/1.png".to_string()),
        ("U2".to_string(), "https://a/shared.png".to_string()),
        ("U3".to_string(), "https://a/shared.png".to_string()),
    ]));
    let mut index = AvatarUserIndex::default();
    for _ in 0..100 {
        let users = index.users_by_url(&avatars);
        assert_eq!(users.get("https://a/1.png"), Some(&vec!["U1".to_string()]));
        assert_eq!(users.get("https://a/shared.png").map(Vec::len), Some(2));
    }
    assert_eq!(index.builds, 1);

    let changed = Arc::new(HashMap::from([(
        "U1".to_string(),
        "https://a/new.png".to_string(),
    )]));
    assert!(index
        .users_by_url(&changed)
        .contains_key("https://a/new.png"));
    assert!(!index.users_by_url(&changed).contains_key("https://a/1.png"));
    assert_eq!(index.builds, 2);
}

#[test]
fn perf_guard_image_arrivals_are_batched_into_one_frame_flush() {
    // Each `ImageAssetLoaded` built up to three full render contexts (the
    // whole image map, the failed set and a GSettings read) and scanned all
    // avatars and messages. Arrivals now only record their key; the frame
    // flush handles the batch with one key-limited context.
    let patch = window_method_source("patch_image_asset");
    assert!(!patch.contains("message_html_context"));
    assert!(patch.contains("UiInvalidations::IMAGES"));
    let apply = window_method_source("apply_arrived_images");
    assert_eq!(apply.matches("self.image_asset_context(keys)").count(), 1);
    assert!(!apply.contains("self.message_html_context(None)"));
    assert!(!window_method_source("show_arrived_avatar").contains("message_html_context"));
}

#[test]
fn forward_message_payload_uses_permalink_when_visible() {
    let public_channel = SlackConversation {
        id: "C123".to_string(),
        name: Some("general".to_string()),
        is_channel: Some(true),
        is_private: Some(false),
        ..Default::default()
    };
    let msg = SlackMessage {
        ts: "1710000000.000100".to_string(),
        text: Some("Hello everyone".to_string()),
        ..Default::default()
    };

    // Forward from public channel to another conversation
    let (text, attachments) = build_forward_message_payload(ForwardMessageContext {
        source_channel_id: "C123",
        target_channel_id: "D456",
        message_ts: "1710000000.000100",
        source_message: Some(&msg),
        source_conversation: Some(&public_channel),
        workspace_url: Some("https://workspace.slack.com"),
        user_display_name: Some("Scott"),
        user_avatar_url: None,
    });

    assert_eq!(
        text,
        "https://workspace.slack.com/archives/C123/p1710000000000100"
    );
    assert!(attachments.is_none());

    // Forward to same channel
    let (same_text, same_attachments) = build_forward_message_payload(ForwardMessageContext {
        source_channel_id: "D789",
        target_channel_id: "D789",
        message_ts: "1710000000.000100",
        source_message: Some(&msg),
        source_conversation: None,
        workspace_url: Some("https://workspace.slack.com"),
        user_display_name: Some("Scott"),
        user_avatar_url: None,
    });
    assert_eq!(
        same_text,
        "https://workspace.slack.com/archives/D789/p1710000000000100"
    );
    assert!(same_attachments.is_none());
}

#[test]
fn forward_message_payload_formats_quote_attachment_when_not_visible() {
    let private_dm = SlackConversation {
        id: "D111".to_string(),
        name: Some("secret-chat".to_string()),
        is_im: Some(true),
        is_private: Some(true),
        ..Default::default()
    };
    let msg = SlackMessage {
        ts: "1710000000.000100".to_string(),
        text: Some("Private proposal details".to_string()),
        ..Default::default()
    };

    let (text, attachments) = build_forward_message_payload(ForwardMessageContext {
        source_channel_id: "D111",
        target_channel_id: "D222",
        message_ts: "1710000000.000100",
        source_message: Some(&msg),
        source_conversation: Some(&private_dm),
        workspace_url: Some("https://workspace.slack.com"),
        user_display_name: Some("Scott"),
        user_avatar_url: Some("https://avatar.url/pic.png"),
    });

    assert_eq!(
        text,
        "[Forwarded message from Scott]: Private proposal details"
    );
    assert!(attachments.is_some());
    let attachments_json: serde_json::Value =
        serde_json::from_str(&attachments.unwrap()).expect("valid JSON attachments");
    assert_eq!(
        attachments_json[0]["author_name"],
        serde_json::json!("Scott")
    );
    assert_eq!(
        attachments_json[0]["author_icon"],
        serde_json::json!("https://avatar.url/pic.png")
    );
    assert_eq!(
        attachments_json[0]["text"],
        serde_json::json!("Private proposal details")
    );
    assert_eq!(
        attachments_json[0]["footer"],
        serde_json::json!("Slack conversation in #secret-chat")
    );
    assert_eq!(
        attachments_json[0]["is_msg_unfurl"],
        serde_json::json!(true)
    );
}

#[test]
fn test_hex_to_rgba_conversion() {
    assert_eq!(
        hex_to_rgba("#1264A3", 0.15),
        Some("rgba(18, 100, 163, 0.15)".to_string())
    );
    assert_eq!(
        hex_to_rgba("#ffffff", 0.5),
        Some("rgba(255, 255, 255, 0.50)".to_string())
    );
    assert_eq!(hex_to_rgba("invalid", 0.15), None);
    assert_eq!(hex_to_rgba("#123", 0.15), None);
}

#[test]
fn test_cached_theme_json_roundtrip() {
    let theme = crate::slack::SidebarTheme {
        column_bg: "#123456".into(),
        menu_bg_hover: "#234567".into(),
        active_item: "#345678".into(),
        active_item_text: "#ffffff".into(),
        hover_item: "#456789".into(),
        text_color: "#dddddd".into(),
        active_presence: "#00ff00".into(),
        mention_badge: Some("#ff0000".into()),
        top_nav_bg: Some("#112233".into()),
        top_nav_text: Some("#eeeeee".into()),
    };
    let serialized = serde_json::to_string(&theme).expect("serialize theme");
    let deserialized: crate::slack::SidebarTheme =
        serde_json::from_str(&serialized).expect("deserialize theme");
    assert_eq!(theme, deserialized);
}

#[test]
fn completion_index_keys_change_on_every_user_group_and_channel_mutation() {
    let workspace = WorkspaceSessionState::default();
    let discovered_channels = StampedCell::<Arc<Vec<SlackConversation>>>::default();
    let channel = |id: &str| SlackConversation {
        id: id.to_string(),
        name: Some(id.to_lowercase()),
        ..SlackConversation::default()
    };
    let mention_key = || mention_index_key(&workspace);
    let channel_key = || channel_index_key(&discovered_channels, &workspace);

    let (mentions, channels) = (mention_key(), channel_key());
    assert_eq!(workspace.users.borrow().len(), 0);
    assert_eq!(mention_key(), mentions, "reading changes no key");
    assert_eq!(channel_key(), channels);

    let mut changed = mentions;
    let mut assert_changed = |key: [u64; 3], what: &str| {
        assert_ne!(key, changed, "{what} left the mention key unchanged");
        changed = key;
    };
    workspace
        .users
        .borrow_mut()
        .insert("U1".to_string(), SlackUser::default());
    assert_changed(mention_key(), "a known user");
    *workspace.user_directory.discovered_users.borrow_mut() = Arc::new(vec![SlackUser::default()]);
    assert_changed(mention_key(), "a discovered user");
    workspace.user_directory.apply_user_groups(Vec::new());
    assert_changed(mention_key(), "user groups");
    workspace.reset();
    assert_changed(mention_key(), "a session reset");

    let mut changed = channels;
    let mut assert_changed = |key: [u64; 2], what: &str| {
        assert_ne!(key, changed, "{what} left the channel key unchanged");
        changed = key;
    };
    Arc::make_mut(&mut discovered_channels.borrow_mut()).push(channel("C1"));
    assert_changed(channel_key(), "a discovered channel edited in place");
    *discovered_channels.borrow_mut() = Arc::default();
    assert_changed(channel_key(), "a replaced discovery snapshot");
    workspace
        .conversations
        .borrow_mut()
        .upsert_opened(channel("C2"));
    assert_changed(channel_key(), "a catalog conversation");
}

#[test]
fn perf_guard_window_loads_no_image_file_on_the_gtk_thread() {
    // GtkPicture's file loaders and gdk-pixbuf's `from_file` decode on the
    // calling thread. Workers decode instead (`timeline::cache::decode`).
    let source = include_str!("../window.rs");
    for forbidden in [
        "Picture::for_file",
        "Picture::for_filename",
        ".set_filename(",
        "Pixbuf::from_file",
        "Texture::from_file",
    ] {
        assert!(!source.contains(forbidden), "{forbidden} decodes in place");
    }
}

#[test]
fn perf_guard_closing_or_switching_media_drops_the_pending_image() {
    // Both paths must make the viewer's in-flight decode stale; the window
    // itself cannot be built without a display and an application.
    let source = include_str!("../window.rs");
    assert!(
        source.matches("viewer.image.clear()").count() >= 2,
        "load_current_media and close_media_viewer must clear the viewer image"
    );
}

#[test]
fn workspace_theme_css_resets_popover_label_colors_on_active_conversations() {
    let theme = crate::slack::SidebarTheme {
        column_bg: "#123456".into(),
        menu_bg_hover: "#234567".into(),
        active_item: "#345678".into(),
        active_item_text: "#ffffff".into(),
        hover_item: "#456789".into(),
        text_color: "#dddddd".into(),
        active_presence: "#00ff00".into(),
        mention_badge: Some("#ff0000".into()),
        top_nav_bg: Some("#112233".into()),
        top_nav_text: Some("#eeeeee".into()),
    };
    let css = workspace_theme_css(&theme);
    assert!(
        css.contains(".conduit-themed-sidebar .sidebar-row-content.active-conversation popover label { color: inherit; }"),
        "active conversation context menu popover labels must inherit parent button color, not active_item_text"
    );
    assert!(
        css.contains(".conduit-themed-sidebar .sidebar-row-content.active-conversation popover button.destructive-action label { color: @destructive_color; }"),
        "active conversation destructive action buttons must keep @destructive_color"
    );
}

#[test]
fn document_and_attachment_footer_custom_emojis_request_and_match_assets() {
    let section_url = "https://emoji.slack-edge.com/T1/partyblob/blob.png".to_string();
    let footer_url = "https://emoji.slack-edge.com/T1/shipit/ship.png".to_string();
    let custom_emojis = HashMap::from([
        ("partyblob".to_string(), section_url.clone()),
        ("shipit".to_string(), footer_url.clone()),
    ]);
    let msg = crate::slack_message_wire::SlackMessageWire::from_value(serde_json::json!({
        "ts": "1710000000.000100",
        "user": "U1",
        "text": "generic notification fallback",
        "blocks": [{
            "type": "section",
            "text": { "type": "mrkdwn", "text": "See https://example.com :partyblob:" }
        }],
        "attachments": [{
            "footer": "at 12:30 :shipit:"
        }]
    }))
    .into_message()
    .expect("normalize wire message");

    let requests =
        message_image_asset_requests(std::slice::from_ref(&msg), &HashMap::new(), &custom_emojis);
    let requested_urls: HashSet<String> = requests.into_iter().map(|(_, url)| url).collect();
    assert!(requested_urls.contains(&section_url));
    assert!(requested_urls.contains(&footer_url));

    let affected = messages_showing_image_asset(
        std::slice::from_ref(&msg),
        &custom_emojis,
        |key| key == footer_url,
        &HashSet::new(),
    );
    assert!(affected.contains(&msg.ts));
}

#[test]
fn replace_custom_emojis_and_control_actions_guard_invalidation_and_refresh_paths() {
    let replace_body = window_method_source("replace_custom_emojis");
    assert!(
        replace_body.contains("**self.imp().custom_emojis.borrow() == emojis"),
        "replace_custom_emojis must short-circuit when the catalog is unchanged"
    );
    for expected in [
        "UiInvalidations::MAIN",
        "UiInvalidations::THREAD",
        "UiInvalidations::SIDEBAR",
        "self.queue_activity_refresh()",
    ] {
        assert!(
            replace_body.contains(expected),
            "replace_custom_emojis must schedule {expected}"
        );
    }

    let handle_body = window_method_source("handle_timeline_action");
    assert!(
        handle_body.contains("self.selected_thread_target()"),
        "ExecuteControlAction must fall back to selected_thread_target when visible_channel_id is absent"
    );

    let execute_body = window_method_source("execute_control_action");
    assert!(
        execute_body
            .matches("self.refresh_message_rows(ts)")
            .count()
            >= 4,
        "execute_control_action must re-enable controls on every early return"
    );
}

/// Tests that create GTK widgets. They run only when
/// `CONDUIT_GRAPHICAL_TESTS` is set (see `run_gtk_test`).
pub(super) mod graphical {
    use super::*;
    use crate::timeline::cache::decode;
    use crate::timeline::tests::{
        pump_until, run_gtk_test, save_test_image, wait_for, ManualDecodes, TempTestDir,
    };

    /// Runs `ViewerImage::load` with a recorder for its outcomes.
    fn load_viewer_image(image: &ViewerImage, path: &Path) -> Rc<RefCell<Vec<Result<(), String>>>> {
        let outcomes = Rc::new(RefCell::new(Vec::new()));
        let sink = outcomes.clone();
        image.load(path, move |result| sink.borrow_mut().push(result));
        outcomes
    }

    fn viewer_window(image: &ViewerImage) -> gtk::Window {
        let window = gtk::Window::new();
        window.set_default_size(300, 200);
        window.set_child(Some(&image.picture));
        window.present();
        window
    }

    #[test]
    fn screenshot_png_is_written_from_a_worker_thread() {
        run_gtk_test(|| {
            let dir = TempTestDir::new("screenshot");
            let directory = dir.path().join("staging");
            let path = directory.join("shot.png");
            let pixels = glib::Bytes::from_owned(vec![0xffu8; 4 * 4 * 4]);
            let texture: gtk::gdk::Texture =
                gtk::gdk::MemoryTexture::new(4, 4, gtk::gdk::MemoryFormat::R8g8b8a8, &pixels, 16)
                    .upcast();
            let written = std::thread::spawn({
                let path = path.clone();
                move || write_screenshot_png(&texture, &directory, &path)
            })
            .join()
            .expect("worker thread");
            assert!(written.is_ok());
            let bytes = std::fs::read(&path).expect("screenshot file");
            assert!(bytes.starts_with(b"\x89PNG"));
        });
    }

    #[test]
    fn perf_guard_viewer_image_decodes_off_the_gtk_thread() {
        run_gtk_test(|| {
            let _ = adw::init();
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-image");
            let path = dir.path().join("photo.png");
            save_test_image(&path, "png", 90, 60);
            let image = ViewerImage::new();
            let window = viewer_window(&image);
            let before = crate::debug::IMAGE_DECODES.get();
            let outcomes = load_viewer_image(&image, &path);
            assert_eq!(
                crate::debug::IMAGE_DECODES.get() - before,
                0,
                "the viewer must leave its decode to a worker"
            );
            assert_eq!(decodes.0.running().len(), 1);
            assert!(outcomes.borrow().is_empty(), "nothing to show yet");
            assert_eq!(image.natural_size(), (0, 0));

            decodes.finish_all();
            assert_eq!(*outcomes.borrow(), vec![Ok(())]);
            assert_eq!(image.natural_size(), (90, 60));
            // Shown at the size the zoom asks for.
            image.set_display_size((45, 30));
            wait_for(
                5000,
                "the picture to lay out at the zoomed size",
                || format!("{}x{}", image.picture.width(), image.picture.height()),
                || (image.picture.width(), image.picture.height()) == (45, 30),
            );
            // Decoded once, so showing it again needs no worker.
            let again = load_viewer_image(&image, &path);
            assert_eq!(*again.borrow(), vec![Ok(())]);
            assert!(decodes.0.running().is_empty());
            window.destroy();
        });
    }

    #[test]
    fn open_conversation_is_polled_only_without_an_online_connection() {
        run_gtk_test(|| {
            let window = crate::window::media_popout::tests::graphical::test_window();
            let imp = window.imp();
            let polls = || {
                imp.test_runtime
                    .borrow()
                    .as_ref()
                    .expect("inert test runtime")
                    .take_background_commands()
                    .into_iter()
                    .filter_map(|command| match command {
                        RuntimeCommand::SyncVisible {
                            channel_id,
                            thread_ts,
                        } => Some((channel_id, thread_ts)),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let due = || imp.last_visible_poll.set(None);
            polls();
            due();

            // No realtime connection: the open conversation is polled, and
            // not again before the interval has passed.
            assert!(window.poll_visible_messages_now());
            assert!(!window.poll_visible_messages_now());
            assert_eq!(polls(), [("C1".to_string(), None)]);

            // An open thread is polled with it.
            window.open_thread("C1", "1.0");
            due();
            assert!(window.poll_visible_messages_now());
            assert_eq!(polls(), [("C1".to_string(), Some("1.0".to_string()))]);

            // A dropped connection polls; an online one delivers by itself.
            let transport = RealtimeTransport::BrowserSession;
            window.set_realtime_status(RealtimeStatus::reconnecting(transport));
            due();
            assert!(window.poll_visible_messages_now());
            window.set_realtime_status(RealtimeStatus::online(transport));
            due();
            assert!(!window.poll_visible_messages_now());
            assert_eq!(polls().len(), 1);

            // Nothing is polled without an open conversation.
            window.set_realtime_status(RealtimeStatus::reconnecting(transport));
            window.show_threads();
            due();
            assert!(!window.poll_visible_messages_now());
            assert!(polls().is_empty());
            window.destroy();
        });
    }

    #[test]
    fn unnamed_bot_is_looked_up_once_and_a_failed_person_lookup_retries() {
        run_gtk_test(|| {
            let window = crate::window::media_popout::tests::graphical::test_window();
            let lookups = || {
                window
                    .imp()
                    .test_runtime
                    .borrow()
                    .as_ref()
                    .expect("inert test runtime")
                    .take_background_commands()
                    .into_iter()
                    .filter_map(|command| match command {
                        RuntimeCommand::LoadUser { user_id } => Some(user_id),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            };
            let ids = || vec!["B123".to_string(), "U9".to_string()];
            lookups();
            window.request_user_ids(ids());
            let mut first = lookups();
            first.sort();
            assert_eq!(first, ids());

            // Slack cannot name either of them.
            let failure = RuntimeFailure::from_error(&anyhow::anyhow!("lookup failed"));
            for id in ids() {
                let context =
                    OperationContext::new(RuntimeOperation::User, RuntimeTarget::User(id));
                window.handle_runtime_error(&context, &failure);
            }

            // The next render asks again for the person, not for the bot.
            window.request_user_ids(ids());
            assert_eq!(lookups(), ["U9"]);
            window.destroy();
        });
    }

    #[test]
    fn reconnect_reloads_the_visible_conversation_once() {
        run_gtk_test(|| {
            let window = crate::window::media_popout::tests::graphical::test_window();
            let history_loads = || {
                window
                    .imp()
                    .test_runtime
                    .borrow()
                    .as_ref()
                    .expect("inert test runtime")
                    .take_navigation_commands()
                    .into_iter()
                    .filter(|command| {
                        matches!(
                            command,
                            RuntimeCommand::LoadHistory { channel_id } if channel_id == "C1"
                        )
                    })
                    .count()
            };
            let transport = RealtimeTransport::BrowserSession;
            let finish_load = || {
                window
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .complete_history_load("C1", false, None, false, false);
            };
            history_loads();
            finish_load();

            // The first connection follows the initial load.
            window.set_realtime_status(RealtimeStatus::connecting(transport));
            window.set_realtime_status(RealtimeStatus::online(transport));
            assert_eq!(history_loads(), 0);

            window.set_realtime_status(RealtimeStatus::reconnecting(transport));
            assert_eq!(history_loads(), 0);
            window.set_realtime_status(RealtimeStatus::online(transport));
            assert_eq!(history_loads(), 1);

            // Dropping again before that load finished queues no second one.
            window.set_realtime_status(RealtimeStatus::reconnecting(transport));
            window.set_realtime_status(RealtimeStatus::online(transport));
            assert_eq!(history_loads(), 0);
            window.destroy();
        });
    }

    #[test]
    fn menu_edit_loads_an_older_message_and_never_replaces_a_draft() {
        run_gtk_test(|| {
            let window = crate::window::media_popout::tests::graphical::test_window();
            let own = |ts: &str, text: &str| SlackMessage {
                ts: ts.into(),
                user: Some("UTEST".into()),
                text: Some(text.into()),
                ..Default::default()
            };
            let foreign = SlackMessage {
                user: Some("UOTHER".into()),
                ..own("3.0", "foreign")
            };
            window.imp().workspace.view.borrow_mut().apply_history(
                "C1",
                vec![foreign, own("2.0", "newer"), own("1.0", "older")],
                false,
                None,
                false,
                false,
            );
            let target = ComposerTarget::Message;
            let text = || window.composer_rich_draft(target).text;
            let editing = || {
                let edit = window.imp().message_edit.borrow();
                edit.as_ref().map(|edit| edit.original.ts.clone())
            };

            window.set_composer_canonical_text(target, "my draft");
            window.edit_message_from_menu(target, "1.0");
            assert_eq!((editing(), text().as_str()), (None, "my draft"));

            window.set_composer_canonical_text(target, "");
            window.edit_message_from_menu(target, "3.0");
            assert_eq!(editing(), None, "not the user's own message");

            window.edit_message_from_menu(target, "1.0");
            assert_eq!(
                (editing().as_deref(), text().as_str()),
                (Some("1.0"), "older")
            );
            // A second edit does not throw away the first.
            window.edit_message_from_menu(target, "2.0");
            assert_eq!(
                (editing().as_deref(), text().as_str()),
                (Some("1.0"), "older")
            );
            assert!(window.cancel_message_edit());
            assert_eq!((editing(), text().as_str()), (None, ""));
            window.destroy();
        });
    }

    #[test]
    fn viewer_ignores_a_result_that_lands_after_it_was_closed() {
        run_gtk_test(|| {
            let _ = adw::init();
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-closed");
            let path = dir.path().join("photo.png");
            save_test_image(&path, "png", 90, 60);
            let image = ViewerImage::new();
            let outcomes = load_viewer_image(&image, &path);
            // Closing the viewer, or moving to another item, clears it.
            image.clear();
            decodes.finish_all();
            assert!(outcomes.borrow().is_empty(), "a stale result was applied");
            assert_eq!(image.natural_size(), (0, 0));
            assert!(image.picture.paintable().is_none());
        });
    }

    #[test]
    fn viewer_ignores_a_result_for_an_image_it_moved_on_from() {
        run_gtk_test(|| {
            let _ = adw::init();
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-switched");
            let first = dir.path().join("first.png");
            let second = dir.path().join("second.png");
            save_test_image(&first, "png", 90, 60);
            save_test_image(&second, "png", 40, 30);
            let image = ViewerImage::new();
            let first_outcomes = load_viewer_image(&image, &first);
            let second_outcomes = load_viewer_image(&image, &second);
            // The second one's decode lands first, the first one's late.
            let running = decodes.0.running();
            assert_eq!(running.len(), 2, "{running:?}");
            for key in [&running[1], &running[0]] {
                let index = decodes
                    .0
                    .running()
                    .iter()
                    .position(|running| running == key)
                    .expect("still running");
                decodes.0.complete(index, decode::decode_now_for_tests(key));
            }
            assert_eq!(*second_outcomes.borrow(), vec![Ok(())]);
            assert!(first_outcomes.borrow().is_empty());
            assert_eq!(image.natural_size(), (40, 30));
        });
    }

    #[test]
    fn viewer_reports_images_that_cannot_be_decoded() {
        run_gtk_test(|| {
            let _ = adw::init();
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("viewer-broken");
            let broken = dir.path().join("broken.png");
            std::fs::write(&broken, b"not an image").expect("write");
            // 50 bytes that declare a canvas of 3.6 GB of pixels.
            let bomb = dir.path().join("bomb.gif");
            let mut bytes = crate::animated_image::tests::ANIMATED_GIF.to_vec();
            bytes[6..10].copy_from_slice(&[0x30, 0x75, 0x30, 0x75]);
            std::fs::write(&bomb, bytes).expect("write");
            let image = ViewerImage::new();
            for path in [&broken, &bomb] {
                let outcomes = load_viewer_image(&image, path);
                assert!(outcomes.borrow().is_empty());
                decodes.finish_all();
                let outcomes = outcomes.borrow();
                assert_eq!(outcomes.len(), 1, "{path:?} was never reported");
                assert!(matches!(&outcomes[0], Err(message) if !message.is_empty()));
            }
            assert_eq!(image.natural_size(), (0, 0));
            // Known to fail: reported at once.
            let outcomes = load_viewer_image(&image, &broken);
            assert_eq!(outcomes.borrow().len(), 1);
        });
    }
    #[test]
    fn perf_guard_composer_image_preview_decodes_off_the_gtk_thread() {
        run_gtk_test(|| {
            let _ = adw::init();
            let decodes = ManualDecodes::install();
            let dir = TempTestDir::new("composer-preview");
            let path = dir.path().join("attachment.png");
            save_test_image(&path, "png", 90, 60);
            let before = crate::debug::IMAGE_DECODES.get();
            let preview = composer_image_preview(&path);
            let window = gtk::Window::new();
            window.set_child(Some(&preview));
            window.present();
            wait_for(
                5000,
                "the mapped preview to ask for its decode",
                || format!("running {:?}", decodes.0.running()),
                || !decodes.0.running().is_empty(),
            );
            assert_eq!(
                crate::debug::IMAGE_DECODES.get() - before,
                0,
                "the preview must leave its decode to a worker"
            );
            assert_eq!(decodes.0.running().len(), 1);
            let shown = preview
                .paintable()
                .and_downcast::<decode::DeferredPaintable>()
                .expect("deferred until decoded");
            assert!(shown.content().is_none());
            assert_eq!(
                (preview.width_request(), preview.height_request()),
                (72, 54)
            );
            decodes.finish_all();
            wait_for(
                5000,
                "the decoded image to paint",
                || format!("running {:?}", decodes.0.running()),
                || shown.content().is_some(),
            );
            let texture = shown.content().expect("decoded image paints in place");
            assert_eq!(texture.intrinsic_width(), 90);
            window.destroy();
        });
    }

    #[test]
    fn sidebar_active_conversation_context_menu_popover_keeps_standard_label_color() {
        run_gtk_test(|| {
            let _ = adw::init();
            let display = gtk::gdk::Display::default().expect("display for graphical test");

            let theme = crate::slack::SidebarTheme {
                column_bg: "#123456".into(),
                menu_bg_hover: "#234567".into(),
                active_item: "#345678".into(),
                active_item_text: "#abcdef".into(),
                hover_item: "#456789".into(),
                text_color: "#dddddd".into(),
                active_presence: "#00ff00".into(),
                mention_badge: Some("#ff0000".into()),
                top_nav_bg: Some("#112233".into()),
                top_nav_text: Some("#eeeeee".into()),
            };
            let css = workspace_theme_css(&theme);
            let provider = gtk::CssProvider::new();
            provider.load_from_string(&css);
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
            );

            let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 0);
            sidebar.add_css_class("conduit-themed-sidebar");

            let normal_content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            normal_content.add_css_class("sidebar-row-content");
            sidebar.append(&normal_content);

            let normal_popover = gtk::Popover::new();
            normal_popover.add_css_class("sidebar-context-menu");
            normal_popover.set_parent(&normal_content);
            let normal_btn = gtk::Button::with_label("Mark as read");
            normal_btn.add_css_class("flat");
            let normal_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
            normal_box.append(&normal_btn);
            normal_popover.set_child(Some(&normal_box));

            let active_content = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            active_content.add_css_class("sidebar-row-content");
            active_content.add_css_class("active-conversation");
            sidebar.append(&active_content);

            let active_title = gtk::Label::new(Some("general"));
            active_content.append(&active_title);

            let active_popover = gtk::Popover::new();
            active_popover.add_css_class("sidebar-context-menu");
            active_popover.set_parent(&active_content);
            let active_btn = gtk::Button::with_label("Mark as read");
            active_btn.add_css_class("flat");
            let active_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
            active_box.append(&active_btn);
            active_popover.set_child(Some(&active_box));

            let window = gtk::Window::new();
            window.set_child(Some(&sidebar));
            window.present();

            normal_popover.popup();
            active_popover.popup();

            let normal_label = normal_btn
                .child()
                .and_downcast::<gtk::Label>()
                .expect("button with label has gtk::Label child");
            let active_label = active_btn
                .child()
                .and_downcast::<gtk::Label>()
                .expect("button with label has gtk::Label child");

            let normal_color = normal_label.color();
            let active_color = active_label.color();
            let title_color = active_title.color();

            assert_eq!(
                active_color, normal_color,
                "active conversation context menu label color must match non-current conversation popover label color"
            );
            assert_ne!(
                active_color, title_color,
                "active conversation context menu label color must not be tinted with active_item_text"
            );

            normal_popover.unparent();
            active_popover.unparent();
            gtk::style_context_remove_provider_for_display(&display, &provider);
            window.destroy();
        });
    }

    #[test]
    fn message_title_private_lock_icon_matches_channel_privacy() {
        run_gtk_test(|| {
            let _ = adw::init();
            let lock = gtk::Image::from_icon_name("channel-secure-symbolic");
            lock.set_visible(false);
            assert_eq!(lock.icon_name().as_deref(), Some("channel-secure-symbolic"));
            assert!(!lock.is_visible());

            let private_channel = serde_json::from_value::<SlackConversation>(serde_json::json!({
                "id": "C_PRIV",
                "is_channel": true,
                "is_private": true
            }))
            .expect("private channel fixture");
            let public_channel = serde_json::from_value::<SlackConversation>(serde_json::json!({
                "id": "C_PUB",
                "is_channel": true,
                "is_private": false
            }))
            .expect("public channel fixture");

            lock.set_visible(message_title_shows_private_lock(
                MainMessageView::Conversation,
                false,
                Some(&private_channel),
            ));
            assert!(lock.is_visible());

            lock.set_visible(message_title_shows_private_lock(
                MainMessageView::Conversation,
                false,
                Some(&public_channel),
            ));
            assert!(!lock.is_visible());
        });
    }

    fn reset_sidebar_widget_counters() {
        crate::sidebar_widgets::SIDEBAR_SKELETON_BUILDS.with(|c| c.set(0));
        crate::sidebar_widgets::SIDEBAR_ROW_UPDATES.with(|c| c.set(0));
        crate::sidebar_widgets::SIDEBAR_WIDGET_CONSTRUCTIONS.with(|c| c.set(0));
    }

    fn read_sidebar_widget_counters() -> (usize, usize, usize) {
        (
            crate::sidebar_widgets::SIDEBAR_SKELETON_BUILDS.with(std::cell::Cell::get),
            crate::sidebar_widgets::SIDEBAR_ROW_UPDATES.with(std::cell::Cell::get),
            crate::sidebar_widgets::SIDEBAR_WIDGET_CONSTRUCTIONS.with(std::cell::Cell::get),
        )
    }

    #[test]
    fn perf_guard_sidebar_rebind_and_scroll_construct_zero_widgets() {
        run_gtk_test(|| {
            use crate::timeline::tests::{pump, pump_until};

            let _ = adw::init();
            reset_sidebar_widget_counters();

            let store = sidebar_list_store();
            let selection = gtk::SingleSelection::new(Some(store.clone()));
            selection.set_autoselect(false);
            selection.set_can_unselect(true);

            let factory = crate::sidebar_widgets::build_sidebar_factory(
                std::sync::Arc::default,
                |_, _, _| None,
            );
            let list = gtk::ListView::new(Some(selection), Some(factory));
            let scrolled = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(&list)
                .build();
            let window = gtk::Window::builder()
                .default_width(280)
                .default_height(300)
                .child(&scrolled)
                .build();

            let mut items = Vec::with_capacity(1_000);
            items.push(KeyedSidebarItem {
                key: SidebarItemKey::SectionHeader(SidebarSectionKind::Channels),
                model: SidebarItemModel::SectionHeader {
                    kind: SidebarSectionKind::Channels,
                    title: "Channels".to_string(),
                    collapsed: false,
                },
            });
            for idx in 1..999 {
                if idx % 25 == 0 {
                    items.push(KeyedSidebarItem {
                        key: SidebarItemKey::ThreadSummary {
                            channel_id: format!("C{idx}"),
                            thread_ts: format!("1700000000.{idx:06}"),
                        },
                        model: SidebarItemModel::ThreadSummary {
                            channel_id: format!("C{idx}"),
                            thread_ts: format!("1700000000.{idx:06}"),
                            reply_count: 3,
                            unread_count: 1,
                        },
                    });
                } else {
                    items.push(keyed_sidebar_row(
                        &format!("C{idx}"),
                        &format!("channel-{idx}"),
                        idx == 1,
                    ));
                }
            }
            items.push(KeyedSidebarItem {
                key: SidebarItemKey::SectionHeader(SidebarSectionKind::Other),
                model: SidebarItemModel::SectionHeader {
                    kind: SidebarSectionKind::Other,
                    title: "Other".to_string(),
                    collapsed: true,
                },
            });

            let mut projection = SidebarProjection::default();
            let ops = projection.reconcile(items.clone());
            apply_sidebar_store_operations(&store, projection.items(), &ops);
            window.present();
            pump_until(5000, || read_sidebar_widget_counters().0 > 0);
            pump(50);

            let (initial_skeletons, initial_updates, initial_constructions) =
                read_sidebar_widget_counters();
            assert!(
                initial_skeletons > 0 && initial_skeletons < 300,
                "expected virtualized skeleton count, got {initial_skeletons}"
            );
            assert!(initial_updates > 0);
            assert_eq!(
                initial_constructions,
                initial_skeletons * 17,
                "every widget must be constructed inside setup, never in bind"
            );

            // Warm GtkListView's tile pool and `build_sidebar_factory`'s spare
            // skeleton pool once so subsequent splices and scrolls exercise
            // steady-state recycling.
            let vadj = scrolled.vadjustment();
            pump_until(5000, || vadj.upper() > vadj.page_size());
            vadj.set_value((vadj.upper() - vadj.page_size()).max(0.0));
            pump(80);
            vadj.set_value(0.0);
            pump(80);
            let mut warmup_items = items.clone();
            if let SidebarItemModel::Conversation(row) = &mut warmup_items[2].model {
                row.starred = true;
            }
            let ops = projection.reconcile(warmup_items.clone());
            apply_sidebar_store_operations(&store, projection.items(), &ops);
            pump(40);

            // Invisible ordering/lookup field update on a visible row: zero widget
            // constructions and zero row updates via `renders_same`.
            reset_sidebar_widget_counters();
            let mut next_items = warmup_items;
            if let SidebarItemModel::Conversation(row) = &mut next_items[1].model {
                row.latest_ts = Some("1700000000.000100".to_string());
            }
            let ops = projection.reconcile(next_items.clone());
            apply_sidebar_store_operations(&store, projection.items(), &ops);
            pump(50);
            let (skels, updates, constructions) = read_sidebar_widget_counters();
            assert_eq!(skels, 0);
            assert_eq!(constructions, 0);
            assert_eq!(
                updates, 0,
                "invisible latest_ts update must skip ConversationRowWidgets::update"
            );

            // Visible state update on bound rows: updates widgets in place with zero constructions.
            reset_sidebar_widget_counters();
            if let SidebarItemModel::Conversation(row) = &mut next_items[1].model {
                row.unread = true;
                row.mention_count = 4;
                row.starred = true;
                row.muted = true;
                row.external = true;
                row.huddle_active = true;
                row.status = Some(crate::models::SlackUserStatus {
                    text: "In a meeting".to_string(),
                    emoji: ":calendar:".to_string(),
                    expiration: 0,
                });
            }
            let ops = projection.reconcile(next_items);
            apply_sidebar_store_operations(&store, projection.items(), &ops);
            pump_until(5000, || read_sidebar_widget_counters().1 > 0);
            let (skels, updates, constructions) = read_sidebar_widget_counters();
            assert_eq!(skels, 0);
            assert_eq!(
                constructions, 0,
                "visible row update constructed {constructions} widgets"
            );
            assert_eq!(updates, 1);

            reset_sidebar_widget_counters();
            let max_scroll = (vadj.upper() - vadj.page_size()).max(0.0);
            for step in 1..=8 {
                vadj.set_value(max_scroll * (step as f64 / 8.0));
                pump(30);
            }
            for step in (0..8).rev() {
                vadj.set_value(max_scroll * (step as f64 / 8.0));
                pump(30);
            }
            let (scroll_skels, scroll_updates, scroll_constructions) =
                read_sidebar_widget_counters();
            assert_eq!(
                scroll_skels, 0,
                "steady-state scroll allocated {scroll_skels} new skeletons"
            );
            assert_eq!(
                scroll_constructions, 0,
                "steady-state scroll constructed {scroll_constructions} widgets"
            );
            assert!(
                scroll_updates > 20,
                "expected scroll to recycle and update rows in place, got {scroll_updates}"
            );

            window.destroy();
        });
    }

    #[test]
    fn sidebar_recycled_row_clears_all_state_across_variants_and_conversations() {
        run_gtk_test(|| {
            use crate::timeline::tests::{pump, pump_until};

            let _ = adw::init();
            let store = sidebar_list_store();
            let selection = gtk::SingleSelection::new(Some(store.clone()));
            selection.set_autoselect(false);
            selection.set_can_unselect(true);

            let factory = crate::sidebar_widgets::build_sidebar_factory(
                std::sync::Arc::default,
                |_, _, _| None,
            );
            let list = gtk::ListView::new(Some(selection), Some(factory));
            let window = gtk::Window::builder()
                .default_width(280)
                .default_height(200)
                .child(&list)
                .build();

            let mut rich_row = sidebar_row("C_RICH", "rich-channel");
            rich_row.selected = true;
            rich_row.unread = true;
            rich_row.mention_count = 12;
            rich_row.starred = true;
            rich_row.muted = true;
            rich_row.external = true;
            rich_row.huddle_active = true;
            rich_row.status = Some(crate::models::SlackUserStatus {
                text: "Heads down".to_string(),
                emoji: ":rocket:".to_string(),
                expiration: 0,
            });
            let rich_item = KeyedSidebarItem {
                key: SidebarItemKey::Conversation {
                    section: Some(SidebarSectionKind::Channels),
                    id: "C_RICH".to_string(),
                },
                model: SidebarItemModel::Conversation(rich_row),
            };
            store.splice(0, 0, &[boxed_sidebar_item(&rich_item)]);
            window.present();
            pump_until(5000, || {
                list.first_child()
                    .and_then(|row_wrapper| row_wrapper.first_child())
                    .is_some()
            });
            pump(30);

            let active_child = || {
                list.first_child()
                    .and_then(|wrapper| wrapper.first_child())
                    .expect("bound ListItem child")
            };

            let conv_box = active_child()
                .downcast::<gtk::Box>()
                .expect("conversation content box");
            assert!(conv_box.has_css_class("active-conversation"));

            // Verify variant transition: Conversation -> SectionHeader.
            let header_item = KeyedSidebarItem {
                key: SidebarItemKey::SectionHeader(SidebarSectionKind::Channels),
                model: SidebarItemModel::SectionHeader {
                    kind: SidebarSectionKind::Channels,
                    title: "Channels".to_string(),
                    collapsed: true,
                },
            };
            store.splice(0, 1, &[boxed_sidebar_item(&header_item)]);
            pump(40);
            let header_box = active_child()
                .downcast::<gtk::Box>()
                .expect("section header box");
            let disclosure = header_box
                .first_child()
                .and_downcast::<gtk::Image>()
                .expect("section header disclosure image");
            let header_label = header_box
                .last_child()
                .and_downcast::<gtk::Label>()
                .expect("section header label");
            assert_eq!(disclosure.icon_name().as_deref(), Some("pan-end-symbolic"));
            assert_eq!(header_label.text().as_str(), "Channels");

            // SectionHeader -> ThreadSummary.
            let thread_item = KeyedSidebarItem {
                key: SidebarItemKey::ThreadSummary {
                    channel_id: "C_RICH".to_string(),
                    thread_ts: "1700000000.000001".to_string(),
                },
                model: SidebarItemModel::ThreadSummary {
                    channel_id: "C_RICH".to_string(),
                    thread_ts: "1700000000.000001".to_string(),
                    reply_count: 2,
                    unread_count: 1,
                },
            };
            store.splice(0, 1, &[boxed_sidebar_item(&thread_item)]);
            pump(40);
            let thread_label = active_child()
                .downcast::<gtk::Label>()
                .expect("thread summary label");
            assert_eq!(
                thread_label.text().as_str(),
                "Thread (2 responses) (1 unread)"
            );

            // ThreadSummary -> Placeholder.
            let placeholder_item = KeyedSidebarItem {
                key: SidebarItemKey::Placeholder(crate::sidebar::SidebarPlaceholder::NoMatches),
                model: SidebarItemModel::Placeholder(crate::sidebar::SidebarPlaceholder::NoMatches),
            };
            store.splice(0, 1, &[boxed_sidebar_item(&placeholder_item)]);
            pump(40);
            let placeholder_label = active_child()
                .downcast::<gtk::Label>()
                .expect("placeholder label");
            assert_eq!(
                placeholder_label.text().as_str(),
                crate::sidebar::SidebarPlaceholder::NoMatches.label()
            );

            // Placeholder -> plain Conversation across GtkListView's 2-item recycle pool:
            // verify the exact `conv_box` that rendered `C_RICH` is reused with zero
            // CSS, badge, or status residue.
            let mut saw_original_conv_box = false;
            for (channel_id, title) in [("C_PLAIN_A", "plain-a"), ("C_PLAIN_B", "plain-b")] {
                let plain_item = keyed_sidebar_row(channel_id, title, false);
                store.splice(0, 1, &[boxed_sidebar_item(&plain_item)]);
                pump(40);
                let plain_box = active_child()
                    .downcast::<gtk::Box>()
                    .expect("rebound conversation content box");
                if plain_box == conv_box {
                    saw_original_conv_box = true;
                }
                assert!(!plain_box.has_css_class("active-conversation"));

                let mut children = Vec::new();
                let mut next = plain_box.first_child();
                while let Some(child) = next {
                    next = child.next_sibling();
                    children.push(child);
                }
                assert_eq!(children.len(), 8);
                let title_label = children[1]
                    .first_child()
                    .and_downcast::<gtk::Label>()
                    .expect("conversation title label");
                assert_eq!(title_label.text().as_str(), title);
                assert!(!title_label.has_css_class("heading"));
                for trailing in &children[2..] {
                    assert!(
                        !trailing.is_visible(),
                        "trailing status/badge widget {:?} remained visible on plain row",
                        trailing.type_()
                    );
                }
                let mention_label = children[7]
                    .clone()
                    .downcast::<gtk::Label>()
                    .expect("mention badge label");
                assert_eq!(mention_label.text().as_str(), "");
            }
            assert!(
                saw_original_conv_box,
                "expected GtkListView recycle pool to reuse the original C_RICH ConversationRowWidgets"
            );

            window.destroy();
        });
    }

    pub(in crate::window) fn ensure_test_window_resources() {
        static REGISTER_RESOURCES: std::sync::Once = std::sync::Once::new();
        REGISTER_RESOURCES.call_once(|| {
            if let Some(explicit) = std::env::var_os("CONDUIT_RESOURCE_PATH") {
                let candidate = PathBuf::from(explicit);
                if candidate.is_file() {
                    let resource =
                        gio::Resource::load(&candidate).expect("load prebuilt test gresource");
                    gio::resources_register(&resource);
                    return;
                }
            }
            let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
            let src_dir = manifest.join("src");
            let xml_path = src_dir.join("conduit.gresource.xml");
            let target = std::env::temp_dir().join(format!(
                "conduit-test-resources-{}-{}.gresource",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            let status = std::process::Command::new("glib-compile-resources")
                .arg(format!("--sourcedir={}", src_dir.display()))
                .arg(format!("--target={}", target.display()))
                .arg(&xml_path)
                .status()
                .expect("run glib-compile-resources");
            assert!(status.success(), "glib-compile-resources failed");
            let resource = gio::Resource::load(&target).expect("load compiled test gresource");
            let _ = std::fs::remove_file(&target);
            gio::resources_register(&resource);
        });
    }

    #[test]
    fn conversation_view_stack_opens_on_messages_with_the_tab_bar_hidden() {
        run_gtk_test(|| {
            crate::http_client::ensure_tls_crypto_provider();
            ensure_test_window_resources();
            let _ = adw::init();
            sourceview5::init();

            let window = glib::Object::new::<ConduitWindow>();
            let imp = window.imp();
            let stack = imp.conversation_view_stack.get();
            assert_eq!(stack.visible_child_name().as_deref(), Some("messages"));
            assert!(stack.child_by_name("canvas").is_some());
            assert!(!imp.conversation_tab_bar.is_visible());
            // The timeline and composer live on the messages page, so they
            // hide together with it.
            let messages = stack.child_by_name("messages").expect("the messages page");
            assert!(imp.message_pane.is_ancestor(&stack));
            assert_eq!(
                imp.message_pane.upcast_ref::<gtk::Widget>(),
                &messages,
                "the existing message pane is the messages page"
            );
            let state = imp.canvas_state_stack.get();
            assert!(state.child_by_name("document").is_some());
            assert!(state.child_by_name("status").is_some());
            assert!(imp.canvas_scroller.is_ancestor(&state));
            assert!(imp
                .canvas_document_box
                .is_ancestor(&imp.canvas_scroller.get()));
            assert!(imp.canvas_status_page.is_ancestor(&state));
            window.destroy();
        });
    }

    #[test]
    fn perf_guard_window_burst_of_workspace_patches_applies_and_flushes_once() {
        run_gtk_test(|| {
            use crate::runtime::{OperationContext, RuntimeEventMeta};
            use crate::thread_catalog::{ThreadKey, ThreadRecord};
            use crate::timeline::tests::{pump, pump_until};
            use crate::unread_ledger::ConversationReadState;
            use crate::workspace_pipeline::{MessageChange, TimelineTarget, WorkspaceChange};

            crate::http_client::ensure_tls_crypto_provider();
            ensure_test_window_resources();
            let _ = adw::init();
            sourceview5::init();

            let window = glib::Object::new::<ConduitWindow>();
            // Advance request_coordinator directly without sending a command to
            // the idle default runtime, so only our test mailbox feeds events.
            let session = window
                .imp()
                .request_coordinator
                .borrow_mut()
                .begin_session(&RuntimeCommand::LoadStoredToken)
                .session;

            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::ConnectRequested);
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::Authenticated);
            window.show_workspace(crate::models::AuthInfo {
                team: Some("Test Workspace".to_string()),
                user: Some("Test User".to_string()),
                user_id: Some("UTEST".to_string()),
                ..Default::default()
            });
            window.populate_conversations(vec![
                SlackConversation {
                    id: "C1".to_string(),
                    name: Some("general".to_string()),
                    is_channel: Some(true),
                    ..Default::default()
                },
                SlackConversation {
                    id: "C2".to_string(),
                    name: Some("random".to_string()),
                    is_channel: Some(true),
                    ..Default::default()
                },
            ]);
            window.populate_user_names(
                [("UADA".to_string(), "Ada Lovelace".to_string())]
                    .into_iter()
                    .collect(),
            );
            window.imp().workspace.view.borrow_mut().apply_history(
                "C1",
                Vec::new(),
                false,
                None,
                false,
                false,
            );
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::SyncCompleted);
            window.select_conversation("C1", "#general");
            window.set_default_size(1100, 760);
            window.present();

            pump_until(5000, || {
                window.imp().pending_ui_invalidations.borrow().is_empty()
            });
            pump(30);

            window.imp().workspace_patch_applies.set(0);
            window.imp().workspace_timeline_projections.set(0);
            window.imp().ui_invalidation_flushes.set(0);

            let sender = window
                .imp()
                .test_runtime
                .borrow()
                .as_ref()
                .expect("inert test runtime")
                .event_sender();

            let patch_meta = || RuntimeEventMeta {
                session,
                request: None,
                context: OperationContext::new(
                    RuntimeOperation::Conversations,
                    RuntimeTarget::Workspace,
                ),
            };
            let rev = |n: u64| {
                let mut r = WorkspaceRevision::INITIAL;
                for _ in 0..n {
                    r = r.successor();
                }
                r
            };

            // Queue 20 distinct WorkspacePatch events synchronously (new messages,
            // edits, a deletion, conversation metadata, read states, thread catalog)
            // before yielding to the GTK main loop.
            for step in 1..=20u64 {
                let change = match step {
                    1..=10 => WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Channel("C1".to_string()),
                        changes: vec![MessageChange::Upsert(Box::new(SlackMessage {
                            ts: format!("{step}.0"),
                            user: Some("UADA".to_string()),
                            text: Some(format!("msg-{step}")),
                            ..Default::default()
                        }))],
                    },
                    11..=14 => WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Channel("C1".to_string()),
                        changes: vec![MessageChange::Upsert(Box::new(SlackMessage {
                            ts: format!("{}.0", step - 10),
                            user: Some("UADA".to_string()),
                            text: Some(format!("edited-{}", step - 10)),
                            ..Default::default()
                        }))],
                    },
                    15 => WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Channel("C1".to_string()),
                        changes: vec![MessageChange::Remove {
                            message_ts: "5.0".to_string(),
                        }],
                    },
                    16 | 17 => WorkspaceChange::ReadStatesChanged(vec![(
                        "C2".to_string(),
                        ConversationReadState {
                            server_mention_count: step - 15,
                            server_has_unreads: true,
                            ..Default::default()
                        },
                    )]),
                    18 => WorkspaceChange::ConversationMetadataUpsert(SlackConversation {
                        id: "C2".to_string(),
                        name: Some("random-renamed".to_string()),
                        is_channel: Some(true),
                        ..Default::default()
                    }),
                    _ => {
                        let mut record =
                            ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
                        record.reply_count = step - 17;
                        record.subscribed = Some(true);
                        WorkspaceChange::ThreadCatalogChanged(vec![record])
                    }
                };
                let patch = WorkspacePatch::new(rev(step), vec![change]).unwrap();
                sender
                    .send(RuntimeEvent {
                        meta: patch_meta(),
                        kind: RuntimeEventKind::WorkspacePatch(patch),
                    })
                    .expect("enqueue burst workspace patch");
            }

            pump_until(5000, || {
                window.imp().workspace.workspace_patch_revision() == rev(20)
                    && window.imp().pending_ui_invalidations.borrow().is_empty()
            });

            assert_eq!(
                window.imp().workspace_patch_applies.get(),
                1,
                "20 queued workspace patches must coalesce into 1 window patch application"
            );
            assert_eq!(
                window.imp().workspace_timeline_projections.get(),
                1,
                "20 queued workspace patches must run timeline projection once"
            );
            assert_eq!(
                window.imp().ui_invalidation_flushes.get(),
                1,
                "20 queued workspace patches must flush UI invalidations once"
            );

            let c1_messages = window
                .imp()
                .workspace
                .view
                .borrow()
                .channel_messages_shared("C1");
            assert_eq!(c1_messages.len(), 9);
            assert_eq!(
                c1_messages.last().unwrap().text.as_deref(),
                Some("edited-1")
            );
            assert!(!c1_messages.iter().any(|m| m.ts == "5.0"));

            // Verify a non-patch RuntimeEvent acts as an exact causal barrier:
            // [P21..P23, Status, P24..P25] -> 2 merged patch applications + 1 frame flush.
            for step in 21..=23u64 {
                let patch = WorkspacePatch::new(
                    rev(step),
                    vec![WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Channel("C1".to_string()),
                        changes: vec![MessageChange::Upsert(Box::new(SlackMessage {
                            ts: format!("{step}.0"),
                            text: Some(format!("pre-{step}")),
                            ..Default::default()
                        }))],
                    }],
                )
                .unwrap();
                sender
                    .send(RuntimeEvent {
                        meta: patch_meta(),
                        kind: RuntimeEventKind::WorkspacePatch(patch),
                    })
                    .unwrap();
            }
            sender
                .send(RuntimeEvent {
                    meta: patch_meta(),
                    kind: RuntimeEventKind::Status("Barrier synced".to_string()),
                })
                .unwrap();
            for step in 24..=25u64 {
                let patch = WorkspacePatch::new(
                    rev(step),
                    vec![WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Channel("C1".to_string()),
                        changes: vec![MessageChange::Upsert(Box::new(SlackMessage {
                            ts: format!("{step}.0"),
                            text: Some(format!("post-{step}")),
                            ..Default::default()
                        }))],
                    }],
                )
                .unwrap();
                sender
                    .send(RuntimeEvent {
                        meta: patch_meta(),
                        kind: RuntimeEventKind::WorkspacePatch(patch),
                    })
                    .unwrap();
            }

            pump_until(5000, || {
                window.imp().workspace.workspace_patch_revision() == rev(25)
                    && window.imp().pending_ui_invalidations.borrow().is_empty()
            });

            assert_eq!(
                window.imp().workspace_patch_applies.get(),
                3,
                "non-patch event must split surrounding patch runs into two merged applications"
            );
            assert_eq!(
                window.imp().ui_invalidation_flushes.get(),
                2,
                "both segments in the same frame must share one UI invalidation flush"
            );

            drop(sender);
            window.destroy();
            pump(20);
        });
    }

    #[test]
    fn context_timeline_rerenders_when_merged_patch_leaves_base_operations_empty() {
        run_gtk_test(|| {
            use crate::models::SearchMessageLocation;
            use crate::timeline::tests::{pump, try_pump_until};
            use crate::workspace_pipeline::{MessageChange, TimelineTarget, WorkspaceChange};

            crate::http_client::ensure_tls_crypto_provider();
            ensure_test_window_resources();
            let _ = adw::init();
            sourceview5::init();

            let window = glib::Object::new::<ConduitWindow>();
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::ConnectRequested);
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::Authenticated);
            window.show_workspace(crate::models::AuthInfo {
                team: Some("Test Workspace".to_string()),
                user: Some("Test User".to_string()),
                user_id: Some("UTEST".to_string()),
                ..Default::default()
            });
            window.populate_conversations(vec![SlackConversation {
                id: "C1".to_string(),
                name: Some("general".to_string()),
                is_channel: Some(true),
                ..Default::default()
            }]);

            let make_msg = |ts: &str, text: &str| {
                let mut msg = SlackMessage {
                    ts: ts.to_string(),
                    user: Some("UTEST".to_string()),
                    text: Some(text.to_string()),
                    ..Default::default()
                };
                msg.refresh_canonical_content();
                msg
            };
            let make_reply = |ts: &str, thread_ts: &str, text: &str| {
                let mut msg = make_msg(ts, text);
                msg.thread_ts = Some(thread_ts.to_string());
                msg.refresh_canonical_content();
                msg
            };

            let collect_visible_list_labels = |list_view: &gtk::ListView| -> Vec<String> {
                let mut labels = Vec::new();
                let mut stack = vec![list_view.clone().upcast::<gtk::Widget>()];
                while let Some(widget) = stack.pop() {
                    if !widget.is_visible() {
                        continue;
                    }
                    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
                        labels.push(label.text().to_string());
                    }
                    let mut child = widget.first_child();
                    while let Some(current) = child {
                        child = current.next_sibling();
                        stack.push(current);
                    }
                }
                labels
            };
            let visible_main_labels = || -> Vec<String> {
                let timeline_ref = window.imp().native_timeline_view.borrow();
                let timeline = timeline_ref.as_ref().expect("main native timeline view");
                collect_visible_list_labels(&timeline.list_view)
            };
            let visible_thread_labels = || -> Vec<String> {
                let pane = window.thread_pane();
                let timeline_ref = pane.native_timeline_view.borrow();
                let timeline = timeline_ref.as_ref().expect("thread native timeline view");
                collect_visible_list_labels(&timeline.list_view)
            };

            window.imp().workspace.view.borrow_mut().apply_history(
                "C1",
                vec![make_msg("100.0", "v1")],
                false,
                None,
                false,
                false,
            );
            window.apply_workspace_lifecycle(WorkspaceLifecycleEvent::SyncCompleted);
            window.select_conversation("C1", "#general");
            {
                let location = SearchMessageLocation::new("C1", "100.0", None).unwrap();
                let mut view = window.imp().workspace.view.borrow_mut();
                assert!(view.focus_message(&location));
                assert!(view.apply_message_context(
                    &location,
                    vec![std::sync::Arc::new(make_msg("100.0", "v0"))],
                ));
                assert!(view.has_channel_context("C1"));
            }
            window.rerender_current_main_messages();
            window.set_default_size(1100, 760);
            window.present();

            try_pump_until(5000, || {
                window.imp().pending_ui_invalidations.borrow().is_empty()
            });
            try_pump_until(5000, || {
                let labels = visible_main_labels();
                labels.iter().any(|text| text.contains("v0"))
                    && !labels.iter().any(|text| text.contains("v1"))
            });
            let pre_labels = visible_main_labels();
            assert!(
                pre_labels.iter().any(|text| text.contains("v0")),
                "pre-patch main timeline labels must show focused context 'v0': {pre_labels:?}"
            );
            assert!(
                !pre_labels.iter().any(|text| text.contains("v1")),
                "pre-patch main timeline labels must not show base history 'v1': {pre_labels:?}"
            );

            let rev1 = WorkspaceRevision::INITIAL.successor();
            let rev2 = rev1.successor();
            let merged = WorkspacePatch::merge([
                WorkspacePatch::new(
                    rev1,
                    vec![WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Channel("C1".to_string()),
                        changes: vec![MessageChange::Upsert(Box::new(make_msg("100.0", "v2")))],
                    }],
                )
                .unwrap(),
                WorkspacePatch::new(
                    rev2,
                    vec![WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Channel("C1".to_string()),
                        changes: vec![MessageChange::Upsert(Box::new(make_msg("100.0", "v1")))],
                    }],
                )
                .unwrap(),
            ])
            .unwrap();

            // `history.messages` already holds "v1" so `operations` is empty, while
            // `context_messages` updates from "v0" -> "v1" (`change.render() == true`).
            window.apply_workspace_patch(&merged, 2);
            assert!(
                window
                    .imp()
                    .pending_ui_invalidations
                    .borrow()
                    .flags()
                    .contains(UiInvalidations::MAIN),
                "context-only timeline update with empty base operations must still queue MAIN"
            );

            try_pump_until(5000, || {
                window.imp().pending_ui_invalidations.borrow().is_empty()
            });
            try_pump_until(5000, || {
                let labels = visible_main_labels();
                labels.iter().any(|text| text.contains("v1"))
                    && !labels.iter().any(|text| text.contains("v0"))
            });

            assert!(
                window
                    .imp()
                    .workspace
                    .view
                    .borrow()
                    .has_channel_context("C1"),
                "channel C1 must remain in focused message context mode"
            );
            assert_eq!(
                window
                    .imp()
                    .workspace
                    .view
                    .borrow()
                    .channel_messages_shared("C1")[0]
                    .text
                    .as_deref(),
                Some("v1")
            );
            let post_labels = visible_main_labels();
            assert!(
                post_labels.iter().any(|text| text.contains("v1")),
                "visible main timeline labels must contain updated message text 'v1': {post_labels:?}"
            );
            assert!(
                !post_labels.iter().any(|text| text.contains("v0")),
                "visible main timeline labels must not retain stale message text 'v0': {post_labels:?}"
            );

            // Symmetric `TimelineTarget::Thread` + `has_thread_context` arm:
            {
                let mut view = window.imp().workspace.view.borrow_mut();
                view.open_thread("C1", "100.0");
                view.apply_thread(
                    "C1",
                    "100.0",
                    vec![make_msg("100.0", "v1"), make_reply("101.0", "100.0", "tv1")],
                    false,
                    None,
                    false,
                );
                let thread_location =
                    SearchMessageLocation::new("C1", "101.0", Some("100.0")).unwrap();
                assert!(view.focus_message(&thread_location));
                assert!(view.apply_message_context(
                    &thread_location,
                    vec![
                        std::sync::Arc::new(make_msg("100.0", "v1")),
                        std::sync::Arc::new(make_reply("101.0", "100.0", "tv0")),
                    ],
                ));
                assert!(view.has_thread_context("C1", "100.0"));
            }
            window.rerender_current_thread();

            try_pump_until(5000, || {
                let labels = visible_thread_labels();
                labels.iter().any(|text| text.contains("tv0"))
                    && !labels.iter().any(|text| text.contains("tv1"))
            });
            let pre_thread_labels = visible_thread_labels();
            assert!(
                pre_thread_labels.iter().any(|text| text.contains("tv0")),
                "pre-patch thread timeline labels must show focused context 'tv0': {pre_thread_labels:?}"
            );
            assert!(
                !pre_thread_labels.iter().any(|text| text.contains("tv1")),
                "pre-patch thread timeline labels must not show base reply 'tv1': {pre_thread_labels:?}"
            );

            let rev3 = rev2.successor();
            let rev4 = rev3.successor();
            let merged_thread = WorkspacePatch::merge([
                WorkspacePatch::new(
                    rev3,
                    vec![WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Thread {
                            channel_id: "C1".to_string(),
                            thread_ts: "100.0".to_string(),
                        },
                        changes: vec![MessageChange::Upsert(Box::new(make_reply(
                            "101.0", "100.0", "tv2",
                        )))],
                    }],
                )
                .unwrap(),
                WorkspacePatch::new(
                    rev4,
                    vec![WorkspaceChange::TimelineChanged {
                        target: TimelineTarget::Thread {
                            channel_id: "C1".to_string(),
                            thread_ts: "100.0".to_string(),
                        },
                        changes: vec![MessageChange::Upsert(Box::new(make_reply(
                            "101.0", "100.0", "tv1",
                        )))],
                    }],
                )
                .unwrap(),
            ])
            .unwrap();

            window.apply_workspace_patch(&merged_thread, 2);
            assert!(
                window
                    .imp()
                    .pending_ui_invalidations
                    .borrow()
                    .flags()
                    .contains(UiInvalidations::THREAD),
                "context-only thread timeline update with empty base operations must still queue THREAD"
            );

            try_pump_until(5000, || {
                window.imp().pending_ui_invalidations.borrow().is_empty()
            });
            try_pump_until(5000, || {
                let labels = visible_thread_labels();
                labels.iter().any(|text| text.contains("tv1"))
                    && !labels.iter().any(|text| text.contains("tv0"))
            });

            assert!(
                window
                    .imp()
                    .workspace
                    .view
                    .borrow()
                    .has_thread_context("C1", "100.0"),
                "thread C1:100.0 must remain in focused message context mode"
            );
            assert_eq!(
                window
                    .imp()
                    .workspace
                    .view
                    .borrow()
                    .current_thread_messages_shared()
                    .iter()
                    .find(|msg| msg.ts == "101.0")
                    .and_then(|msg| msg.text.as_deref()),
                Some("tv1")
            );
            let post_thread_labels = visible_thread_labels();
            assert!(
                post_thread_labels.iter().any(|text| text.contains("tv1")),
                "visible thread timeline labels must contain updated reply text 'tv1': {post_thread_labels:?}"
            );
            assert!(
                !post_thread_labels.iter().any(|text| text.contains("tv0")),
                "visible thread timeline labels must not retain stale reply text 'tv0': {post_thread_labels:?}"
            );

            window.destroy();
            pump(20);
        });
    }

    #[test]
    fn window_controls_stay_visible_with_the_thread_pane_open() {
        run_gtk_test(|| {
            let window = reply_test_window();
            let split = window.imp().thread_split.get();
            let shown_controls = || {
                widget_tree(&window)
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<gtk::WindowControls>().ok())
                    .filter(|controls| controls.is_mapped() && !controls.is_empty())
                    .collect::<Vec<_>>()
            };
            let in_thread_pane = |controls: &gtk::WindowControls| {
                split
                    .sidebar()
                    .is_some_and(|pane| controls.is_ancestor(&pane))
            };

            let observed = || {
                shown_controls()
                    .iter()
                    .map(|controls| {
                        format!(
                            "{:?} in thread pane: {}",
                            controls.side(),
                            in_thread_pane(controls)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let only_in = |thread_pane: bool| {
                let shown = shown_controls();
                shown.len() == 1 && in_thread_pane(&shown[0]) == thread_pane
            };

            wait_for(
                2000,
                "controls in the conversation header",
                observed,
                || only_in(false),
            );

            // The thread pane takes the window edge, so its header bar has to
            // show the controls the conversation header bar gives up.
            window.open_thread("C1", "1.0");
            wait_for(2000, "controls in the thread header", observed, || {
                only_in(true)
            });

            split.set_show_sidebar(false);
            wait_for(
                2000,
                "controls back in the conversation header",
                observed,
                || only_in(false),
            );
            window.destroy();
        });
    }

    #[test]
    fn hover_bar_leaves_the_text_of_a_message_with_an_author_line_readable() {
        run_gtk_test(|| {
            let window = reply_test_window();
            window.set_default_size(1300, 700);
            window.open_thread("C1", "1.0");
            // Newest first: the second reply follows the first without an
            // author line.
            let replies = ["follow-up reply", "first reply"]
                .iter()
                .zip(["3.0", "2.0"]);
            let replies = replies
                .map(|(text, ts)| {
                    Arc::new(SlackMessage {
                        subtype: None,
                        text: Some(text.to_string()),
                        ..reply_test_message(ts, Some("1.0"))
                    })
                })
                .collect::<Vec<_>>();
            window.populate_thread(
                "C1",
                "1.0",
                Arc::new(replies),
                TimelineScrollBehavior::StickToBottom,
            );
            let pane = window.imp().thread_pane.get();
            let text_label = |needle: &str| {
                widget_tree(&pane)
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<gtk::Label>().ok())
                    .find(|label| label.is_mapped() && label.height() > 0 && label.text() == needle)
            };
            let bounds = |widget: &gtk::Widget| {
                let bounds = widget.compute_bounds(&pane).expect("bounds in the pane");
                (bounds.y(), bounds.y() + bounds.height())
            };
            let hover_bar = || {
                widget_tree(&pane).into_iter().find(|widget| {
                    widget.has_css_class("card") && widget.is_mapped() && widget.height() > 0
                })
            };
            // Hovers the row of `needle` and returns the bar's top and bottom.
            let hover = |needle: &'static str| {
                wait_for(2000, "the reply text", String::new, || {
                    text_label(needle).is_some()
                });
                let label = text_label(needle).expect("reply text");
                let mut row = label.parent();
                while let Some(widget) = row.clone() {
                    for motion in controllers::<gtk::EventControllerMotion>(&widget) {
                        motion.emit_by_name::<()>("enter", &[&1.0_f64, &1.0_f64]);
                    }
                    if widget == *pane.upcast_ref::<gtk::Widget>() {
                        break;
                    }
                    row = widget.parent();
                }
                let text_top = bounds(label.upcast_ref()).0;
                wait_for(2000, "the hover bar", String::new, || {
                    hover_bar().is_some_and(|bar| (bounds(&bar).0 - text_top).abs() < 60.0)
                });
                bounds(&hover_bar().expect("hover bar"))
            };

            let (_, bar_bottom) = hover("first reply");
            let (first_top, first_bottom) =
                bounds(text_label("first reply").expect("text").upcast_ref());
            // The bar ends where the text starts with the default font. Other
            // fonts shift that by a few pixels, so allow a quarter of a line.
            assert!(
                bar_bottom - first_top <= (first_bottom - first_top) / 4.0,
                "the bar ends at {bar_bottom}, the text spans {first_top} to {first_bottom}"
            );

            // The thread pane is narrow, so the bar offers "Add reaction..."
            // without the recent reactions.
            let bar = hover_bar().expect("hover bar");
            let shown = |class: &str| {
                widget_tree(&bar)
                    .into_iter()
                    .filter(|widget| widget.has_css_class(class) && widget.is_mapped())
                    .count()
            };
            assert!(pane.width() < crate::timeline::quick_actions::QUICK_BAR_COMPACT_BELOW);
            assert_eq!(shown("quick-reaction"), 0);
            assert!(widget_tree(&bar).into_iter().any(|widget| {
                widget.is_mapped() && widget.tooltip_text().as_deref() == Some("Add reaction...")
            }));
            crate::timeline::quick_actions::set_quick_bar_compact(
                bar.downcast_ref().expect("bar box"),
                false,
            );
            wait_for(2000, "the recent reactions", String::new, || {
                shown("quick-reaction") > 0
            });

            // Without an author line the bar has to cover the first line, but
            // it stays clear of the message above.
            let (bar_top, _) = hover("follow-up reply");
            assert!(
                bar_top >= first_bottom - 2.0,
                "the bar starts at {bar_top}, the text above ends at {first_bottom}"
            );
            window.destroy();
        });
    }

    fn reply_test_window() -> ConduitWindow {
        let window = crate::window::media_popout::tests::graphical::test_window();
        // Drafts and posts are scoped to a workspace.
        window.imp().workspace_id.replace(Some("T1".to_string()));
        let conversations = [("C1", "planning"), ("C2", "random")].map(|(id, name)| {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": name, "is_channel": true,
            }))
            .expect("test conversation")
        });
        window.populate_conversations(conversations.into());
        window
    }

    fn reply_test_message(ts: &str, thread_ts: Option<&str>) -> SlackMessage {
        SlackMessage {
            ts: ts.to_string(),
            thread_ts: thread_ts.map(str::to_string),
            subtype: thread_ts.map(|_| "thread_broadcast".to_string()),
            user: Some("UOTHER".to_string()),
            text: Some(format!("message {ts}")),
            ..Default::default()
        }
    }

    fn target(channel_id: &str, ts: &str) -> Option<(String, String)> {
        Some((channel_id.to_string(), ts.to_string()))
    }

    fn has_focus(window: &ConduitWindow, widget: &impl IsA<gtk::Widget>) -> bool {
        gtk::prelude::GtkWindowExt::focus(window)
            .is_some_and(|focus| &focus == widget.upcast_ref() || focus.is_ancestor(widget))
    }

    /// `root` and every widget below it.
    fn widget_tree(root: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
        let mut found = vec![root.clone().upcast::<gtk::Widget>()];
        let mut index = 0;
        while index < found.len() {
            let mut child = found[index].first_child();
            while let Some(widget) = child {
                child = widget.next_sibling();
                found.push(widget);
            }
            index += 1;
        }
        found
    }

    fn controllers<T: IsA<glib::Object>>(widget: &impl IsA<gtk::Widget>) -> Vec<T> {
        let controllers = widget.as_ref().observe_controllers();
        (0..controllers.n_items())
            .filter_map(|index| controllers.item(index).and_downcast::<T>())
            .collect()
    }

    /// Runs the window's bubble-phase key handlers. GTK 4 has no public way to
    /// build a key event, so this covers where the focus goes, not the
    /// forwarding of the character itself.
    fn type_key(window: &ConduitWindow, key: gtk::gdk::Key, state: gtk::gdk::ModifierType) {
        for keys in controllers::<gtk::EventControllerKey>(window) {
            if keys.propagation_phase() == gtk::PropagationPhase::Bubble {
                let key = glib::translate::IntoGlib::into_glib(key);
                keys.emit_by_name::<bool>("key-pressed", &[&key, &0_u32, &state]);
            }
        }
    }

    #[test]
    fn any_slash_command_goes_to_slack_and_a_leading_space_posts_it_as_text() {
        run_gtk_test(|| {
            let window = reply_test_window();
            window.select_conversation("C1", "#planning");
            let imp = window.imp();
            let take = || {
                imp.test_runtime
                    .borrow()
                    .as_ref()
                    .expect("inert test runtime")
                    .take_interactive_commands()
            };
            take();

            // A command Conduit has never heard of runs as typed.
            imp.message_entry.buffer().set_text("/standup now");
            window.post_current_message();
            let commands = take();
            assert!(
                matches!(
                    commands.as_slice(),
                    [RuntimeCommand::ExecuteSlashCommand { channel_id, command, text, thread_ts: None }]
                        if channel_id == "C1" && command == "/standup" && text == "now"
                ),
                "{commands:?}"
            );

            // Slack refuses it: nothing is posted, the draft stays, and the
            // status line says how to send the line as text.
            let refusal =
                RuntimeFailure::from_error(&anyhow::Error::new(crate::slack::SlackError::Api {
                    method: "chat.command".to_string(),
                    code: "missing_scope".to_string(),
                }));
            window.handle_runtime_error(&commands[0].operation_context(), &refusal);
            assert!(take().is_empty());
            assert_eq!(text_view_text(&imp.message_entry), "/standup now");
            assert!(imp.send_button.is_sensitive());
            let status = imp.message_status_label.label();
            assert!(status.contains("missing_scope"), "{status}");
            assert!(status.contains("Start with a space"), "{status}");

            // Following the hint posts the words and runs nothing.
            imp.message_entry.buffer().set_text(" /standup now");
            window.post_current_message();
            let commands = take();
            assert!(
                matches!(
                    commands.as_slice(),
                    [RuntimeCommand::PostMessage { channel_id, text, thread_ts: None, .. }]
                        if channel_id == "C1" && text.trim() == "/standup now"
                ),
                "{commands:?}"
            );
            window.destroy();
        });
    }

    #[test]
    fn reply_to_a_thread_opened_from_the_threads_view_posts_to_that_thread() {
        run_gtk_test(|| {
            let window = reply_test_window();
            window.show_threads();
            assert_eq!(window.visible_channel_id(), None);
            window.handle_secondary_action(crate::secondary_views::SecondaryAction::OpenThread {
                channel_id: "C2".to_string(),
                thread_ts: "5.0".to_string(),
            });
            assert_eq!(window.selected_thread_target(), target("C2", "5.0"));

            window.set_composer_canonical_text(ComposerTarget::Thread, "my reply");
            window.save_current_drafts();
            let key = window.draft_key("C2", Some("5.0")).expect("draft key");
            assert_eq!(
                window.composer_draft_key(ComposerTarget::Thread).as_ref(),
                Some(&key)
            );
            assert!(window.imp().drafts.borrow().get(&key).is_some());

            window.post_thread_reply();
            let posts = window
                .imp()
                .test_runtime
                .borrow()
                .as_ref()
                .expect("inert test runtime")
                .take_interactive_commands()
                .into_iter()
                .filter_map(|command| match command {
                    RuntimeCommand::PostMessage {
                        channel_id,
                        text,
                        thread_ts,
                        ..
                    } => Some((channel_id, thread_ts, text)),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                posts,
                [(
                    "C2".to_string(),
                    Some("5.0".to_string()),
                    "my reply".to_string()
                )]
            );
            window.destroy();
        });
    }

    #[test]
    fn replying_to_a_broadcast_reply_opens_its_root_and_focuses_the_reply_box() {
        run_gtk_test(|| {
            use crate::timeline_message_widget::TimelineAction;
            let window = reply_test_window();
            window.imp().workspace.view.borrow_mut().apply_history(
                "C1",
                vec![
                    reply_test_message("2.0", Some("1.0")),
                    reply_test_message("1.0", None),
                ],
                false,
                None,
                false,
                false,
            );
            let entry = window.imp().thread_entry.get();
            window.handle_timeline_action(TimelineAction::OpenThread("2.0".to_string()));
            assert_eq!(window.selected_thread_target(), target("C1", "1.0"));
            pump_until(5000, || has_focus(&window, &entry));
            assert!(has_focus(&window, &entry));

            // Replying again returns to the open thread and keeps its text.
            window.set_composer_canonical_text(ComposerTarget::Thread, "half a reply");
            window.imp().message_entry.grab_focus();
            assert!(!has_focus(&window, &entry));
            window.handle_timeline_action(TimelineAction::OpenThread("1.0".to_string()));
            pump_until(5000, || has_focus(&window, &entry));
            assert!(has_focus(&window, &entry));
            assert_eq!(window.selected_thread_target(), target("C1", "1.0"));
            assert_eq!(
                window.composer_rich_draft(ComposerTarget::Thread).text,
                "half a reply"
            );
            window.destroy();
        });
    }

    #[test]
    fn replying_inside_the_thread_pane_keeps_the_thread_and_focuses_the_reply_box() {
        run_gtk_test(|| {
            let window = reply_test_window();
            window.open_thread("C1", "1.0");
            let reply = SlackMessage {
                subtype: None,
                ..reply_test_message("2.0", Some("1.0"))
            };
            window.populate_thread(
                "C1",
                "1.0",
                Arc::new(vec![Arc::new(reply)]),
                TimelineScrollBehavior::StickToBottom,
            );
            let pane = window.imp().thread_pane.get();
            let reply_button = || {
                widget_tree(&pane)
                    .into_iter()
                    .filter_map(|widget| widget.downcast::<gtk::Button>().ok())
                    .find(|button| button.tooltip_text().as_deref() == Some("Reply in thread"))
            };
            // Hovering a message row builds its quick bar.
            pump_until(5000, || {
                for widget in widget_tree(&pane) {
                    for motion in controllers::<gtk::EventControllerMotion>(&widget) {
                        motion.emit_by_name::<()>("enter", &[&1.0_f64, &1.0_f64]);
                    }
                }
                reply_button().is_some()
            });
            window.imp().message_entry.grab_focus();
            reply_button().expect("reply button").emit_clicked();

            let entry = window.imp().thread_entry.get();
            pump_until(5000, || has_focus(&window, &entry));
            assert!(has_focus(&window, &entry));
            assert_eq!(window.selected_thread_target(), target("C1", "1.0"));
            window.destroy();
        });
    }

    #[test]
    fn typing_outside_a_text_field_focuses_the_composer_in_use() {
        run_gtk_test(|| {
            use gtk::gdk::{Key, ModifierType as M};
            let window = reply_test_window();
            let imp = window.imp();
            let (message, thread) = (imp.message_entry.get(), imp.thread_entry.get());
            let in_message_pane = gtk::Button::new();
            imp.message_pane.append(&in_message_pane);
            let in_thread_pane = gtk::Button::new();
            imp.thread_pane.append(&in_thread_pane);
            let text_field = gtk::Entry::new();
            imp.message_pane.append(&text_field);
            // Focuses `from`, types and reports whether `to` has the focus.
            let moves = |from: &gtk::Widget, key: Key, state: M, to: &gtk::Widget| {
                from.grab_focus();
                assert!(has_focus(&window, from));
                type_key(&window, key, state);
                has_focus(&window, to)
            };
            let main = in_message_pane.upcast_ref::<gtk::Widget>();
            let side = in_thread_pane.upcast_ref::<gtk::Widget>();
            let field = text_field.upcast_ref::<gtk::Widget>();

            assert!(moves(main, Key::a, M::empty(), message.upcast_ref()));
            assert!(moves(
                main,
                Key::dead_acute,
                M::empty(),
                message.upcast_ref()
            ));
            assert!(moves(main, Key::a, M::CONTROL_MASK, main), "a shortcut");
            assert!(moves(field, Key::a, M::empty(), field), "a text field");

            window.open_thread("C1", "1.0");
            pump_until(5000, || in_thread_pane.is_mapped() && thread.is_mapped());
            assert!(moves(side, Key::a, M::empty(), thread.upcast_ref()));
            assert!(moves(main, Key::a, M::empty(), message.upcast_ref()));

            message.set_editable(false);
            assert!(moves(main, Key::a, M::empty(), main), "a locked composer");
            message.set_editable(true);
            window.destroy();
        });
    }
}

#[test]
fn composer_receives_dead_keys_and_compose_without_shortcut_modifiers() {
    use gtk::gdk::{Key, ModifierType as M};
    for key in [
        Key::dead_acute,
        Key::dead_grave,
        Key::dead_circumflex,
        Key::dead_diaeresis,
        Key::dead_tilde,
        Key::Multi_key,
    ] {
        assert!(composes_text(key), "{key:?}");
        assert!(composer_typing_key(key, M::empty()), "{key:?}");
        assert!(composer_typing_key(key, M::SHIFT_MASK), "{key:?}");
        for modifier in [
            M::CONTROL_MASK,
            M::ALT_MASK,
            M::SUPER_MASK,
            M::META_MASK,
            M::HYPER_MASK,
        ] {
            assert!(!composer_typing_key(key, modifier), "{key:?} {modifier:?}");
        }
    }
    for key in [Key::a, Key::acute, Key::space, Key::Shift_L, Key::Escape] {
        assert!(!composes_text(key), "{key:?}");
    }
    assert!(!composer_typing_key(Key::space, M::empty()));
}

#[test]
fn typed_text_goes_to_the_focused_conversation_before_an_open_thread() {
    use ComposerTarget::{Message, Thread};
    // (focus in message pane, thread open, conversation visible)
    for (state, expected) in [
        ((false, false, false), None),
        ((false, false, true), Some(Message)),
        ((false, true, false), Some(Thread)),
        ((false, true, true), Some(Thread)),
        ((true, false, false), None),
        ((true, false, true), Some(Message)),
        ((true, true, false), Some(Thread)),
        ((true, true, true), Some(Message)),
    ] {
        let (in_message_pane, thread_open, visible) = state;
        assert_eq!(
            type_to_compose_target(in_message_pane, thread_open, visible),
            expected,
            "{state:?}"
        );
    }
}

#[test]
fn thread_input_keeps_shortcuts_and_accepts_printable_keys() {
    use gtk::gdk::{Key, ModifierType as M};
    for k in [Key::a, Key::slash, Key::eacute, Key::A] {
        assert!(composer_typing_key(k, M::empty()));
        assert!(composer_typing_key(k, M::SHIFT_MASK));
        for modifier in [M::CONTROL_MASK, M::ALT_MASK, M::SUPER_MASK] {
            assert!(!composer_typing_key(k, modifier));
        }
    }
    for k in [Key::Return, Key::F11, Key::Tab, Key::Escape, Key::Down] {
        assert!(!composer_typing_key(k, M::empty()));
    }
}
