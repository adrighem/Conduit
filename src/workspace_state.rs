/* workspace_state.rs
 *
 * Copyright 2026 Vincent van Adrighem
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

//! Pure workspace navigation and message state.
//!
//! This module deliberately has no dependency on GTK or the runtime. Callers apply
//! the returned outcomes to their views and translate request decisions into runtime commands.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::activity::ActivityFeed;
use crate::conversation_catalog::ConversationCatalog;
use crate::models::{
    slack_timestamp_is_after, SavedItem, SearchMatch, SearchMessageLocation, SlackConversation,
    SlackFile, SlackMessage, SlackUser, SlackUserGroup,
};
use crate::search::StampedCell;
use crate::sidebar::{UserSearchAliases, UserStatuses};
use crate::thread_catalog::ThreadCatalog;
use crate::unread_ledger::UnreadLedger;
use crate::workspace_pipeline::{
    MessageChange, TimelineTarget, WorkspaceChange, WorkspacePatch, WorkspaceRevision,
};

/// Authoritative connection lifecycle for one workspace session.
///
/// This is intentionally separate from navigation and contains no presentation strings. Runtime
/// events drive transitions; GTK renders the resulting state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum WorkspaceLifecycle {
    #[default]
    Disconnected,
    Connecting,
    Syncing,
    Ready,
    Degraded,
    AuthenticationRequired,
    StartupFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceLifecycleEvent {
    ConnectRequested,
    Authenticated,
    SyncCompleted,
    RetryableFailure,
    RecoveryStarted,
    AuthenticationFailed,
    StartupFailed,
    SignedOut,
}

impl WorkspaceLifecycle {
    pub(crate) fn transition(self, event: WorkspaceLifecycleEvent) -> Self {
        use WorkspaceLifecycleEvent as Event;

        if event == Event::SignedOut {
            return Self::Disconnected;
        }
        if self == Self::StartupFailed {
            return self;
        }

        match (self, event) {
            (Self::Disconnected | Self::AuthenticationRequired, Event::ConnectRequested) => {
                Self::Connecting
            }
            (Self::Disconnected, Event::StartupFailed) => Self::StartupFailed,
            (Self::Connecting, Event::Authenticated) => Self::Syncing,
            (
                Self::Connecting | Self::Syncing | Self::Ready | Self::Degraded,
                Event::AuthenticationFailed,
            ) => Self::AuthenticationRequired,
            (Self::Connecting | Self::Syncing | Self::Ready, Event::RetryableFailure) => {
                Self::Degraded
            }
            (Self::Degraded, Event::RecoveryStarted) => Self::Syncing,
            (Self::Syncing | Self::Degraded, Event::SyncCompleted) => Self::Ready,
            _ => self,
        }
    }
}

/// How long discovered channels, people and user groups stay valid before the
/// next picker or completion use lists them again. `conversations.list` pages
/// through every channel, so it must not run on each open.
pub(crate) const DISCOVERY_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// An unanswered discovery request is repeated after this long.
const DISCOVERY_RETRY_AFTER: Duration = Duration::from_secs(30);
/// Discovery starts on its own this long after login, once startup traffic
/// has settled, so mention names and pickers fill in without user action.
pub(crate) const DISCOVERY_STARTUP_DELAY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum StartupDiscovery {
    #[default]
    Unscheduled,
    Scheduled,
    Started,
}

/// Decides when a discovery request is worth sending: once per `DISCOVERY_TTL`
/// after a completed listing, and never while one is in flight. The delayed
/// startup request and the picker triggers share it, so they cannot both run.
#[derive(Debug, Default)]
pub(crate) struct DiscoveryGate {
    completed_at: Cell<Option<Instant>>,
    requested_at: Cell<Option<Instant>>,
    startup: Cell<StartupDiscovery>,
}

impl DiscoveryGate {
    /// Returns whether to send a request now, recording it as in flight.
    pub(crate) fn should_request(&self, now: Instant) -> bool {
        let within = |at: Option<Instant>, window: Duration| {
            at.is_some_and(|at| now.saturating_duration_since(at) < window)
        };
        if within(self.completed_at.get(), DISCOVERY_TTL)
            || within(self.requested_at.get(), DISCOVERY_RETRY_AFTER)
        {
            return false;
        }
        self.requested_at.set(Some(now));
        true
    }

    pub(crate) fn complete(&self, now: Instant) {
        self.completed_at.set(Some(now));
    }

    /// Claims the once-per-session startup timer; reconnects get `false`.
    pub(crate) fn schedule_startup(&self) -> bool {
        (self.startup.get() == StartupDiscovery::Unscheduled)
            .then(|| self.startup.set(StartupDiscovery::Scheduled))
            .is_some()
    }

    /// Called when the startup timer fires; `false` if the session was reset
    /// in the meantime.
    pub(crate) fn start_scheduled(&self) -> bool {
        (self.startup.get() == StartupDiscovery::Scheduled)
            .then(|| self.startup.set(StartupDiscovery::Started))
            .is_some()
    }

    pub(crate) fn reset(&self) {
        self.completed_at.set(None);
        self.requested_at.set(None);
        self.startup.set(StartupDiscovery::Unscheduled);
    }
}

/// Mention-name lookups (`conversations.info`) in flight at once.
pub(crate) const CHANNEL_LOOKUP_CONCURRENCY: usize = 3;
/// A lookup that failed for a transient reason is retried once after this.
pub(crate) const CHANNEL_LOOKUP_RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChannelLookupOutcome {
    Resolved,
    /// Slack said the channel is unknown or off limits; never asked again.
    Permanent,
    /// Slack hides the conversation from this user (a private channel or
    /// someone else's DM); never asked again.
    NoAccess,
    /// Network, 5xx or rate limit: retried once, then given up for the session.
    Transient,
}

/// What to do after a lookup finished.
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct ChannelLookupFinish {
    pub(crate) next: Option<String>,
    /// Call `begin_retry` after this delay.
    pub(crate) retry_after: Option<Duration>,
}

/// Resolves the `<#C...>` mentions and quoted-message sources that neither the
/// member channels nor the discovered ones know: each id is asked once, at most
/// `CHANNEL_LOOKUP_CONCURRENCY` at a time. Permanent failures are remembered
/// for the session; transient ones get a single delayed retry.
#[derive(Debug, Default)]
pub(crate) struct ChannelNameLookups {
    in_flight: HashSet<String>,
    queued: VecDeque<String>,
    unresolved: HashSet<String>,
    /// The part of `unresolved` the user has no access to, shared with render
    /// contexts.
    inaccessible: Arc<HashSet<String>>,
    retry_pending: HashSet<String>,
    retried: HashSet<String>,
}

impl ChannelNameLookups {
    /// Queues unknown ids and returns those that may be sent now.
    pub(crate) fn request(&mut self, ids: impl IntoIterator<Item = String>) -> Vec<String> {
        for id in ids {
            if !self.in_flight.contains(&id)
                && !self.unresolved.contains(&id)
                && !self.retry_pending.contains(&id)
                && !self.queued.contains(&id)
            {
                self.queued.push_back(id);
            }
        }
        std::iter::from_fn(|| self.next_to_send()).collect()
    }

    /// Records a lookup result.
    pub(crate) fn finish(
        &mut self,
        id: &str,
        outcome: ChannelLookupOutcome,
    ) -> ChannelLookupFinish {
        self.in_flight.remove(id);
        let mut retry_after = None;
        match outcome {
            ChannelLookupOutcome::Resolved => {}
            ChannelLookupOutcome::Permanent => {
                self.unresolved.insert(id.to_string());
            }
            ChannelLookupOutcome::NoAccess => {
                self.unresolved.insert(id.to_string());
                if !self.inaccessible.contains(id) {
                    Arc::make_mut(&mut self.inaccessible).insert(id.to_string());
                }
            }
            ChannelLookupOutcome::Transient => {
                if self.retried.insert(id.to_string()) {
                    self.retry_pending.insert(id.to_string());
                    retry_after = Some(CHANNEL_LOOKUP_RETRY_AFTER);
                } else {
                    self.unresolved.insert(id.to_string());
                }
            }
        }
        ChannelLookupFinish {
            next: self.next_to_send(),
            retry_after,
        }
    }

    /// Conversations Slack said the user cannot see.
    pub(crate) fn inaccessible(&self) -> Arc<HashSet<String>> {
        self.inaccessible.clone()
    }

    /// Queues the delayed retry and returns the ids that may be sent now.
    pub(crate) fn begin_retry(&mut self, id: &str) -> Vec<String> {
        if self.retry_pending.remove(id) {
            self.queued.push_back(id.to_string());
        }
        std::iter::from_fn(|| self.next_to_send()).collect()
    }

    fn next_to_send(&mut self) -> Option<String> {
        if self.in_flight.len() >= CHANNEL_LOOKUP_CONCURRENCY {
            return None;
        }
        let id = self.queued.pop_front()?;
        self.in_flight.insert(id.clone());
        Some(id)
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Consolidated user and user-group directory projections derived from the workspace session.
#[derive(Debug, Default)]
pub(crate) struct UserDirectoryState {
    pub(crate) discovery: DiscoveryGate,
    pub(crate) channel_lookups: RefCell<ChannelNameLookups>,
    pub(crate) discovered_users: StampedCell<Arc<Vec<SlackUser>>>,
    pub(crate) user_groups: StampedCell<Vec<SlackUserGroup>>,
    pub(crate) user_names: RefCell<Arc<HashMap<String, String>>>,
    pub(crate) user_full_names: RefCell<Arc<HashMap<String, String>>>,
    pub(crate) user_avatar_urls: RefCell<Arc<HashMap<String, String>>>,
    pub(crate) bot_user_ids: RefCell<Arc<HashSet<String>>>,
    pub(crate) user_search_aliases: RefCell<UserSearchAliases>,
    pub(crate) user_statuses: RefCell<Arc<UserStatuses>>,
    pub(crate) user_group_names: RefCell<Arc<HashMap<String, String>>>,
    pub(crate) user_group_members: RefCell<Arc<HashMap<String, Vec<String>>>>,
    pub(crate) pending_user_ids: RefCell<HashSet<String>>,
}

impl UserDirectoryState {
    pub(crate) fn reset(&self) {
        self.discovery.reset();
        self.channel_lookups.borrow_mut().reset();
        *self.discovered_users.borrow_mut() = Arc::default();
        self.user_groups.borrow_mut().clear();
        self.reset_projections();
        *self.user_group_names.borrow_mut() = Arc::default();
        *self.user_group_members.borrow_mut() = Arc::default();
        self.pending_user_ids.borrow_mut().clear();
    }

    /// Projects `users` into the shared name, avatar, bot, alias and status
    /// maps and returns the ids whose projected values changed.
    ///
    /// With `replace`, a value a user lacks (no name, avatar, aliases or
    /// status) removes the stored one, as a directory reload should;
    /// without it, a partial update keeps what is stored. A shared map is
    /// copy-on-write mutated only when a value differs, so unchanged users
    /// never copy a map and keep every `Arc` (and every cache keyed on its
    /// pointer) intact. The cost is proportional to `users`, not to the
    /// directory.
    pub(crate) fn project_users<'a>(
        &self,
        users: impl IntoIterator<Item = &'a SlackUser>,
        replace: bool,
    ) -> HashSet<String> {
        let mut edits = UserProjectionEdits::default();
        for user in users {
            edits.add(user, replace);
        }
        self.apply_projection_edits(edits)
    }

    /// Drops `user_ids` from every projection and returns those that had a
    /// projected value.
    pub(crate) fn remove_users(&self, user_ids: &[String]) -> HashSet<String> {
        let mut edits = UserProjectionEdits::default();
        for user_id in user_ids {
            edits.remove(user_id);
        }
        self.apply_projection_edits(edits)
    }

    /// Drops statuses that expired by `now`, so rows showing them rebind;
    /// returns the users whose status was dropped.
    pub(crate) fn remove_expired_statuses(&self, now: i64) -> HashSet<String> {
        let mut changed = HashSet::new();
        let edits = self
            .user_statuses
            .borrow()
            .iter()
            .filter(|(_, status)| status.expiration > 0 && status.expiration <= now)
            .map(|(user_id, _)| (user_id.clone(), None))
            .collect();
        edit_shared_map(&self.user_statuses, edits, &mut changed);
        changed
    }

    /// Records `user_names` (from a lookup) without copying the shared name
    /// map when every name is already known; returns the changed ids.
    pub(crate) fn merge_user_names(
        &self,
        user_names: impl IntoIterator<Item = (String, String)>,
    ) -> HashSet<String> {
        let mut changed = HashSet::new();
        let edits = user_names
            .into_iter()
            .map(|(user_id, name)| (user_id, Some(name)))
            .collect();
        edit_shared_map(&self.user_names, edits, &mut changed);
        changed
    }

    fn apply_projection_edits(&self, edits: UserProjectionEdits) -> HashSet<String> {
        let mut changed = HashSet::new();
        edit_shared_map(&self.user_names, edits.names, &mut changed);
        edit_shared_map(&self.user_full_names, edits.full_names, &mut changed);
        edit_shared_map(&self.user_avatar_urls, edits.avatar_urls, &mut changed);
        edit_shared_map(&self.user_statuses, edits.statuses, &mut changed);
        let bot_edits = {
            let bots = self.bot_user_ids.borrow();
            edits
                .bots
                .into_iter()
                .filter(|(user_id, is_bot)| bots.contains(user_id) != *is_bot)
                .collect::<Vec<_>>()
        };
        if !bot_edits.is_empty() {
            let mut bots = self.bot_user_ids.borrow_mut();
            let bots = Arc::make_mut(&mut bots);
            for (user_id, is_bot) in bot_edits {
                if is_bot {
                    bots.insert(user_id.clone());
                } else {
                    bots.remove(&user_id);
                }
                changed.insert(user_id);
            }
        }
        let aliases = differing_edits(&self.user_search_aliases.borrow(), edits.aliases);
        apply_edits(
            &mut self.user_search_aliases.borrow_mut(),
            aliases,
            &mut changed,
        );
        changed
    }

    /// Replaces the user-group directory and the label and member
    /// projections that message rendering derives from it.
    pub(crate) fn apply_user_groups(&self, groups: Vec<SlackUserGroup>) {
        *self.user_group_names.borrow_mut() = Arc::new(
            groups
                .iter()
                .map(|group| (group.id.clone(), group.mention_label()))
                .collect(),
        );
        *self.user_group_members.borrow_mut() = Arc::new(
            groups
                .iter()
                .map(|group| (group.id.clone(), group.users.clone()))
                .collect(),
        );
        *self.user_groups.borrow_mut() = groups;
    }

    pub(crate) fn reset_projections(&self) -> HashSet<String> {
        let mut affected_user_ids = HashSet::new();
        affected_user_ids.extend(self.user_names.borrow().keys().cloned());
        affected_user_ids.extend(self.user_full_names.borrow().keys().cloned());
        affected_user_ids.extend(self.user_avatar_urls.borrow().keys().cloned());
        affected_user_ids.extend(self.user_search_aliases.borrow().keys().cloned());
        affected_user_ids.extend(self.user_statuses.borrow().keys().cloned());
        *self.user_names.borrow_mut() = Arc::default();
        *self.user_full_names.borrow_mut() = Arc::default();
        *self.user_avatar_urls.borrow_mut() = Arc::default();
        *self.bot_user_ids.borrow_mut() = Arc::default();
        self.user_search_aliases.borrow_mut().clear();
        *self.user_statuses.borrow_mut() = Arc::default();
        affected_user_ids
    }
}

/// Per-map edits projected from a batch of users, before they are compared
/// against the shared maps: `Some` stores a value, `None` removes it.
#[derive(Default)]
struct UserProjectionEdits {
    names: Vec<(String, Option<String>)>,
    full_names: Vec<(String, Option<String>)>,
    avatar_urls: Vec<(String, Option<String>)>,
    bots: Vec<(String, bool)>,
    aliases: Vec<(String, Option<Vec<String>>)>,
    statuses: Vec<(String, Option<crate::models::SlackUserStatus>)>,
}

impl UserProjectionEdits {
    fn add(&mut self, user: &SlackUser, replace: bool) {
        let Some(user_id) = user.id.as_deref() else {
            return;
        };
        fn push<V>(
            edits: &mut Vec<(String, Option<V>)>,
            id: &str,
            value: Option<V>,
            replace: bool,
        ) {
            if value.is_some() || replace {
                edits.push((id.to_string(), value));
            }
        }
        push(&mut self.names, user_id, user.display_name(), replace);
        push(&mut self.full_names, user_id, user.full_name(), replace);
        push(&mut self.avatar_urls, user_id, user.avatar_url(), replace);
        let aliases = Some(user.search_aliases()).filter(|aliases| !aliases.is_empty());
        push(&mut self.aliases, user_id, aliases, replace);
        // A profile carrying empty status fields clears the status even in a
        // partial update.
        let clears_status = user
            .profile
            .as_ref()
            .is_some_and(|profile| profile.contains_status_fields());
        push(
            &mut self.statuses,
            user_id,
            user.status(),
            replace || clears_status,
        );
        self.bots
            .push((user_id.to_string(), user.is_bot.unwrap_or(false)));
    }

    fn remove(&mut self, user_id: &str) {
        self.names.push((user_id.to_string(), None));
        self.full_names.push((user_id.to_string(), None));
        self.avatar_urls.push((user_id.to_string(), None));
        self.aliases.push((user_id.to_string(), None));
        self.statuses.push((user_id.to_string(), None));
        self.bots.push((user_id.to_string(), false));
    }
}

/// Keys present in only one of the maps or mapped to different values.
fn changed_keys<V: PartialEq>(
    current: &HashMap<String, V>,
    next: &HashMap<String, V>,
) -> Vec<String> {
    let mut changed = next
        .iter()
        .filter(|(key, value)| current.get(*key) != Some(*value))
        .map(|(key, _)| key.clone())
        .collect::<Vec<_>>();
    changed.extend(
        current
            .keys()
            .filter(|key| !next.contains_key(*key))
            .cloned(),
    );
    changed
}

/// The edits that would change `current`.
fn differing_edits<V: PartialEq>(
    current: &HashMap<String, V>,
    edits: Vec<(String, Option<V>)>,
) -> Vec<(String, Option<V>)> {
    edits
        .into_iter()
        .filter(|(key, value)| current.get(key) != value.as_ref())
        .collect()
}

fn apply_edits<V>(
    map: &mut HashMap<String, V>,
    edits: Vec<(String, Option<V>)>,
    changed: &mut HashSet<String>,
) {
    for (key, value) in edits {
        match value {
            Some(value) => map.insert(key.clone(), value),
            None => map.remove(&key),
        };
        changed.insert(key);
    }
}

/// Applies `edits`, copy-on-write mutating the shared map only when at
/// least one edit changes it.
fn edit_shared_map<V: PartialEq + Clone>(
    shared: &RefCell<Arc<HashMap<String, V>>>,
    edits: Vec<(String, Option<V>)>,
    changed: &mut HashSet<String>,
) {
    let edits = differing_edits(&shared.borrow(), edits);
    if !edits.is_empty() {
        apply_edits(Arc::make_mut(&mut shared.borrow_mut()), edits, changed);
    }
}

/// Canonical workspace-domain state owned by the window controller.
///
/// Keeping the catalogs and navigation state behind one owner makes session reset explicit and
/// prevents the GTK layer from maintaining parallel conversation collections.
#[derive(Debug, Default)]
pub(crate) struct WorkspaceSessionState {
    lifecycle: Cell<WorkspaceLifecycle>,
    pub(crate) conversations: RefCell<ConversationCatalog>,
    pub(crate) users: StampedCell<HashMap<String, SlackUser>>,
    pub(crate) user_directory: UserDirectoryState,
    pub(crate) view: RefCell<WorkspaceViewState>,
    pub(crate) threads: RefCell<ThreadCatalog>,
    pub(crate) read_states: RefCell<UnreadLedger>,
    pub(crate) activity: RefCell<ActivityFeed>,
    workspace_patches: RefCell<WorkspacePatchConsumer>,
}

#[derive(Debug, Default)]
struct WorkspacePatchConsumer {
    revision: WorkspaceRevision,
}

#[derive(Debug)]
pub(crate) struct ConversationPatchRemoval {
    channel_id: String,
    conversation: Option<SlackConversation>,
    was_visible: bool,
}

impl ConversationPatchRemoval {
    pub(crate) fn channel_id(&self) -> &str {
        &self.channel_id
    }

    pub(crate) fn conversation(&self) -> Option<&SlackConversation> {
        self.conversation.as_ref()
    }

    pub(crate) fn was_visible(&self) -> bool {
        self.was_visible
    }
}

#[derive(Debug, Default)]
pub(crate) struct WorkspacePatchApplication {
    conversation_changed: bool,
    conversation_reset: bool,
    conversation_structure_changed: bool,
    changed_conversation_ids: Vec<String>,
    thread_catalog_changed: bool,
    selected_thread_record_changed: bool,
    read_state_changed_ids: Vec<String>,
    users_reset: bool,
    changed_user_ids: Vec<String>,
    projected_user_ids: Vec<String>,
    timeline_changes: Vec<TimelineProjectionApplication>,
    removals: Vec<ConversationPatchRemoval>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TimelineProjectionApplication {
    target: TimelineTarget,
    render: bool,
    derived_view_changed: bool,
    operations: Vec<TimelineProjectionOperation>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TimelineProjectionOperation {
    Upsert {
        message: Box<SlackMessage>,
        inserted: bool,
        position: TimelineProjectionPosition,
    },
    Remove {
        message_ts: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TimelineProjectionPosition {
    Append,
    Prepend,
}

impl TimelineProjectionApplication {
    pub(crate) fn target(&self) -> &TimelineTarget {
        &self.target
    }

    pub(crate) fn render(&self) -> bool {
        self.render
    }

    pub(crate) fn derived_view_changed(&self) -> bool {
        self.derived_view_changed
    }

    pub(crate) fn operations(&self) -> &[TimelineProjectionOperation] {
        &self.operations
    }
}

impl WorkspacePatchApplication {
    pub(crate) fn conversation_changed(&self) -> bool {
        self.conversation_changed
    }

    pub(crate) fn conversation_reset(&self) -> bool {
        self.conversation_reset
    }

    pub(crate) fn changed_conversation_ids(&self) -> &[String] {
        &self.changed_conversation_ids
    }

    pub(crate) fn conversation_structure_changed(&self) -> bool {
        self.conversation_structure_changed
    }

    pub(crate) fn thread_catalog_changed(&self) -> bool {
        self.thread_catalog_changed
    }

    /// Whether this patch replaced the thread catalog or changed the record
    /// of the thread open in the thread pane.
    pub(crate) fn selected_thread_record_changed(&self) -> bool {
        self.selected_thread_record_changed
    }

    /// Conversations whose read state changed in this patch, including across a
    /// bootstrap reset.
    pub(crate) fn read_state_changed_ids(&self) -> &[String] {
        &self.read_state_changed_ids
    }

    pub(crate) fn users_reset(&self) -> bool {
        self.users_reset
    }

    pub(crate) fn changed_user_ids(&self) -> &[String] {
        &self.changed_user_ids
    }

    /// Users whose projected display fields (names, avatars, statuses, bots,
    /// search aliases) changed in `user_directory` during this patch.
    pub(crate) fn projected_user_ids(&self) -> &[String] {
        &self.projected_user_ids
    }

    pub(crate) fn timeline_changes(&self) -> &[TimelineProjectionApplication] {
        &self.timeline_changes
    }

    pub(crate) fn removals(&self) -> &[ConversationPatchRemoval] {
        &self.removals
    }

    fn record_conversation_change(&mut self, channel_id: &str) {
        self.conversation_changed = true;
        if !self.conversation_reset {
            self.changed_conversation_ids.push(channel_id.to_string());
        }
    }

    fn record_conversation_structure_change(&mut self, channel_id: &str) {
        self.conversation_structure_changed = true;
        self.record_conversation_change(channel_id);
    }

    fn record_conversation_reset(&mut self) {
        self.conversation_changed = true;
        self.conversation_reset = true;
        self.conversation_structure_changed = true;
        self.changed_conversation_ids.clear();
    }
}

impl WorkspaceSessionState {
    pub(crate) fn lifecycle(&self) -> WorkspaceLifecycle {
        self.lifecycle.get()
    }

    pub(crate) fn transition_lifecycle(
        &self,
        event: WorkspaceLifecycleEvent,
    ) -> WorkspaceLifecycle {
        let lifecycle = self.lifecycle.get().transition(event);
        self.lifecycle.set(lifecycle);
        lifecycle
    }

    pub(crate) fn reset(&self) {
        *self.conversations.borrow_mut() = ConversationCatalog::default();
        self.users.borrow_mut().clear();
        self.user_directory.reset();
        self.view.borrow_mut().reset();
        *self.threads.borrow_mut() = ThreadCatalog::default();
        *self.read_states.borrow_mut() = UnreadLedger::default();
        *self.activity.borrow_mut() = ActivityFeed::default();
        *self.workspace_patches.borrow_mut() = WorkspacePatchConsumer::default();
    }

    pub(crate) fn workspace_patch_revision(&self) -> WorkspaceRevision {
        self.workspace_patches.borrow().revision
    }

    pub(crate) fn apply_workspace_patch(
        &self,
        patch: &WorkspacePatch,
    ) -> Option<WorkspacePatchApplication> {
        let mut consumer = self.workspace_patches.borrow_mut();
        if patch.revision() <= consumer.revision {
            return None;
        }

        let mut catalog = self.conversations.borrow_mut();
        let mut users = self.users.borrow_mut();
        let mut view = self.view.borrow_mut();
        let mut threads = self.threads.borrow_mut();
        let mut read_states = self.read_states.borrow_mut();
        let baseline_read_states = patch
            .changes()
            .iter()
            .any(|change| matches!(change, WorkspaceChange::BootstrapReset(_)))
            .then(|| read_states.clone());
        let mut application = WorkspacePatchApplication::default();
        for change in patch.changes() {
            match change {
                WorkspaceChange::BootstrapReset(data) => {
                    replace_patch_conversations(
                        &mut catalog,
                        &mut view,
                        &data.conversations,
                        &mut application,
                    );
                    *threads = ThreadCatalog::from_records(data.threads.clone());
                    application.thread_catalog_changed = true;
                    application.selected_thread_record_changed = true;
                    application.read_state_changed_ids = baseline_read_states
                        .as_ref()
                        .expect("baseline read states captured when BootstrapReset is present")
                        .changed_channel_ids(&data.read_states);
                    *read_states = data.read_states.clone();
                    replace_patch_users(
                        &mut users,
                        &self.user_directory,
                        &data.users,
                        &mut application,
                    );
                }
                WorkspaceChange::ConversationsReset(conversations) => {
                    replace_patch_conversations(
                        &mut catalog,
                        &mut view,
                        conversations,
                        &mut application,
                    );
                }
                WorkspaceChange::ConversationUpsert(conversation) => {
                    catalog.upsert_authoritative(conversation.clone());
                    application.record_conversation_structure_change(&conversation.id);
                }
                WorkspaceChange::ConversationMetadataUpsert(conversation) => {
                    catalog.upsert_metadata(conversation.clone());
                    application.record_conversation_structure_change(&conversation.id);
                }
                WorkspaceChange::ConversationRemoved { channel_id } => {
                    clear_removed_conversation_timeline_changes(
                        &mut application.timeline_changes,
                        channel_id,
                    );
                    application.removals.push(ConversationPatchRemoval {
                        channel_id: channel_id.clone(),
                        conversation: catalog.remove(channel_id),
                        was_visible: view.visible_channel_id() == Some(channel_id),
                    });
                    view.remove_conversation(channel_id);
                    application.record_conversation_structure_change(channel_id);
                }
                WorkspaceChange::ThreadCatalogChanged(records) => {
                    let selected = view.selected_thread_target();
                    application.selected_thread_record_changed |= records.is_empty()
                        || selected.is_some_and(|(channel_id, root_ts)| {
                            records.iter().any(|record| {
                                record.key.channel_id == channel_id && record.key.root_ts == root_ts
                            })
                        });
                    if records.is_empty() {
                        *threads = ThreadCatalog::default();
                    } else {
                        threads.upsert_records(records.iter().cloned());
                    }
                    application.thread_catalog_changed = true;
                }
                WorkspaceChange::ReadStatesChanged(changed) => {
                    for (channel_id, state) in changed {
                        read_states.upsert(channel_id, state.clone());
                        application.read_state_changed_ids.push(channel_id.clone());
                    }
                }
                WorkspaceChange::UsersReset(updated) => {
                    replace_patch_users(
                        &mut users,
                        &self.user_directory,
                        updated,
                        &mut application,
                    );
                }
                WorkspaceChange::UserUpsert(user) => {
                    let Some(user_id) = user
                        .id
                        .as_deref()
                        .map(str::trim)
                        .filter(|user_id| !user_id.is_empty())
                    else {
                        continue;
                    };
                    self.user_directory
                        .pending_user_ids
                        .borrow_mut()
                        .remove(user_id);
                    application
                        .projected_user_ids
                        .extend(self.user_directory.project_users([user], false));
                    if users.get(user_id) != Some(user) {
                        users.insert(user_id.to_string(), user.clone());
                        application.changed_user_ids.push(user_id.to_string());
                    }
                }
                WorkspaceChange::TimelineChanged { target, changes } => {
                    if let Some(timeline_change) = view.apply_timeline_changes(target, changes) {
                        if let Some(existing) = application
                            .timeline_changes
                            .iter_mut()
                            .find(|existing| existing.target == timeline_change.target)
                        {
                            existing.render |= timeline_change.render;
                            existing.derived_view_changed |= timeline_change.derived_view_changed;
                            merge_timeline_projection_operations(
                                &mut existing.operations,
                                timeline_change.operations,
                            );
                        } else {
                            application.timeline_changes.push(timeline_change);
                        }
                    }
                }
            }
        }
        application.changed_conversation_ids.sort_unstable();
        application.changed_conversation_ids.dedup();
        application.read_state_changed_ids.sort_unstable();
        application.read_state_changed_ids.dedup();
        application.changed_user_ids.sort_unstable();
        application.changed_user_ids.dedup();
        application.projected_user_ids.sort_unstable();
        application.projected_user_ids.dedup();
        consumer.revision = patch.revision();
        Some(application)
    }
}

fn clear_removed_conversation_timeline_changes(
    timeline_changes: &mut Vec<TimelineProjectionApplication>,
    removed_channel_id: &str,
) {
    timeline_changes.retain_mut(|change| {
        if change.target.channel_id() == removed_channel_id {
            change.render = false;
            change.operations.clear();
            change.derived_view_changed
        } else {
            true
        }
    });
}

fn merge_timeline_projection_operations(
    existing: &mut Vec<TimelineProjectionOperation>,
    incoming: Vec<TimelineProjectionOperation>,
) {
    for operation in incoming {
        match operation {
            TimelineProjectionOperation::Remove { message_ts } => {
                existing.retain(|op| {
                    !matches!(
                        op,
                        TimelineProjectionOperation::Upsert { message, .. }
                            if message.ts == message_ts
                    )
                });
                if !existing.iter().any(|op| {
                    matches!(
                        op,
                        TimelineProjectionOperation::Remove { message_ts: existing_ts }
                            if *existing_ts == message_ts
                    )
                }) {
                    existing.push(TimelineProjectionOperation::Remove { message_ts });
                }
            }
            TimelineProjectionOperation::Upsert {
                message,
                inserted,
                position,
            } => {
                if let Some(TimelineProjectionOperation::Upsert {
                    message: prev_msg,
                    inserted: prev_inserted,
                    position: prev_position,
                }) = existing.iter_mut().find(|op| {
                    matches!(
                        op,
                        TimelineProjectionOperation::Upsert { message: existing_msg, .. }
                            if existing_msg.ts == message.ts
                    )
                }) {
                    if !*prev_inserted && inserted {
                        *prev_inserted = true;
                        *prev_position = position;
                    }
                    *prev_msg = message;
                } else {
                    existing.push(TimelineProjectionOperation::Upsert {
                        message,
                        inserted,
                        position,
                    });
                }
            }
        }
    }
}

fn replace_patch_users(
    users: &mut crate::search::StampedRefMut<'_, HashMap<String, SlackUser>>,
    user_directory: &UserDirectoryState,
    updated: &[SlackUser],
    application: &mut WorkspacePatchApplication,
) {
    let mut next = HashMap::with_capacity(updated.len());
    for user in updated {
        let Some(user_id) = user
            .id
            .as_deref()
            .map(str::trim)
            .filter(|user_id| !user_id.is_empty())
        else {
            continue;
        };
        next.insert(user_id.to_string(), user.clone());
    }
    // Report only users that were added, removed or changed: a reconnect
    // that re-sends the same directory must not invalidate every user.
    let changed = changed_keys(&**users, &next);
    if changed.is_empty() {
        return;
    }
    let (present, removed): (Vec<_>, Vec<_>) = changed
        .iter()
        .cloned()
        .partition(|user_id| next.contains_key(user_id));
    let mut affected =
        user_directory.project_users(present.iter().filter_map(|id| next.get(id)), true);
    affected.extend(user_directory.remove_users(&removed));
    {
        let mut pending = user_directory.pending_user_ids.borrow_mut();
        for user_id in &changed {
            pending.remove(user_id);
        }
    }
    **users = next;
    application.users_reset = true;
    application.changed_user_ids.extend(changed);
    application.projected_user_ids.extend(affected);
}

fn replace_patch_conversations(
    catalog: &mut ConversationCatalog,
    view: &mut WorkspaceViewState,
    conversations: &[SlackConversation],
    application: &mut WorkspacePatchApplication,
) {
    let incoming_ids = conversations
        .iter()
        .map(|conversation| conversation.id.as_str())
        .collect::<std::collections::HashSet<_>>();
    let removed = catalog
        .iter()
        .filter(|conversation| !incoming_ids.contains(conversation.id.as_str()))
        .cloned()
        .collect::<Vec<_>>();
    for conversation in removed {
        let channel_id = conversation.id.clone();
        clear_removed_conversation_timeline_changes(&mut application.timeline_changes, &channel_id);
        application.removals.push(ConversationPatchRemoval {
            was_visible: view.visible_channel_id() == Some(channel_id.as_str()),
            channel_id: channel_id.clone(),
            conversation: Some(conversation),
        });
        view.remove_conversation(&channel_id);
    }
    *catalog = ConversationCatalog::from_cached(conversations.iter().cloned());
    application.record_conversation_reset();
}

/// What the sidebar column shows. Independent of [`MainMessageView`]: opening
/// an Activity item changes the main view and leaves the Activity list up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum SidebarMode {
    #[default]
    Conversations,
    Activity,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum MainMessageView {
    #[default]
    Placeholder,
    Conversation,
    Threads,
    Search,
    Files,
    Saved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceScrollBehavior {
    PreservePrepend,
    StickToBottom,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversationSelectionDecision {
    RenderCurrent,
    RenderCached,
    RenderCachedAndRefresh,
    RequestFresh,
    AwaitFresh,
}

impl ConversationSelectionDecision {
    pub(crate) fn requests_history(self) -> bool {
        matches!(self, Self::RenderCachedAndRefresh | Self::RequestFresh)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConversationSelectionOutcome {
    pub(crate) decision: ConversationSelectionDecision,
    pub(crate) scroll: Option<WorkspaceScrollBehavior>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HistoryApplyOutcome {
    pub(crate) visible: bool,
    pub(crate) render: bool,
    pub(crate) notify_new_messages: bool,
    pub(crate) scroll: Option<WorkspaceScrollBehavior>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct WorkspaceFailureOutcome {
    pub(crate) active: bool,
    pub(crate) has_content: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThreadOpenOutcome {
    Ignored,
    RenderCurrent,
    RenderCachedAndRefresh,
    RequestFresh,
    AwaitFresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThreadApplyOutcome {
    Ignored,
    Applied {
        scroll: WorkspaceScrollBehavior,
        render: bool,
    },
}

/// A timeline's message list, shared with renders so handing it to the
/// timeline is a refcount bump, not a deep copy. Mutate through
/// `Arc::make_mut` or replace it only when the list changed.
pub(crate) type SharedMessages = Arc<Vec<Arc<SlackMessage>>>;

#[derive(Debug, Clone, Default)]
struct ChannelHistoryState {
    messages: SharedMessages,
    context_messages: Option<SharedMessages>,
    next_cursor: Option<String>,
    loading: bool,
    loaded: bool,
    fetched: bool,
    force_bottom: bool,
    focus_ts: Option<String>,
}

pub(crate) type ConversationOpenGeneration = u64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConversationOpenIntent {
    Latest,
    Message(String),
}

impl ConversationOpenIntent {
    pub(crate) fn choose(explicit_message_ts: Option<&str>) -> Self {
        explicit_message_ts
            .filter(|ts| !ts.trim().is_empty())
            .map_or(Self::Latest, |message_ts| {
                Self::Message(message_ts.to_string())
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConversationOpenPosition {
    Latest,
    Message(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversationOpenPhase {
    Positioning,
    Interactive,
    #[cfg(test)]
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConversationOpenRenderAction {
    InitialDocument,
    HoldReconciliation,
    Reconcile,
}

#[derive(Debug, Clone)]
struct ConversationOpenSession {
    generation: ConversationOpenGeneration,
    channel_id: String,
    intent: ConversationOpenIntent,
    resolved_position: Option<ConversationOpenPosition>,
    phase: ConversationOpenPhase,
    document_submitted: bool,
    pending_reconciliation: bool,
}

#[derive(Debug, Default)]
pub(crate) struct ConversationOpenCoordinator {
    next_generation: ConversationOpenGeneration,
    active: Option<ConversationOpenSession>,
}

impl ConversationOpenCoordinator {
    pub(crate) fn begin(
        &mut self,
        channel_id: &str,
        intent: ConversationOpenIntent,
    ) -> ConversationOpenGeneration {
        self.next_generation = self.next_generation.saturating_add(1);
        let generation = self.next_generation;
        self.active = Some(ConversationOpenSession {
            generation,
            channel_id: channel_id.to_string(),
            intent,
            resolved_position: None,
            phase: ConversationOpenPhase::Positioning,
            document_submitted: false,
            pending_reconciliation: false,
        });
        generation
    }

    #[cfg(test)]
    pub(crate) fn active_phase(&self) -> Option<ConversationOpenPhase> {
        self.active.as_ref().map(|session| session.phase)
    }

    pub(crate) fn positioning_generation_for(
        &self,
        channel_id: &str,
    ) -> Option<ConversationOpenGeneration> {
        self.active
            .as_ref()
            .filter(|session| {
                session.channel_id == channel_id
                    && session.phase == ConversationOpenPhase::Positioning
            })
            .map(|session| session.generation)
    }

    pub(crate) fn active_generation_for(
        &self,
        channel_id: &str,
    ) -> Option<ConversationOpenGeneration> {
        self.active
            .as_ref()
            .filter(|session| session.channel_id == channel_id)
            .map(|session| session.generation)
    }

    pub(crate) fn active_waits_for_explicit_target(&self, channel_id: &str) -> bool {
        self.active.as_ref().is_some_and(|session| {
            session.channel_id == channel_id
                && session.phase == ConversationOpenPhase::Positioning
                && matches!(session.intent, ConversationOpenIntent::Message(_))
                && session.resolved_position.is_none()
        })
    }

    pub(crate) fn reset(&mut self) {
        self.active = None;
    }

    pub(crate) fn note_render_requested(
        &mut self,
        generation: ConversationOpenGeneration,
    ) -> Option<ConversationOpenRenderAction> {
        let session = self
            .active
            .as_mut()
            .filter(|session| session.generation == generation)?;
        match session.phase {
            ConversationOpenPhase::Positioning if !session.document_submitted => {
                session.document_submitted = true;
                Some(ConversationOpenRenderAction::InitialDocument)
            }
            ConversationOpenPhase::Positioning => {
                session.pending_reconciliation = true;
                Some(ConversationOpenRenderAction::HoldReconciliation)
            }
            ConversationOpenPhase::Interactive => Some(ConversationOpenRenderAction::Reconcile),
            #[cfg(test)]
            ConversationOpenPhase::Cancelled => Some(ConversationOpenRenderAction::Reconcile),
        }
    }

    pub(crate) fn take_pending_reconciliation(
        &mut self,
        generation: ConversationOpenGeneration,
    ) -> bool {
        let Some(session) = self
            .active
            .as_mut()
            .filter(|session| session.generation == generation)
        else {
            return false;
        };
        std::mem::take(&mut session.pending_reconciliation)
    }

    pub(crate) fn resolve_position(
        &mut self,
        generation: ConversationOpenGeneration,
        channel_id: &str,
        messages: &[std::sync::Arc<SlackMessage>],
    ) -> Option<ConversationOpenPosition> {
        let session = self.active.as_mut().filter(|session| {
            session.generation == generation
                && session.channel_id == channel_id
                && session.phase == ConversationOpenPhase::Positioning
        })?;
        if let Some(position) = session.resolved_position.clone() {
            return Some(position);
        }
        let position = match &session.intent {
            ConversationOpenIntent::Latest => ConversationOpenPosition::Latest,
            ConversationOpenIntent::Message(message_ts) => messages
                .iter()
                .any(|message| message.ts == *message_ts)
                .then(|| ConversationOpenPosition::Message(message_ts.clone()))?,
        };
        session.resolved_position = Some(position.clone());
        Some(position)
    }

    pub(crate) fn commit_position(&mut self, generation: ConversationOpenGeneration) -> bool {
        let Some(session) = self
            .active
            .as_mut()
            .filter(|session| session.generation == generation)
        else {
            return false;
        };
        if session.phase != ConversationOpenPhase::Positioning
            || session.resolved_position.is_none()
        {
            return false;
        }
        session.phase = ConversationOpenPhase::Interactive;
        true
    }

    #[cfg(test)]
    pub(crate) fn note_user_interaction(&mut self, generation: ConversationOpenGeneration) -> bool {
        let Some(session) = self
            .active
            .as_mut()
            .filter(|session| session.generation == generation)
        else {
            return false;
        };
        if session.phase != ConversationOpenPhase::Positioning {
            return false;
        }
        session.phase = ConversationOpenPhase::Cancelled;
        true
    }
}

#[derive(Debug, Clone)]
struct ThreadViewState {
    channel_id: String,
    ts: String,
    messages: SharedMessages,
    context_messages: Option<SharedMessages>,
    next_cursor: Option<String>,
    status: ThreadLoadStatus,
    focus_ts: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThreadLoadStatus {
    Loading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WorkspaceViewState {
    main_view: MainMessageView,
    sidebar_mode: SidebarMode,
    last_channel_id: Option<String>,
    channels: HashMap<String, ChannelHistoryState>,
    thread_timelines: HashMap<(String, String), SharedMessages>,
    thread: Option<ThreadViewState>,
    search_results: Vec<SearchMatch>,
    files: Vec<SlackFile>,
    saved_items: Vec<SavedItem>,
    search_loading: bool,
    files_loading: bool,
    saved_loading: bool,
    /// Followed-thread order as Slack serves it; `None` until the first page.
    followed_thread_keys: Option<Vec<(String, String)>>,
    followed_threads_cursor: Option<String>,
    followed_threads_loading: bool,
}

impl WorkspaceViewState {
    pub(crate) fn main_view(&self) -> MainMessageView {
        self.main_view
    }

    pub(crate) fn sidebar_mode(&self) -> SidebarMode {
        self.sidebar_mode
    }

    /// Returns whether the mode changed.
    pub(crate) fn set_sidebar_mode(&mut self, mode: SidebarMode) -> bool {
        std::mem::replace(&mut self.sidebar_mode, mode) != mode
    }

    pub(crate) fn last_channel_id(&self) -> Option<&str> {
        self.last_channel_id.as_deref()
    }

    pub(crate) fn visible_channel_id(&self) -> Option<&str> {
        (self.main_view == MainMessageView::Conversation)
            .then_some(self.last_channel_id.as_deref())
            .flatten()
    }

    pub(crate) fn selected_thread_ts(&self) -> Option<&str> {
        self.thread.as_ref().map(|thread| thread.ts.as_str())
    }

    pub(crate) fn selected_thread_target(&self) -> Option<(&str, &str)> {
        self.thread
            .as_ref()
            .map(|thread| (thread.channel_id.as_str(), thread.ts.as_str()))
    }

    pub(crate) fn channel_messages(&self, channel_id: &str) -> &[std::sync::Arc<SlackMessage>] {
        self.channels
            .get(channel_id)
            .map(|history| {
                history
                    .context_messages
                    .as_deref()
                    .unwrap_or(&history.messages)
                    .as_slice()
            })
            .unwrap_or_default()
    }

    /// [`Self::channel_messages`] as a shared handle, for a render that
    /// must not hold the view borrow.
    pub(crate) fn channel_messages_shared(&self, channel_id: &str) -> SharedMessages {
        self.channels
            .get(channel_id)
            .map(|history| {
                history
                    .context_messages
                    .as_ref()
                    .unwrap_or(&history.messages)
                    .clone()
            })
            .unwrap_or_default()
    }

    /// [`Self::current_thread_messages`] as a shared handle.
    pub(crate) fn current_thread_messages_shared(&self) -> SharedMessages {
        self.thread
            .as_ref()
            .map(|thread| {
                thread
                    .context_messages
                    .as_ref()
                    .unwrap_or(&thread.messages)
                    .clone()
            })
            .unwrap_or_default()
    }

    pub(crate) fn channel_tail_messages(
        &self,
        channel_id: &str,
    ) -> &[std::sync::Arc<SlackMessage>] {
        self.channels
            .get(channel_id)
            .map(|history| history.messages.as_slice())
            .unwrap_or_default()
    }

    pub(crate) fn current_thread_messages(&self) -> &[std::sync::Arc<SlackMessage>] {
        self.thread
            .as_ref()
            .map(|thread| {
                thread
                    .context_messages
                    .as_deref()
                    .unwrap_or(&thread.messages)
                    .as_slice()
            })
            .unwrap_or_default()
    }

    pub(crate) fn has_channel_context(&self, channel_id: &str) -> bool {
        self.channels
            .get(channel_id)
            .is_some_and(|history| history.context_messages.is_some())
    }

    pub(crate) fn has_thread_context(&self, channel_id: &str, thread_ts: &str) -> bool {
        self.thread.as_ref().is_some_and(|thread| {
            thread.channel_id == channel_id
                && thread.ts == thread_ts
                && thread.context_messages.is_some()
        })
    }

    pub(crate) fn search_results(&self) -> &[SearchMatch] {
        &self.search_results
    }

    pub(crate) fn files(&self) -> &[SlackFile] {
        &self.files
    }

    pub(crate) fn saved_items(&self) -> &[SavedItem] {
        &self.saved_items
    }

    pub(crate) fn search_loading(&self) -> bool {
        self.search_loading
    }

    pub(crate) fn files_loading(&self) -> bool {
        self.files_loading
    }

    pub(crate) fn saved_loading(&self) -> bool {
        self.saved_loading
    }

    pub(crate) fn followed_thread_keys(&self) -> Option<&[(String, String)]> {
        self.followed_thread_keys.as_deref()
    }

    pub(crate) fn followed_threads_loading(&self) -> bool {
        self.followed_threads_loading
    }

    pub(crate) fn followed_threads_cursor(&self) -> Option<&str> {
        self.followed_threads_cursor.as_deref()
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn show_placeholder(&mut self) {
        self.navigate_to(MainMessageView::Placeholder);
    }

    pub(crate) fn remove_conversation(&mut self, channel_id: &str) {
        self.channels.remove(channel_id);
        self.thread_timelines
            .retain(|(known_channel_id, _), _| known_channel_id != channel_id);
        if self.last_channel_id.as_deref() == Some(channel_id) {
            self.last_channel_id = None;
            if self.main_view == MainMessageView::Conversation {
                self.main_view = MainMessageView::Placeholder;
            }
        }
        if self
            .thread
            .as_ref()
            .is_some_and(|thread| thread.channel_id == channel_id)
        {
            self.thread = None;
        }
    }

    pub(crate) fn show_threads(&mut self) {
        self.navigate_to(MainMessageView::Threads);
    }

    pub(crate) fn show_search(&mut self) {
        self.navigate_to(MainMessageView::Search);
    }

    pub(crate) fn start_search(&mut self) {
        self.show_search();
        self.search_results.clear();
        self.search_loading = true;
    }

    pub(crate) fn apply_search_results(&mut self, results: Vec<SearchMatch>) -> bool {
        self.search_results = results;
        self.search_loading = false;
        self.main_view == MainMessageView::Search
    }

    pub(crate) fn show_files(&mut self) {
        self.navigate_to(MainMessageView::Files);
    }

    pub(crate) fn start_files(&mut self) {
        self.show_files();
        self.files.clear();
        self.files_loading = true;
    }

    pub(crate) fn apply_files(&mut self, files: Vec<SlackFile>) -> bool {
        self.files = files;
        self.files_loading = false;
        self.main_view == MainMessageView::Files
    }

    pub(crate) fn show_saved(&mut self) {
        self.navigate_to(MainMessageView::Saved);
    }

    pub(crate) fn start_saved(&mut self) {
        self.show_saved();
        self.saved_items.clear();
        self.saved_loading = true;
    }

    pub(crate) fn apply_saved(&mut self, items: Vec<SavedItem>) -> bool {
        self.saved_items = items;
        self.saved_loading = false;
        self.main_view == MainMessageView::Saved
    }

    pub(crate) fn apply_saved_update(
        &mut self,
        channel_id: &str,
        message_ts: &str,
        saved: bool,
        message: Option<std::sync::Arc<SlackMessage>>,
    ) -> bool {
        self.saved_items.retain(|item| {
            let item_channel = item.channel.as_deref().or(item.group.as_deref());
            item_channel != Some(channel_id)
                || item.message.as_ref().map(|message| message.ts.as_str()) != Some(message_ts)
        });
        if saved {
            if let Some(message) = message {
                self.saved_items.push(SavedItem {
                    kind: Some("message".to_string()),
                    channel: Some(channel_id.to_string()),
                    message: Some((*message).clone()),
                    ..Default::default()
                });
                self.saved_items.sort_by(|left, right| {
                    right
                        .message
                        .as_ref()
                        .map(|message| message.ts.as_str())
                        .cmp(&left.message.as_ref().map(|message| message.ts.as_str()))
                });
            }
        }
        self.main_view == MainMessageView::Saved
    }

    pub(crate) fn select_conversation(&mut self, channel_id: &str) -> ConversationSelectionOutcome {
        let was_visible = self.visible_channel_id() == Some(channel_id);
        let changing_channel = self.last_channel_id.as_deref() != Some(channel_id);
        if let Some(previous_channel_id) = self.last_channel_id.as_deref() {
            if let Some(history) = self.channels.get_mut(previous_channel_id) {
                history.focus_ts = None;
                history.context_messages = None;
            }
        }
        self.thread = None;

        if !was_visible {
            self.clear_current_view_loading();
        }

        if changing_channel {
            self.channels
                .entry(channel_id.to_string())
                .or_default()
                .force_bottom = true;
        }
        self.last_channel_id = Some(channel_id.to_string());
        self.main_view = MainMessageView::Conversation;

        let history = self.channels.entry(channel_id.to_string()).or_default();
        history.focus_ts = None;
        history.context_messages = None;
        let decision = if was_visible && history.loaded {
            ConversationSelectionDecision::RenderCurrent
        } else if history.loaded && history.loading {
            ConversationSelectionDecision::RenderCached
        } else if history.loaded {
            history.loading = true;
            ConversationSelectionDecision::RenderCachedAndRefresh
        } else if history.loading {
            ConversationSelectionDecision::AwaitFresh
        } else {
            history.loading = true;
            ConversationSelectionDecision::RequestFresh
        };
        let scroll = matches!(
            decision,
            ConversationSelectionDecision::RenderCurrent
                | ConversationSelectionDecision::RenderCached
                | ConversationSelectionDecision::RenderCachedAndRefresh
        )
        .then(|| self.take_channel_scroll(channel_id, false));

        ConversationSelectionOutcome { decision, scroll }
    }

    pub(crate) fn begin_history_request(&mut self, channel_id: &str) -> bool {
        let history = self.channels.entry(channel_id.to_string()).or_default();
        if history.loading {
            false
        } else {
            history.loading = true;
            true
        }
    }

    pub(crate) fn fail_history(&mut self, channel_id: &str) -> WorkspaceFailureOutcome {
        let active = self.visible_channel_id() == Some(channel_id);
        let Some(history) = self.channels.get_mut(channel_id) else {
            return WorkspaceFailureOutcome::default();
        };
        history.loading = false;
        if history.messages.is_empty() {
            history.fetched = false;
            history.loaded = false;
        }
        WorkspaceFailureOutcome {
            active,
            has_content: !history.messages.is_empty(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_history(
        &mut self,
        channel_id: &str,
        messages: Vec<SlackMessage>,
        has_more: bool,
        next_cursor: Option<String>,
        append_older: bool,
        cached: bool,
    ) -> HistoryApplyOutcome {
        let visible = self.visible_channel_id() == Some(channel_id);
        let history = self.channels.entry(channel_id.to_string()).or_default();
        let was_loaded = history.loaded;
        let had_context = history.context_messages.is_some();
        let merged = if append_older {
            merge_channel_message_pages(&history.messages, messages)
        } else {
            merge_channel_message_refresh(&history.messages, messages)
        };
        let messages_changed = replace_if_changed(&mut history.messages, merged);
        history.fetched = true;
        history.loaded = true;
        if !cached {
            history.next_cursor = usable_cursor(has_more, next_cursor);
            history.loading = false;
            history.context_messages = None;
        }

        let render = visible
            && (!was_loaded || messages_changed || (had_context && !cached && !append_older));
        let notify_new_messages = visible && !cached && !append_older;
        let scroll = visible.then(|| self.take_channel_scroll(channel_id, append_older));
        HistoryApplyOutcome {
            visible,
            render,
            notify_new_messages,
            scroll,
        }
    }

    pub(crate) fn complete_history_load(
        &mut self,
        channel_id: &str,
        has_more: bool,
        next_cursor: Option<String>,
        append_older: bool,
        cached: bool,
    ) -> HistoryApplyOutcome {
        let visible = self.visible_channel_id() == Some(channel_id);
        let history = self.channels.entry(channel_id.to_string()).or_default();
        let was_loaded = history.loaded;
        let had_context = history.context_messages.is_some();
        history.fetched = true;
        history.loaded = true;
        if !cached {
            history.next_cursor = usable_cursor(has_more, next_cursor);
            history.loading = false;
            history.context_messages = None;
        }

        HistoryApplyOutcome {
            visible,
            render: visible && (!was_loaded || (had_context && !cached && !append_older)),
            notify_new_messages: visible && !cached && !append_older,
            scroll: visible.then(|| self.take_channel_scroll(channel_id, append_older)),
        }
    }

    pub(crate) fn channel_cursor(&self, channel_id: &str) -> Option<&str> {
        self.channels
            .get(channel_id)
            .and_then(|history| history.next_cursor.as_deref())
    }

    pub(crate) fn open_thread(&mut self, channel_id: &str, ts: &str) -> ThreadOpenOutcome {
        if self.visible_channel_id() != Some(channel_id) || ts.trim().is_empty() {
            return ThreadOpenOutcome::Ignored;
        }

        if let Some(thread) = &mut self.thread {
            if thread.channel_id == channel_id && thread.ts == ts {
                thread.focus_ts = None;
                thread.context_messages = None;
                return match thread.status {
                    ThreadLoadStatus::Ready => ThreadOpenOutcome::RenderCurrent,
                    ThreadLoadStatus::Loading => ThreadOpenOutcome::AwaitFresh,
                    ThreadLoadStatus::Failed => {
                        thread.status = ThreadLoadStatus::Loading;
                        ThreadOpenOutcome::RequestFresh
                    }
                };
            }
        }

        let messages = self
            .thread_timelines
            .get(&(channel_id.to_string(), ts.to_string()))
            .cloned()
            .unwrap_or_default();
        let has_cached_messages = !messages.is_empty();
        self.thread = Some(ThreadViewState {
            channel_id: channel_id.to_string(),
            ts: ts.to_string(),
            messages,
            context_messages: None,
            next_cursor: None,
            status: ThreadLoadStatus::Loading,
            focus_ts: None,
        });
        if has_cached_messages {
            ThreadOpenOutcome::RenderCachedAndRefresh
        } else {
            ThreadOpenOutcome::RequestFresh
        }
    }

    pub(crate) fn begin_thread_history_request(&mut self) -> bool {
        let Some(thread) = &mut self.thread else {
            return false;
        };
        if thread.status == ThreadLoadStatus::Loading {
            false
        } else {
            thread.status = ThreadLoadStatus::Loading;
            true
        }
    }

    pub(crate) fn fail_thread(&mut self, channel_id: &str, ts: &str) -> WorkspaceFailureOutcome {
        let Some(thread) = &mut self.thread else {
            return WorkspaceFailureOutcome::default();
        };
        if thread.channel_id != channel_id || thread.ts != ts {
            return WorkspaceFailureOutcome::default();
        }
        thread.status = if thread.messages.is_empty() {
            ThreadLoadStatus::Failed
        } else {
            ThreadLoadStatus::Ready
        };
        WorkspaceFailureOutcome {
            active: true,
            has_content: !thread.messages.is_empty(),
        }
    }

    pub(crate) fn close_thread(&mut self) -> bool {
        self.thread.take().is_some()
    }

    /// A jump from Activity or search may be displaying a historical slice.
    /// Only a confirmed local send in this pane should leave that slice.
    pub(crate) fn reveal_sent_message(
        &mut self,
        channel_id: &str,
        message_ts: &str,
        thread_ts: Option<&str>,
    ) -> bool {
        let (live, context, focus) = if let Some(root) = thread_ts {
            let Some(thread) = self
                .thread
                .as_mut()
                .filter(|t| t.channel_id == channel_id && t.ts == root)
            else {
                return false;
            };
            (
                &thread.messages,
                &mut thread.context_messages,
                &mut thread.focus_ts,
            )
        } else {
            if self.visible_channel_id() != Some(channel_id) {
                return false;
            }
            let Some(history) = self.channels.get_mut(channel_id) else {
                return false;
            };
            (
                &history.messages,
                &mut history.context_messages,
                &mut history.focus_ts,
            )
        };
        if !live.iter().any(|message| message.ts == message_ts) {
            return false;
        }
        *context = None;
        *focus = Some(message_ts.to_owned());
        true
    }

    pub(crate) fn focus_message(&mut self, location: &SearchMessageLocation) -> bool {
        if self.visible_channel_id() != Some(location.channel_id()) {
            return false;
        }

        if let Some(thread_ts) = location.thread_ts() {
            let Some(thread) = &mut self.thread else {
                return false;
            };
            if thread.channel_id != location.channel_id() || thread.ts != thread_ts {
                return false;
            }
            thread.focus_ts = Some(location.message_ts().to_string());
        } else {
            let Some(history) = self.channels.get_mut(location.channel_id()) else {
                return false;
            };
            history.focus_ts = Some(location.message_ts().to_string());
        }
        true
    }

    pub(crate) fn apply_message_context(
        &mut self,
        location: &SearchMessageLocation,
        messages: Vec<std::sync::Arc<SlackMessage>>,
    ) -> bool {
        if !messages
            .iter()
            .any(|message| message.ts == location.message_ts())
        {
            return false;
        }

        if let Some(thread_ts) = location.thread_ts() {
            let Some(thread) = &mut self.thread else {
                return false;
            };
            if thread.channel_id != location.channel_id()
                || thread.ts != thread_ts
                || thread.focus_ts.as_deref() != Some(location.message_ts())
            {
                return false;
            }
            thread.context_messages = Some(Arc::new(normalize_messages(messages)));
            thread.status = ThreadLoadStatus::Ready;
            return true;
        }

        if self.visible_channel_id() != Some(location.channel_id()) {
            return false;
        }
        let Some(history) = self.channels.get_mut(location.channel_id()) else {
            return false;
        };
        if history.focus_ts.as_deref() != Some(location.message_ts()) {
            return false;
        }
        history.context_messages = Some(Arc::new(normalize_messages(messages)));
        history.loading = false;
        true
    }

    pub(crate) fn take_channel_focus_for_render(
        &mut self,
        channel_id: &str,
        messages: &[std::sync::Arc<SlackMessage>],
    ) -> Option<String> {
        if self.visible_channel_id() != Some(channel_id) {
            return None;
        }
        let history = self.channels.get_mut(channel_id)?;
        let focus_ts = history.focus_ts.as_deref()?;
        messages
            .iter()
            .any(|message| message.ts == focus_ts)
            .then(|| history.focus_ts.take())
            .flatten()
    }

    pub(crate) fn take_thread_focus_for_render(
        &mut self,
        channel_id: &str,
        thread_ts: &str,
        messages: &[std::sync::Arc<SlackMessage>],
    ) -> Option<String> {
        let thread = self.thread.as_mut()?;
        if thread.channel_id != channel_id || thread.ts != thread_ts {
            return None;
        }
        let focus_ts = thread.focus_ts.as_deref()?;
        messages
            .iter()
            .any(|message| message.ts == focus_ts)
            .then(|| thread.focus_ts.take())
            .flatten()
    }

    #[cfg(test)]
    fn channel_focus_ts(&self, channel_id: &str) -> Option<&str> {
        self.channels
            .get(channel_id)
            .and_then(|history| history.focus_ts.as_deref())
    }

    #[cfg(test)]
    fn thread_focus_ts(&self) -> Option<&str> {
        self.thread
            .as_ref()
            .and_then(|thread| thread.focus_ts.as_deref())
    }

    pub(crate) fn fail_search(&mut self) -> WorkspaceFailureOutcome {
        self.search_loading = false;
        WorkspaceFailureOutcome {
            active: self.main_view == MainMessageView::Search,
            has_content: !self.search_results.is_empty(),
        }
    }

    pub(crate) fn fail_files(&mut self) -> WorkspaceFailureOutcome {
        self.files_loading = false;
        WorkspaceFailureOutcome {
            active: self.main_view == MainMessageView::Files,
            has_content: !self.files.is_empty(),
        }
    }

    /// Claims the followed-threads fetch; false while a page is in flight.
    pub(crate) fn start_followed_threads(&mut self) -> bool {
        !std::mem::replace(&mut self.followed_threads_loading, true)
    }

    /// Records a fetched page. A first page replaces the order, later pages
    /// append. Returns whether the Threads view is visible.
    pub(crate) fn apply_followed_threads(
        &mut self,
        keys: Vec<(String, String)>,
        next_cursor: Option<String>,
        append: bool,
    ) -> bool {
        self.followed_threads_loading = false;
        let order = self.followed_thread_keys.get_or_insert_with(Vec::new);
        if !append {
            order.clear();
        }
        for key in keys {
            if !order.contains(&key) {
                order.push(key);
            }
        }
        self.followed_threads_cursor = next_cursor;
        self.main_view == MainMessageView::Threads
    }

    pub(crate) fn fail_followed_threads(&mut self) -> WorkspaceFailureOutcome {
        self.followed_threads_loading = false;
        WorkspaceFailureOutcome {
            active: self.main_view == MainMessageView::Threads,
            has_content: self
                .followed_thread_keys
                .as_ref()
                .is_some_and(|keys| !keys.is_empty()),
        }
    }

    pub(crate) fn fail_saved(&mut self) -> WorkspaceFailureOutcome {
        self.saved_loading = false;
        WorkspaceFailureOutcome {
            active: self.main_view == MainMessageView::Saved,
            has_content: !self.saved_items.is_empty(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn apply_thread(
        &mut self,
        channel_id: &str,
        ts: &str,
        messages: Vec<SlackMessage>,
        has_more: bool,
        next_cursor: Option<String>,
        append_older: bool,
    ) -> ThreadApplyOutcome {
        let Some(thread) = &mut self.thread else {
            return ThreadApplyOutcome::Ignored;
        };
        if thread.channel_id != channel_id || thread.ts != ts {
            return ThreadApplyOutcome::Ignored;
        }

        let was_ready = thread.status == ThreadLoadStatus::Ready;
        let had_context = thread.context_messages.is_some();
        let merged = if append_older {
            merge_message_pages(&thread.messages, messages)
        } else {
            merge_message_refresh(&thread.messages, messages)
        };
        let messages_changed = replace_if_changed(&mut thread.messages, merged);
        thread.status = ThreadLoadStatus::Ready;
        thread.context_messages = None;
        thread.next_cursor = usable_cursor(has_more, next_cursor);
        self.thread_timelines.insert(
            (channel_id.to_string(), ts.to_string()),
            thread.messages.clone(),
        );
        ThreadApplyOutcome::Applied {
            scroll: if append_older {
                WorkspaceScrollBehavior::PreservePrepend
            } else {
                WorkspaceScrollBehavior::StickToBottom
            },
            render: !was_ready || had_context || messages_changed,
        }
    }

    pub(crate) fn complete_thread_load(
        &mut self,
        channel_id: &str,
        ts: &str,
        has_more: bool,
        next_cursor: Option<String>,
        append_older: bool,
    ) -> ThreadApplyOutcome {
        let Some(thread) = &mut self.thread else {
            return ThreadApplyOutcome::Ignored;
        };
        if thread.channel_id != channel_id || thread.ts != ts {
            return ThreadApplyOutcome::Ignored;
        }

        let was_ready = thread.status == ThreadLoadStatus::Ready;
        let had_context = thread.context_messages.is_some();
        thread.status = ThreadLoadStatus::Ready;
        thread.context_messages = None;
        thread.next_cursor = usable_cursor(has_more, next_cursor);
        ThreadApplyOutcome::Applied {
            scroll: if append_older {
                WorkspaceScrollBehavior::PreservePrepend
            } else {
                WorkspaceScrollBehavior::StickToBottom
            },
            render: !was_ready || had_context,
        }
    }

    pub(crate) fn thread_cursor(&self) -> Option<&str> {
        self.thread
            .as_ref()
            .and_then(|thread| thread.next_cursor.as_deref())
    }

    fn apply_timeline_changes(
        &mut self,
        target: &TimelineTarget,
        changes: &[MessageChange],
    ) -> Option<TimelineProjectionApplication> {
        if changes.is_empty() {
            return None;
        }
        let channel_id = target.channel_id();
        let mut search_changed = false;
        let mut saved_changed = false;
        for change in changes {
            match change {
                MessageChange::Upsert(message) => {
                    search_changed |=
                        update_search_message(&mut self.search_results, channel_id, message);
                    saved_changed |=
                        update_saved_message(&mut self.saved_items, channel_id, message);
                }
                MessageChange::Remove { message_ts } => {
                    search_changed |=
                        remove_search_message(&mut self.search_results, channel_id, message_ts);
                    saved_changed |=
                        remove_saved_message(&mut self.saved_items, channel_id, message_ts);
                }
            }
        }

        let (timeline_changed, render, operations) = match target {
            TimelineTarget::Channel(channel_id) => {
                let visible = self.visible_channel_id() == Some(channel_id.as_str());
                let history = self.channels.entry(channel_id.clone()).or_default();
                let operations =
                    timeline_projection_operations(&history.messages, changes, |message| {
                        target.accepts(message)
                    });
                // `operations` lists every effective change, so an empty list
                // leaves the shared list untouched (no copy-on-write).
                let base_changed = !operations.is_empty()
                    && apply_projection_message_changes(
                        Arc::make_mut(&mut history.messages),
                        changes,
                        |message| target.accepts(message),
                    );
                let context_changed = history.context_messages.as_mut().is_some_and(|messages| {
                    apply_context_message_changes(Arc::make_mut(messages), changes)
                });
                if base_changed {
                    history.loaded = history.fetched || !history.messages.is_empty();
                }
                let changed = base_changed || context_changed;
                (changed, visible && changed, operations)
            }
            TimelineTarget::Thread {
                channel_id,
                thread_ts,
            } => {
                let key = (channel_id.clone(), thread_ts.clone());
                let is_open = |thread: &ThreadViewState| {
                    thread.channel_id == *channel_id && thread.ts == *thread_ts
                };
                // The open thread shares this list with the cache; drop its
                // handle so the update below mutates in place instead of
                // copying the whole list on every reply. It gets the cache's
                // list back below.
                let cached = self.thread_timelines.entry(key.clone()).or_default();
                let released = self
                    .thread
                    .as_mut()
                    .filter(|thread| is_open(thread) && Arc::ptr_eq(&thread.messages, cached))
                    .map(|thread| thread.messages = SharedMessages::default())
                    .is_some();
                let (base_changed, projected_messages, operations) = {
                    let messages = self.thread_timelines.entry(key.clone()).or_default();
                    let operations = timeline_projection_operations(messages, changes, |message| {
                        target.accepts(message)
                    });
                    let changed = !operations.is_empty()
                        && apply_projection_message_changes(
                            Arc::make_mut(messages),
                            changes,
                            |message| target.accepts(message),
                        );
                    (
                        changed,
                        (changed || released).then(|| messages.clone()),
                        operations,
                    )
                };
                let active_changed = self
                    .thread
                    .as_mut()
                    .filter(|thread| is_open(thread))
                    .is_some_and(|thread| {
                        if let Some(messages) = projected_messages {
                            thread.messages = messages;
                        }
                        let context_changed =
                            thread.context_messages.as_mut().is_some_and(|context| {
                                apply_context_message_changes(Arc::make_mut(context), changes)
                            });
                        base_changed || context_changed
                    });
                (base_changed || active_changed, active_changed, operations)
            }
        };
        let derived_view_changed = (self.main_view == MainMessageView::Search && search_changed)
            || (self.main_view == MainMessageView::Saved && saved_changed);
        let projection_changed = timeline_changed || search_changed || saved_changed;
        projection_changed.then(|| TimelineProjectionApplication {
            target: target.clone(),
            render,
            derived_view_changed,
            operations,
        })
    }

    pub(crate) fn find_message(&self, channel_id: &str, ts: &str) -> Option<Arc<SlackMessage>> {
        self.channels
            .get(channel_id)
            .and_then(|history| {
                history
                    .context_messages
                    .as_deref()
                    .unwrap_or(&history.messages)
                    .iter()
                    .find(|message| message.ts == ts)
                    .cloned()
            })
            .or_else(|| {
                self.thread
                    .as_ref()
                    .filter(|thread| thread.channel_id == channel_id)
                    .and_then(|thread| {
                        thread
                            .context_messages
                            .as_deref()
                            .unwrap_or(&thread.messages)
                            .iter()
                            .find(|message| message.ts == ts)
                            .cloned()
                    })
            })
            .or_else(|| {
                self.saved_items
                    .iter()
                    .filter(|item| item.channel.as_deref() == Some(channel_id))
                    .filter_map(|item| item.message.as_ref())
                    .find(|message| message.ts == ts)
                    .map(|m| std::sync::Arc::new(m.clone()))
            })
    }

    fn navigate_to(&mut self, view: MainMessageView) {
        self.clear_current_view_loading();
        if let Some(channel_id) = self.visible_channel_id().map(ToString::to_string) {
            if let Some(history) = self.channels.get_mut(&channel_id) {
                history.focus_ts = None;
                history.context_messages = None;
            }
        }
        self.main_view = view;
        self.thread = None;
    }

    fn clear_current_view_loading(&mut self) {
        match self.main_view {
            MainMessageView::Conversation => {
                if let Some(channel_id) = self.last_channel_id.as_deref() {
                    if let Some(history) = self.channels.get_mut(channel_id) {
                        history.loading = false;
                    }
                }
            }
            MainMessageView::Search => self.search_loading = false,
            MainMessageView::Files => self.files_loading = false,
            MainMessageView::Saved => self.saved_loading = false,
            MainMessageView::Threads => self.followed_threads_loading = false,
            MainMessageView::Placeholder => {}
        }
    }

    fn take_channel_scroll(
        &mut self,
        channel_id: &str,
        append_older: bool,
    ) -> WorkspaceScrollBehavior {
        let force_bottom = self
            .channels
            .get_mut(channel_id)
            .is_some_and(|history| std::mem::take(&mut history.force_bottom));
        if append_older {
            WorkspaceScrollBehavior::PreservePrepend
        } else if force_bottom {
            WorkspaceScrollBehavior::Bottom
        } else {
            WorkspaceScrollBehavior::StickToBottom
        }
    }
}

fn update_search_message(
    results: &mut [SearchMatch],
    channel_id: &str,
    message: &SlackMessage,
) -> bool {
    let matches_message = |result: &SearchMatch| {
        result
            .channel
            .as_ref()
            .and_then(|channel| channel.id.as_deref())
            == Some(channel_id)
            && result.ts.as_deref() == Some(message.ts.as_str())
    };
    let text = Some(message.body_text());
    let mut changed = false;
    for result in results.iter_mut().filter(|result| matches_message(result)) {
        if result.text != text {
            result.text.clone_from(&text);
            changed = true;
        }
    }
    changed
}

fn remove_search_message(
    results: &mut Vec<SearchMatch>,
    channel_id: &str,
    message_ts: &str,
) -> bool {
    let previous_len = results.len();
    results.retain(|result| {
        result
            .channel
            .as_ref()
            .and_then(|channel| channel.id.as_deref())
            != Some(channel_id)
            || result.ts.as_deref() != Some(message_ts)
    });
    results.len() != previous_len
}

fn update_saved_message(items: &mut [SavedItem], channel_id: &str, message: &SlackMessage) -> bool {
    let matches_message = |item: &SavedItem| {
        item.channel.as_deref() == Some(channel_id)
            && item.message.as_ref().map(|message| message.ts.as_str()) == Some(message.ts.as_str())
    };
    let mut changed = false;
    for item in items.iter_mut().filter(|item| matches_message(item)) {
        if item.message.as_ref() != Some(message) {
            item.message = Some(message.clone());
            changed = true;
        }
    }
    changed
}

fn remove_saved_message(items: &mut Vec<SavedItem>, channel_id: &str, message_ts: &str) -> bool {
    let previous_len = items.len();
    items.retain(|item| {
        item.channel.as_deref() != Some(channel_id)
            || item.message.as_ref().map(|message| message.ts.as_str()) != Some(message_ts)
    });
    items.len() != previous_len
}

fn usable_cursor(has_more: bool, cursor: Option<String>) -> Option<String> {
    cursor.filter(|cursor| has_more && !cursor.trim().is_empty())
}

fn apply_projection_message_changes(
    messages: &mut Vec<std::sync::Arc<SlackMessage>>,
    changes: &[MessageChange],
    accepts: impl Fn(&SlackMessage) -> bool,
) -> bool {
    let mut changed = false;
    for change in changes {
        match change {
            MessageChange::Upsert(message) if accepts(message) => {
                if let Some(pos) = messages.iter().position(|known| known.ts == message.ts) {
                    if *messages[pos] != **message {
                        messages[pos] = std::sync::Arc::new((**message).clone());
                        changed = true;
                    }
                } else {
                    // messages is sorted descending by ts (newest first).
                    if messages.first().is_none_or(|newest| message.ts > newest.ts) {
                        messages.insert(0, std::sync::Arc::new((**message).clone()));
                    } else if messages.last().is_some_and(|oldest| message.ts < oldest.ts) {
                        messages.push(std::sync::Arc::new((**message).clone()));
                    } else {
                        let idx = messages.partition_point(|known| known.ts > message.ts);
                        messages.insert(idx, std::sync::Arc::new((**message).clone()));
                    }
                    changed = true;
                }
            }
            MessageChange::Upsert(_) => {}
            MessageChange::Remove { message_ts } => {
                if let Some(pos) = messages.iter().position(|known| known.ts == *message_ts) {
                    messages.remove(pos);
                    changed = true;
                }
            }
        }
    }
    changed
}

fn timeline_projection_operations(
    messages: &[std::sync::Arc<SlackMessage>],
    changes: &[MessageChange],
    accepts: impl Fn(&SlackMessage) -> bool,
) -> Vec<TimelineProjectionOperation> {
    let mut known: std::collections::HashMap<&str, &SlackMessage> = messages
        .iter()
        .map(|message| (message.ts.as_str(), message.as_ref()))
        .collect();
    let mut newly_inserted: HashMap<String, Box<SlackMessage>> = HashMap::new();
    let mut operations = Vec::new();
    for change in changes {
        match change {
            MessageChange::Upsert(message) if accepts(message) => {
                let message_ts = message.ts.as_str();
                let existing = known
                    .get(message_ts)
                    .copied()
                    .or_else(|| newly_inserted.get(message_ts).map(|m| m.as_ref()));
                let inserted = existing.is_none();
                if existing != Some(message.as_ref()) {
                    let position = if inserted
                        && !messages.is_empty()
                        && messages
                            .last()
                            .is_some_and(|oldest| slack_timestamp_is_after(&oldest.ts, &message.ts))
                    {
                        TimelineProjectionPosition::Prepend
                    } else {
                        TimelineProjectionPosition::Append
                    };
                    newly_inserted.insert(message.ts.clone(), message.clone());
                    operations.push(TimelineProjectionOperation::Upsert {
                        message: message.clone(),
                        inserted,
                        position,
                    });
                }
            }
            MessageChange::Upsert(_) => {}
            MessageChange::Remove { message_ts } => {
                let existed = known.remove(message_ts.as_str()).is_some()
                    || newly_inserted.remove(message_ts).is_some();
                if existed {
                    operations.push(TimelineProjectionOperation::Remove {
                        message_ts: message_ts.clone(),
                    });
                }
            }
        }
    }
    operations
}

fn apply_context_message_changes(
    messages: &mut Vec<std::sync::Arc<SlackMessage>>,
    changes: &[MessageChange],
) -> bool {
    let mut changed = false;
    for change in changes {
        match change {
            MessageChange::Upsert(message) => {
                let Some(existing) = messages.iter_mut().find(|known| known.ts == message.ts)
                else {
                    continue;
                };
                if **existing != **message {
                    *existing = std::sync::Arc::new((**message).clone());
                    changed = true;
                }
            }
            MessageChange::Remove { message_ts } => {
                let previous_len = messages.len();
                messages.retain(|message| message.ts != *message_ts);
                changed |= messages.len() != previous_len;
            }
        }
    }
    changed
}

enum MergedItem {
    Shared(Arc<SlackMessage>),
    Incoming(usize),
}

struct MergedBatch {
    incoming: Vec<Option<SlackMessage>>,
    items: Vec<MergedItem>,
}

impl MergedBatch {
    fn from_incoming_and_shared(
        incoming: Vec<SlackMessage>,
        shared: impl IntoIterator<Item = Arc<SlackMessage>>,
        incoming_first: bool,
        channel_only: bool,
    ) -> Self {
        let slots: Vec<Option<SlackMessage>> = incoming.into_iter().map(Some).collect();
        let shared_vec: Vec<Arc<SlackMessage>> = shared.into_iter().collect();
        let mut items = Vec::with_capacity(slots.len() + shared_vec.len());

        let push_incoming = |items: &mut Vec<MergedItem>, slots: &[Option<SlackMessage>]| {
            for (idx, slot) in slots.iter().enumerate() {
                if let Some(msg) = slot {
                    if !channel_only || msg.belongs_in_channel_timeline() {
                        items.push(MergedItem::Incoming(idx));
                    }
                }
            }
        };
        let push_shared = |items: &mut Vec<MergedItem>, shared_vec: Vec<Arc<SlackMessage>>| {
            for msg in shared_vec {
                if !channel_only || msg.belongs_in_channel_timeline() {
                    items.push(MergedItem::Shared(msg));
                }
            }
        };

        if incoming_first {
            push_incoming(&mut items, &slots);
            push_shared(&mut items, shared_vec);
        } else {
            push_shared(&mut items, shared_vec);
            push_incoming(&mut items, &slots);
        }

        fn ts_of<'a>(item: &'a MergedItem, slots: &'a [Option<SlackMessage>]) -> &'a str {
            match item {
                MergedItem::Shared(msg) => msg.ts.as_str(),
                MergedItem::Incoming(idx) => slots[*idx].as_ref().map_or("", |msg| msg.ts.as_str()),
            }
        }
        items.sort_by(|left, right| ts_of(right, &slots).cmp(ts_of(left, &slots)));
        items.dedup_by(|left, right| {
            let left_ts = ts_of(left, &slots);
            !left_ts.is_empty() && left_ts == ts_of(right, &slots)
        });

        Self {
            incoming: slots,
            items,
        }
    }

    fn message_at<'a>(slots: &'a [Option<SlackMessage>], item: &'a MergedItem) -> &'a SlackMessage {
        match item {
            MergedItem::Shared(msg) => msg,
            MergedItem::Incoming(idx) => slots[*idx]
                .as_ref()
                .expect("incoming slot populated while inspecting batch"),
        }
    }

    fn matches_arc(
        slots: &[Option<SlackMessage>],
        item: &MergedItem,
        existing: &Arc<SlackMessage>,
    ) -> bool {
        match item {
            MergedItem::Shared(msg) => Arc::ptr_eq(existing, msg) || **existing == **msg,
            MergedItem::Incoming(idx) => {
                let msg = slots[*idx]
                    .as_ref()
                    .expect("incoming slot populated while comparing batch");
                **existing == *msg
            }
        }
    }
}

/// Stores `merged` only when it differs, so an unchanged reload keeps the
/// shared list (and renders holding it) and reports no change without
/// cloning existing messages or allocating new `Arc`s for unchanged entries.
fn replace_if_changed(messages: &mut SharedMessages, mut merged: MergedBatch) -> bool {
    if messages.len() == merged.items.len()
        && messages
            .iter()
            .zip(merged.items.iter())
            .all(|(old, new)| MergedBatch::matches_arc(&merged.incoming, new, old))
    {
        return false;
    }
    let old_by_ts: std::collections::HashMap<&str, &Arc<SlackMessage>> =
        messages.iter().map(|m| (m.ts.as_str(), m)).collect();
    let mut new_messages = Vec::with_capacity(merged.items.len());
    let items = std::mem::take(&mut merged.items);
    for item in items {
        let matched_old = {
            let ts = MergedBatch::message_at(&merged.incoming, &item).ts.as_str();
            old_by_ts
                .get(ts)
                .copied()
                .filter(|old| MergedBatch::matches_arc(&merged.incoming, &item, old))
        };
        if let Some(old) = matched_old {
            new_messages.push(Arc::clone(old));
            continue;
        }
        let shared = match item {
            MergedItem::Shared(msg) => msg,
            MergedItem::Incoming(idx) => Arc::new(
                merged.incoming[idx]
                    .take()
                    .expect("each incoming message index appears at most once"),
            ),
        };
        new_messages.push(shared);
    }
    *messages = Arc::new(new_messages);
    true
}

fn normalize_messages(mut messages: Vec<Arc<SlackMessage>>) -> Vec<Arc<SlackMessage>> {
    messages.sort_by(|left, right| right.ts.cmp(&left.ts));
    messages.dedup_by(|left, right| !left.ts.is_empty() && left.ts == right.ts);
    messages
}

fn merge_message_pages(existing: &[Arc<SlackMessage>], page: Vec<SlackMessage>) -> MergedBatch {
    MergedBatch::from_incoming_and_shared(page, existing.iter().cloned(), false, false)
}

fn merge_message_refresh(
    existing: &[Arc<SlackMessage>],
    snapshot: Vec<SlackMessage>,
) -> MergedBatch {
    MergedBatch::from_incoming_and_shared(snapshot, existing.iter().cloned(), true, false)
}

fn merge_channel_message_pages(
    existing: &[Arc<SlackMessage>],
    page: Vec<SlackMessage>,
) -> MergedBatch {
    MergedBatch::from_incoming_and_shared(page, existing.iter().cloned(), true, true)
}

/// The server page replaces the list, except ephemeral messages (a /giphy
/// preview): history never returns them, so they live only in memory.
fn merge_channel_message_refresh(
    existing: &[Arc<SlackMessage>],
    snapshot: Vec<SlackMessage>,
) -> MergedBatch {
    let ephemerals = existing
        .iter()
        .filter(|message| message.is_ephemeral == Some(true))
        .cloned();
    MergedBatch::from_incoming_and_shared(snapshot, ephemerals, true, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_pipeline::{
        MessageChange, TimelineTarget, WorkspaceBootstrapData, WorkspaceChange, WorkspacePatch,
        WorkspaceRevision,
    };

    fn message(ts: &str, text: &str) -> SlackMessage {
        SlackMessage {
            ts: ts.to_string(),
            text: Some(text.to_string()),
            ..SlackMessage::default()
        }
    }

    fn thread_message(ts: &str, thread_ts: &str, text: &str) -> SlackMessage {
        SlackMessage {
            thread_ts: Some(thread_ts.to_string()),
            ..message(ts, text)
        }
    }

    fn apply_fresh(
        state: &mut WorkspaceViewState,
        channel_id: &str,
        messages: Vec<SlackMessage>,
    ) -> HistoryApplyOutcome {
        state.apply_history(channel_id, messages, false, None, false, false)
    }

    fn conversation(id: &str, name: &str) -> crate::models::SlackConversation {
        crate::models::SlackConversation {
            id: id.to_string(),
            name: Some(name.to_string()),
            is_channel: Some(true),
            ..Default::default()
        }
    }

    fn conversation_patch(revision: WorkspaceRevision, change: WorkspaceChange) -> WorkspacePatch {
        WorkspacePatch::new(revision, vec![change]).unwrap()
    }

    #[test]
    fn conversation_patch_consumer_accepts_gaps_and_rejects_stale_or_duplicate_rollbacks() {
        let state = WorkspaceSessionState::default();
        let revision_one = WorkspaceRevision::INITIAL.successor();
        let revision_two = revision_one.successor();
        let revision_three = revision_two.successor();
        let revision_four = revision_three.successor();

        let bootstrap = conversation_patch(
            revision_one,
            WorkspaceChange::BootstrapReset(WorkspaceBootstrapData {
                conversations: vec![conversation("C1", "old")],
                ..Default::default()
            }),
        );
        let bootstrap_application = state.apply_workspace_patch(&bootstrap).unwrap();
        assert!(bootstrap_application.conversation_changed());
        assert!(bootstrap_application.conversation_reset());
        assert!(bootstrap_application.conversation_structure_changed());
        assert!(bootstrap_application.changed_conversation_ids().is_empty());
        state.view.borrow_mut().select_conversation("C1");

        let newer = conversation_patch(
            revision_three,
            WorkspaceChange::ConversationUpsert(conversation("C1", "new")),
        );
        let newer_application = state.apply_workspace_patch(&newer).unwrap();
        assert!(newer_application.conversation_changed());
        assert!(!newer_application.conversation_reset());
        assert!(newer_application.conversation_structure_changed());
        assert_eq!(
            newer_application.changed_conversation_ids(),
            &["C1".to_string()]
        );
        assert_eq!(state.workspace_patch_revision(), revision_three);

        let duplicate = conversation_patch(
            revision_three,
            WorkspaceChange::ConversationRemoved {
                channel_id: "C1".to_string(),
            },
        );
        assert!(state.apply_workspace_patch(&duplicate).is_none());
        let stale = conversation_patch(
            revision_two,
            WorkspaceChange::ConversationUpsert(conversation("C1", "rollback")),
        );
        assert!(state.apply_workspace_patch(&stale).is_none());
        assert_eq!(
            state
                .conversations
                .borrow()
                .get("C1")
                .and_then(|conversation| conversation.name.as_deref()),
            Some("new")
        );
        assert_eq!(
            state.view.borrow().visible_channel_id(),
            Some("C1"),
            "rejected patches must not mutate navigation"
        );

        let removal = conversation_patch(
            revision_four,
            WorkspaceChange::ConversationRemoved {
                channel_id: "C1".to_string(),
            },
        );
        let application = state.apply_workspace_patch(&removal).unwrap();
        assert!(application.conversation_structure_changed());
        assert_eq!(application.removals().len(), 1);
        assert_eq!(application.removals()[0].channel_id(), "C1");
        assert!(application.removals()[0].was_visible());
        assert_eq!(application.changed_conversation_ids(), &["C1".to_string()]);
        assert!(state.conversations.borrow().get("C1").is_none());
        assert_eq!(state.view.borrow().visible_channel_id(), None);
    }

    #[test]
    fn conversation_patch_change_ids_are_sorted_and_deduplicated_once() {
        let state = WorkspaceSessionState::default();
        let patch = WorkspacePatch::new(
            WorkspaceRevision::INITIAL.successor(),
            vec![
                WorkspaceChange::ConversationUpsert(conversation("C2", "two")),
                WorkspaceChange::ConversationUpsert(conversation("C1", "one")),
                WorkspaceChange::ConversationMetadataUpsert(conversation("C2", "updated")),
            ],
        )
        .unwrap();

        let application = state.apply_workspace_patch(&patch).unwrap();

        assert_eq!(
            application.changed_conversation_ids(),
            &["C1".to_string(), "C2".to_string()]
        );
        assert!(application.conversation_structure_changed());
    }

    #[test]
    fn conversation_reset_subsumes_later_per_conversation_change_ids() {
        let state = WorkspaceSessionState::default();
        let patch = WorkspacePatch::new(
            WorkspaceRevision::INITIAL.successor(),
            vec![
                WorkspaceChange::BootstrapReset(WorkspaceBootstrapData {
                    conversations: vec![conversation("C1", "one")],
                    ..Default::default()
                }),
                WorkspaceChange::ConversationUpsert(conversation("C2", "two")),
            ],
        )
        .unwrap();

        let application = state.apply_workspace_patch(&patch).unwrap();

        assert!(application.conversation_reset());
        assert!(application.changed_conversation_ids().is_empty());
        assert!(state.conversations.borrow().get("C2").is_some());
    }

    #[test]
    fn workspace_lifecycle_connects_syncs_and_becomes_ready() {
        let connecting =
            WorkspaceLifecycle::default().transition(WorkspaceLifecycleEvent::ConnectRequested);
        assert_eq!(connecting, WorkspaceLifecycle::Connecting);

        let syncing = connecting.transition(WorkspaceLifecycleEvent::Authenticated);
        assert_eq!(syncing, WorkspaceLifecycle::Syncing);

        assert_eq!(
            syncing.transition(WorkspaceLifecycleEvent::SyncCompleted),
            WorkspaceLifecycle::Ready
        );
    }

    #[test]
    fn workspace_session_owns_and_applies_lifecycle_transitions() {
        let session = WorkspaceSessionState::default();
        assert_eq!(session.lifecycle(), WorkspaceLifecycle::Disconnected);

        assert_eq!(
            session.transition_lifecycle(WorkspaceLifecycleEvent::ConnectRequested),
            WorkspaceLifecycle::Connecting
        );
        assert_eq!(session.lifecycle(), WorkspaceLifecycle::Connecting);
    }

    #[test]
    fn workspace_lifecycle_recovers_from_degraded_through_sync() {
        let degraded =
            WorkspaceLifecycle::Ready.transition(WorkspaceLifecycleEvent::RetryableFailure);
        assert_eq!(degraded, WorkspaceLifecycle::Degraded);

        let syncing = degraded.transition(WorkspaceLifecycleEvent::RecoveryStarted);
        assert_eq!(syncing, WorkspaceLifecycle::Syncing);
        assert_eq!(
            syncing.transition(WorkspaceLifecycleEvent::SyncCompleted),
            WorkspaceLifecycle::Ready
        );
    }

    #[test]
    fn workspace_lifecycle_handles_authentication_failure_and_reconnect() {
        let authentication_required = WorkspaceLifecycle::Connecting
            .transition(WorkspaceLifecycleEvent::AuthenticationFailed);
        assert_eq!(
            authentication_required,
            WorkspaceLifecycle::AuthenticationRequired
        );
        assert_eq!(
            authentication_required.transition(WorkspaceLifecycleEvent::ConnectRequested),
            WorkspaceLifecycle::Connecting
        );
    }

    #[test]
    fn workspace_lifecycle_sign_out_resets_every_nonterminal_state() {
        for lifecycle in [
            WorkspaceLifecycle::Connecting,
            WorkspaceLifecycle::Syncing,
            WorkspaceLifecycle::Ready,
            WorkspaceLifecycle::Degraded,
            WorkspaceLifecycle::AuthenticationRequired,
        ] {
            assert_eq!(
                lifecycle.transition(WorkspaceLifecycleEvent::SignedOut),
                WorkspaceLifecycle::Disconnected
            );
        }
    }

    #[test]
    fn workspace_lifecycle_startup_failure_is_terminal_until_reset() {
        let failed =
            WorkspaceLifecycle::Disconnected.transition(WorkspaceLifecycleEvent::StartupFailed);
        assert_eq!(failed, WorkspaceLifecycle::StartupFailed);
        assert_eq!(
            failed.transition(WorkspaceLifecycleEvent::ConnectRequested),
            WorkspaceLifecycle::StartupFailed
        );
        assert_eq!(
            failed.transition(WorkspaceLifecycleEvent::SignedOut),
            WorkspaceLifecycle::Disconnected
        );
    }

    #[test]
    fn followed_threads_first_page_replaces_order_and_later_pages_append() {
        let mut state = WorkspaceViewState::default();
        state.show_threads();
        assert!(state.start_followed_threads());
        assert!(!state.start_followed_threads());
        let key = |channel: &str, ts: &str| (channel.to_string(), ts.to_string());

        assert!(state.apply_followed_threads(
            vec![key("C1", "2.0"), key("C2", "1.0")],
            Some("1.5".into()),
            false,
        ));
        state.apply_followed_threads(vec![key("C2", "1.0"), key("C3", "0.5")], None, true);
        assert_eq!(
            state.followed_thread_keys(),
            Some(&[key("C1", "2.0"), key("C2", "1.0"), key("C3", "0.5")][..])
        );
        assert_eq!(state.followed_threads_cursor(), None);

        state.apply_followed_threads(vec![key("C9", "9.0")], None, false);
        assert_eq!(state.followed_thread_keys(), Some(&[key("C9", "9.0")][..]));
        assert!(state.start_followed_threads());
        assert!(state.fail_followed_threads().has_content);
    }

    #[test]
    fn history_refresh_keeps_ephemeral_messages() {
        let mut state = WorkspaceViewState::default();
        let mut preview = message("1700000010.000100", "giphy preview");
        preview.is_ephemeral = Some(true);
        apply_fresh(
            &mut state,
            "C1",
            vec![message("1700000009.000100", "older"), preview],
        );

        apply_fresh(
            &mut state,
            "C1",
            vec![
                message("1700000009.000100", "older"),
                message("1700000008.000100", "oldest"),
            ],
        );

        let texts = state
            .channel_messages("C1")
            .iter()
            .map(|message| message.text.as_deref().unwrap_or_default())
            .collect::<Vec<_>>();
        assert_eq!(texts, ["giphy preview", "older", "oldest"]);
    }

    #[test]
    fn reset_clears_navigation_payloads_cursors_and_loading() {
        let mut state = WorkspaceViewState::default();
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RequestFresh
        );
        state.apply_history(
            "C1",
            vec![message("2", "new")],
            true,
            Some("next".into()),
            false,
            false,
        );
        assert_eq!(
            state.open_thread("C1", "2"),
            ThreadOpenOutcome::RequestFresh
        );
        state.apply_thread(
            "C1",
            "2",
            vec![message("2", "parent")],
            true,
            Some("thread-next".into()),
            false,
        );
        state.start_search();
        state.apply_search_results(vec![SearchMatch {
            text: Some("match".into()),
            ..SearchMatch::default()
        }]);
        state.start_files();
        state.apply_files(vec![SlackFile {
            id: Some("F1".into()),
            ..SlackFile::default()
        }]);
        state.start_saved();
        state.apply_saved(vec![SavedItem {
            channel: Some("C1".into()),
            message: Some(message("2", "saved")),
            ..SavedItem::default()
        }]);
        state.start_search();

        state.reset();

        assert_eq!(state.main_view(), MainMessageView::Placeholder);
        assert_eq!(state.last_channel_id(), None);
        assert_eq!(state.visible_channel_id(), None);
        assert_eq!(state.selected_thread_ts(), None);
        assert!(state.channels.is_empty());
        assert!(state.search_results().is_empty());
        assert!(state.files().is_empty());
        assert!(state.saved_items().is_empty());
        assert!(!state.search_loading());
        assert!(!state.files_loading());
        assert!(!state.saved_loading());
    }

    #[test]
    fn workspace_session_reset_clears_its_canonical_domain_state() {
        let session = WorkspaceSessionState::default();
        *session.conversations.borrow_mut() =
            ConversationCatalog::from_cached([crate::models::SlackConversation {
                id: "C1".to_string(),
                ..Default::default()
            }]);
        session.view.borrow_mut().show_threads();
        let mut thread_root = message("1", "thread root");
        thread_root.reply_count = Some(1);
        session
            .threads
            .borrow_mut()
            .observe_history("C1", &[thread_root]);
        assert!(session.threads.borrow().get("C1", "1").is_some());

        session.reset();

        assert!(session.conversations.borrow().is_empty());
        assert_eq!(
            session.view.borrow().main_view(),
            MainMessageView::Placeholder
        );
        assert!(session.threads.borrow().get("C1", "1").is_none());
    }

    #[test]
    fn workspace_patch_alone_hydrates_and_replaces_the_thread_catalog() {
        let session = WorkspaceSessionState::default();
        let mut catalog = ThreadCatalog::default();
        let mut root = message("1", "thread root");
        root.reply_count = Some(1);
        catalog.observe_history("C1", &[root]);
        let records = catalog.into_records();
        let revision_one = WorkspaceRevision::INITIAL.successor();

        let hydrated = session
            .apply_workspace_patch(&conversation_patch(
                revision_one,
                WorkspaceChange::BootstrapReset(WorkspaceBootstrapData {
                    threads: records.clone(),
                    ..Default::default()
                }),
            ))
            .unwrap();

        assert!(hydrated.thread_catalog_changed());
        assert_eq!(session.threads.borrow().clone().into_records(), records);

        let replaced = session
            .apply_workspace_patch(&conversation_patch(
                revision_one.successor(),
                WorkspaceChange::ThreadCatalogChanged(Vec::new()),
            ))
            .unwrap();

        assert!(replaced.thread_catalog_changed());
        assert!(replaced.selected_thread_record_changed());
        assert!(session.threads.borrow().clone().into_records().is_empty());
    }

    #[test]
    fn thread_catalog_upsert_flags_only_the_open_thread() {
        let mut catalog = ThreadCatalog::default();
        let mut root = message("1", "thread root");
        root.reply_count = Some(1);
        catalog.observe_history("C1", &[root]);
        let records = catalog.into_records();
        let upsert_with_open_thread = |open: Option<(&str, &str)>| {
            let session = WorkspaceSessionState::default();
            if let Some((channel_id, thread_ts)) = open {
                let mut view = session.view.borrow_mut();
                view.select_conversation(channel_id);
                view.open_thread(channel_id, thread_ts);
            }
            session
                .apply_workspace_patch(&conversation_patch(
                    WorkspaceRevision::INITIAL.successor(),
                    WorkspaceChange::ThreadCatalogChanged(records.clone()),
                ))
                .unwrap()
        };

        let open = upsert_with_open_thread(Some(("C1", "1")));
        assert!(open.thread_catalog_changed());
        assert!(open.selected_thread_record_changed());
        assert!(!upsert_with_open_thread(Some(("C1", "2"))).selected_thread_record_changed());
        assert!(!upsert_with_open_thread(None).selected_thread_record_changed());
    }

    fn projected_user(id: &str, name: &str) -> SlackUser {
        SlackUser {
            id: Some(id.into()),
            name: Some(name.into()),
            profile: Some(crate::models::SlackUserProfile {
                image_72: Some(format!("https://avatars.example/{id}.png")),
                status_text: Some("Focus".into()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn identical_users_reset_reports_no_change() {
        let session = WorkspaceSessionState::default();
        let users = vec![projected_user("U1", "ada"), projected_user("U2", "bob")];
        let revision = WorkspaceRevision::INITIAL.successor();
        let first = session
            .apply_workspace_patch(&conversation_patch(
                revision,
                WorkspaceChange::UsersReset(users.clone()),
            ))
            .unwrap();
        assert_eq!(first.changed_user_ids(), &["U1", "U2"]);
        let stamp = session.users.stamp();

        let mut renamed = users.clone();
        renamed[1].name = Some("robert".into());
        let again = session
            .apply_workspace_patch(&conversation_patch(
                revision.successor(),
                WorkspaceChange::UsersReset(users),
            ))
            .unwrap();
        assert!(!again.users_reset());
        assert!(again.changed_user_ids().is_empty());
        assert_eq!(
            session.users.stamp(),
            stamp,
            "a no-op reset must not restamp"
        );

        let changed = session
            .apply_workspace_patch(&conversation_patch(
                revision.successor().successor(),
                WorkspaceChange::UsersReset(renamed),
            ))
            .unwrap();
        assert!(changed.users_reset());
        assert_eq!(changed.changed_user_ids(), &["U2"]);
    }

    #[test]
    fn remove_expired_statuses_drops_only_expired_ones() {
        let directory = UserDirectoryState::default();
        let status = |expiration| crate::models::SlackUserStatus {
            text: "Away".to_string(),
            emoji: ":house:".to_string(),
            expiration,
        };
        *directory.user_statuses.borrow_mut() = Arc::new(HashMap::from([
            ("U_EXPIRED".to_string(), status(100)),
            ("U_LATER".to_string(), status(200)),
            ("U_FOREVER".to_string(), status(0)),
        ]));
        let held = directory.user_statuses.borrow().clone();

        assert_eq!(
            directory.remove_expired_statuses(150),
            HashSet::from(["U_EXPIRED".to_string()])
        );
        let statuses = directory.user_statuses.borrow().clone();
        let mut remaining = statuses.keys().cloned().collect::<Vec<_>>();
        remaining.sort();
        assert_eq!(remaining, ["U_FOREVER", "U_LATER"]);
        assert_eq!(held.len(), 3, "held snapshots stay untouched");

        // Nothing expired: the shared map is not copied.
        assert!(directory.remove_expired_statuses(150).is_empty());
        assert!(Arc::ptr_eq(&statuses, &directory.user_statuses.borrow()));
    }

    #[test]
    fn user_projection_reports_only_changed_users_and_drops_removed_ones() {
        let directory = UserDirectoryState::default();
        let ada = projected_user("U1", "ada");
        let bob = projected_user("U2", "bob");
        let mut changed = directory.project_users([&ada, &bob], true);
        let mut changed_ids = changed.drain().collect::<Vec<_>>();
        changed_ids.sort();
        assert_eq!(changed_ids, ["U1", "U2"]);
        assert_eq!(
            directory.user_names.borrow().get("U1").map(String::as_str),
            Some("ada")
        );
        assert!(directory.user_statuses.borrow().contains_key("U2"));

        let mut cleared = bob.clone();
        cleared.profile.as_mut().unwrap().status_text = Some(String::new());
        assert_eq!(
            directory.project_users([&cleared], false),
            HashSet::from(["U2".to_string()])
        );
        assert!(!directory.user_statuses.borrow().contains_key("U2"));

        // A reload replaces values the user lacks; a partial update keeps them.
        let mut renamed = ada.clone();
        renamed.profile.as_mut().unwrap().image_72 = None;
        assert!(directory.project_users([&renamed], false).is_empty());
        assert!(directory.user_avatar_urls.borrow().contains_key("U1"));
        assert_eq!(
            directory.project_users([&renamed], true),
            HashSet::from(["U1".to_string()])
        );
        assert!(!directory.user_avatar_urls.borrow().contains_key("U1"));

        assert_eq!(
            directory.remove_users(&["U2".to_string()]),
            HashSet::from(["U2".to_string()])
        );
        assert!(!directory.user_names.borrow().contains_key("U2"));
        assert!(!directory.user_search_aliases.borrow().contains_key("U2"));
        assert!(directory.remove_users(&["U2".to_string()]).is_empty());
    }

    #[test]
    fn perf_guard_no_op_user_updates_copy_no_shared_user_maps() {
        // Timeline render contexts and the conversation titles cache hold
        // clones of these `Arc`s, so an unconditional `Arc::make_mut` deep
        // copied every map and invalidated every pointer-keyed cache.
        let directory = UserDirectoryState::default();
        let users = (0..50)
            .map(|index| projected_user(&format!("U{index}"), &format!("user{index}")))
            .collect::<Vec<_>>();
        directory.project_users(&users, true);
        let held = (
            directory.user_names.borrow().clone(),
            directory.user_full_names.borrow().clone(),
            directory.user_avatar_urls.borrow().clone(),
            directory.bot_user_ids.borrow().clone(),
            directory.user_statuses.borrow().clone(),
        );

        for _ in 0..20 {
            assert!(directory.project_users(&users[..3], false).is_empty());
        }
        assert!(directory.project_users(&users, true).is_empty());
        assert!(directory
            .merge_user_names(vec![("U1".to_string(), "user1".to_string())])
            .is_empty());

        assert!(Arc::ptr_eq(&held.0, &directory.user_names.borrow()));
        assert!(Arc::ptr_eq(&held.1, &directory.user_full_names.borrow()));
        assert!(Arc::ptr_eq(&held.2, &directory.user_avatar_urls.borrow()));
        assert!(Arc::ptr_eq(&held.3, &directory.bot_user_ids.borrow()));
        assert!(Arc::ptr_eq(&held.4, &directory.user_statuses.borrow()));
    }

    #[test]
    fn workspace_patch_alone_hydrates_updates_and_clears_users() {
        let session = WorkspaceSessionState::default();
        let revision_one = WorkspaceRevision::INITIAL.successor();
        let user = SlackUser {
            id: Some("U1".into()),
            name: Some("old".into()),
            ..Default::default()
        };

        let hydrated = session
            .apply_workspace_patch(&conversation_patch(
                revision_one,
                WorkspaceChange::BootstrapReset(WorkspaceBootstrapData {
                    users: vec![user],
                    ..Default::default()
                }),
            ))
            .unwrap();
        assert!(hydrated.users_reset());
        assert_eq!(hydrated.changed_user_ids(), &["U1"]);

        let updated = session
            .apply_workspace_patch(&conversation_patch(
                revision_one.successor(),
                WorkspaceChange::UserUpsert(SlackUser {
                    id: Some("U1".into()),
                    name: Some("new".into()),
                    ..Default::default()
                }),
            ))
            .unwrap();
        assert!(!updated.users_reset());
        assert_eq!(updated.changed_user_ids(), &["U1"]);
        assert_eq!(
            session
                .users
                .borrow()
                .get("U1")
                .and_then(|user| user.name.as_deref()),
            Some("new")
        );

        let cleared = session
            .apply_workspace_patch(&conversation_patch(
                revision_one.successor().successor(),
                WorkspaceChange::UsersReset(Vec::new()),
            ))
            .unwrap();
        assert!(cleared.users_reset());
        assert_eq!(cleared.changed_user_ids(), &["U1"]);
        assert!(session.users.borrow().is_empty());
    }

    #[test]
    fn workspace_patch_projects_timelines_and_keeps_derived_surfaces_fresh() {
        let session = WorkspaceSessionState::default();
        {
            let mut view = session.view.borrow_mut();
            view.select_conversation("C1");
            view.apply_search_results(vec![SearchMatch {
                channel: Some(crate::models::SlackSearchChannel {
                    id: Some("C1".into()),
                    ..Default::default()
                }),
                ts: Some("1".into()),
                text: Some("old".into()),
                ..Default::default()
            }]);
            view.apply_saved(vec![SavedItem {
                channel: Some("C1".into()),
                message: Some(message("1", "old")),
                ..Default::default()
            }]);
        }
        let revision_one = WorkspaceRevision::INITIAL.successor();
        let changed = session
            .apply_workspace_patch(&conversation_patch(
                revision_one,
                WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(message("1", "new")))],
                },
            ))
            .unwrap();

        assert_eq!(changed.timeline_changes().len(), 1);
        assert_eq!(
            changed.timeline_changes()[0].target(),
            &TimelineTarget::Channel("C1".into())
        );
        assert!(changed.timeline_changes()[0].render());
        let view = session.view.borrow();
        assert_eq!(view.channel_messages("C1")[0].body_text(), "new");
        assert_eq!(view.search_results()[0].text.as_deref(), Some("new"));
        assert_eq!(
            view.saved_items()[0].message.as_ref().unwrap().body_text(),
            "new"
        );
        drop(view);

        let thread_changed = session
            .apply_workspace_patch(&conversation_patch(
                revision_one.successor(),
                WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Thread {
                        channel_id: "C1".into(),
                        thread_ts: "1".into(),
                    },
                    changes: vec![MessageChange::Upsert(Box::new(thread_message(
                        "2", "1", "reply",
                    )))],
                },
            ))
            .unwrap();
        assert!(!thread_changed.timeline_changes()[0].render());
        let mut view = session.view.borrow_mut();
        assert_eq!(
            view.open_thread("C1", "1"),
            ThreadOpenOutcome::RenderCachedAndRefresh
        );
        assert_eq!(view.current_thread_messages()[0].body_text(), "reply");
        drop(view);

        session
            .apply_workspace_patch(&conversation_patch(
                revision_one.successor().successor(),
                WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Remove {
                        message_ts: "1".into(),
                    }],
                },
            ))
            .unwrap();
        let view = session.view.borrow();
        assert!(view.channel_messages("C1").is_empty());
        assert!(view.search_results().is_empty());
        assert!(view.saved_items().is_empty());
    }

    #[test]
    fn conversation_selection_covers_fresh_await_and_current() {
        let mut state = WorkspaceViewState::default();

        let fresh = state.select_conversation("C1");
        assert_eq!(fresh.decision, ConversationSelectionDecision::RequestFresh);
        assert!(fresh.decision.requests_history());
        assert_eq!(fresh.scroll, None);

        let awaiting = state.select_conversation("C1");
        assert_eq!(awaiting.decision, ConversationSelectionDecision::AwaitFresh);
        assert!(!awaiting.decision.requests_history());

        let applied = apply_fresh(&mut state, "C1", vec![message("1", "hello")]);
        assert!(applied.visible);
        assert!(applied.notify_new_messages);
        assert_eq!(applied.scroll, Some(WorkspaceScrollBehavior::Bottom));

        let current = state.select_conversation("C1");
        assert_eq!(
            current.decision,
            ConversationSelectionDecision::RenderCurrent
        );
        assert_eq!(current.scroll, Some(WorkspaceScrollBehavior::StickToBottom));
    }

    #[test]
    fn conversation_open_sessions_increment_generation_and_reject_stale_commits() {
        let mut coordinator = ConversationOpenCoordinator::default();
        let first = coordinator.begin("C1", ConversationOpenIntent::Latest);
        let second = coordinator.begin("C2", ConversationOpenIntent::Latest);

        assert!(second > first);
        assert!(!coordinator.commit_position(first));
        assert_eq!(
            coordinator.resolve_position(second, "C2", &[message("1", "one").into()]),
            Some(ConversationOpenPosition::Latest)
        );
        assert!(coordinator.commit_position(second));
        assert_eq!(
            coordinator.active_phase(),
            Some(ConversationOpenPhase::Interactive)
        );
    }

    #[test]
    fn conversation_open_target_is_explicit_message_otherwise_latest() {
        assert_eq!(
            ConversationOpenIntent::choose(Some("42")),
            ConversationOpenIntent::Message("42".to_string())
        );
        assert_eq!(
            ConversationOpenIntent::choose(Some("  ")),
            ConversationOpenIntent::Latest
        );
        assert_eq!(
            ConversationOpenIntent::choose(None),
            ConversationOpenIntent::Latest
        );
    }

    #[test]
    fn conversation_open_session_pins_the_first_resolved_target() {
        let mut coordinator = ConversationOpenCoordinator::default();
        let generation = coordinator.begin("C1", ConversationOpenIntent::Message("3".to_string()));

        assert_eq!(
            coordinator.resolve_position(
                generation,
                "C1",
                &[message("4", "four").into(), message("3", "three").into()],
            ),
            Some(ConversationOpenPosition::Message("3".to_string()))
        );
        // The pinned target survives a later history page that no longer
        // contains it, which an unpinned resolution would fail to produce.
        assert_eq!(
            coordinator.resolve_position(
                generation,
                "C1",
                &[
                    message("4", "four").into(),
                    message("2.5", "earlier").into()
                ],
            ),
            Some(ConversationOpenPosition::Message("3".to_string()))
        );
    }

    #[test]
    fn conversation_open_session_stops_automatic_positioning_after_user_interaction() {
        let mut coordinator = ConversationOpenCoordinator::default();
        let generation = coordinator.begin("C1", ConversationOpenIntent::Latest);
        assert_eq!(
            coordinator.resolve_position(generation, "C1", &[message("1", "one").into()]),
            Some(ConversationOpenPosition::Latest)
        );

        assert!(coordinator.note_user_interaction(generation));
        assert_eq!(
            coordinator.resolve_position(generation, "C1", &[message("2", "two").into()]),
            None
        );
        assert!(!coordinator.commit_position(generation));
    }

    #[test]
    fn conversation_open_session_holds_reconciliation_until_initial_commit() {
        let mut coordinator = ConversationOpenCoordinator::default();
        let generation = coordinator.begin("C1", ConversationOpenIntent::Latest);
        assert_eq!(
            coordinator.resolve_position(generation, "C1", &[message("1", "one").into()]),
            Some(ConversationOpenPosition::Latest)
        );

        assert_eq!(
            coordinator.note_render_requested(generation),
            Some(ConversationOpenRenderAction::InitialDocument)
        );
        assert_eq!(
            coordinator.note_render_requested(generation),
            Some(ConversationOpenRenderAction::HoldReconciliation)
        );
        assert!(coordinator.commit_position(generation));
        assert!(coordinator.take_pending_reconciliation(generation));
        assert!(!coordinator.take_pending_reconciliation(generation));
        assert_eq!(
            coordinator.note_render_requested(generation),
            Some(ConversationOpenRenderAction::Reconcile)
        );
    }

    #[test]
    fn conversation_open_session_waits_for_an_explicit_target_and_rejects_other_channels() {
        let mut coordinator = ConversationOpenCoordinator::default();
        let generation =
            coordinator.begin("C1", ConversationOpenIntent::Message("target".to_string()));

        assert_eq!(
            coordinator.resolve_position(generation, "C2", &[message("target", "wrong").into()]),
            None
        );
        assert_eq!(
            coordinator.resolve_position(generation, "C1", &[message("other", "cached").into()]),
            None
        );
        assert_eq!(
            coordinator.resolve_position(generation, "C1", &[message("target", "context").into()]),
            Some(ConversationOpenPosition::Message("target".to_string()))
        );
    }

    #[test]
    fn removing_selected_conversation_clears_navigation_and_cached_history() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        assert_eq!(state.visible_channel_id(), Some("C1"));

        state.remove_conversation("C1");

        assert_eq!(state.visible_channel_id(), None);
        assert_eq!(state.last_channel_id(), None);
        assert_eq!(state.main_view(), MainMessageView::Placeholder);
        assert!(!state.channels.contains_key("C1"));
    }

    #[test]
    fn removing_last_conversation_does_not_interrupt_another_main_view() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        state.show_threads();

        state.remove_conversation("C1");

        assert_eq!(state.last_channel_id(), None);
        assert_eq!(state.main_view(), MainMessageView::Threads);
    }

    #[test]
    fn conversation_selection_covers_cached_refresh_and_cached_loading() {
        let mut state = WorkspaceViewState::default();
        let inactive = apply_fresh(&mut state, "C1", vec![message("1", "cached")]);
        assert!(!inactive.visible);

        let cached_refresh = state.select_conversation("C1");
        assert_eq!(
            cached_refresh.decision,
            ConversationSelectionDecision::RenderCachedAndRefresh
        );
        assert!(cached_refresh.decision.requests_history());
        assert_eq!(cached_refresh.scroll, Some(WorkspaceScrollBehavior::Bottom));

        state.show_threads();
        let cached_again = state.select_conversation("C1");
        assert_eq!(
            cached_again.decision,
            ConversationSelectionDecision::RenderCachedAndRefresh
        );

        apply_fresh(&mut state, "C2", vec![message("2", "other cached")]);
        assert!(state.begin_history_request("C2"));
        let cached_loading = state.select_conversation("C2");
        assert_eq!(
            cached_loading.decision,
            ConversationSelectionDecision::RenderCached
        );
        assert!(!cached_loading.decision.requests_history());
        assert!(!state.begin_history_request("C2"));
    }

    #[test]
    fn loaded_empty_history_is_distinct_from_never_loaded_history() {
        let mut state = WorkspaceViewState::default();
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RequestFresh
        );
        let loaded_empty = apply_fresh(&mut state, "C1", Vec::new());
        assert!(loaded_empty.visible);

        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RenderCurrent
        );
        state.show_threads();
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RenderCachedAndRefresh
        );
    }

    #[test]
    fn leaving_a_loading_view_allows_it_to_be_requested_again() {
        let mut state = WorkspaceViewState::default();
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RequestFresh
        );
        assert_eq!(
            state.select_conversation("C2").decision,
            ConversationSelectionDecision::RequestFresh
        );
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RequestFresh
        );

        state.show_threads();
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RequestFresh
        );
    }

    #[test]
    fn explicit_history_requests_are_deduplicated_and_errors_clear_loading() {
        let mut state = WorkspaceViewState::default();
        apply_fresh(&mut state, "C1", vec![message("1", "cached one")]);
        apply_fresh(&mut state, "C2", vec![message("2", "cached two")]);
        state.select_conversation("C2");
        apply_fresh(&mut state, "C2", vec![message("2", "cached two")]);
        assert!(state.begin_history_request("C1"));
        assert!(state.begin_history_request("C2"));

        let hidden = state.fail_history("C1");

        assert_eq!(
            hidden,
            WorkspaceFailureOutcome {
                active: false,
                has_content: true,
            }
        );
        assert!(state.begin_history_request("C1"));
        assert!(!state.begin_history_request("C2"));
        assert_eq!(state.visible_channel_id(), Some("C2"));
        assert_eq!(state.channel_messages("C1")[0].body_text(), "cached one");

        let visible = state.fail_history("C2");
        assert_eq!(
            visible,
            WorkspaceFailureOutcome {
                active: true,
                has_content: true,
            }
        );
        assert!(state.begin_history_request("C2"));
    }

    #[test]
    fn thread_failure_clears_only_the_matching_load_and_preserves_messages() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("1", "parent")]);
        state.open_thread("C1", "1");
        state.apply_thread(
            "C1",
            "1",
            vec![message("1", "parent"), message("2", "reply")],
            false,
            None,
            false,
        );
        assert!(state.begin_thread_history_request());

        assert_eq!(
            state.fail_thread("C1", "other"),
            WorkspaceFailureOutcome::default()
        );
        assert!(!state.begin_thread_history_request());

        assert_eq!(
            state.fail_thread("C1", "1"),
            WorkspaceFailureOutcome {
                active: true,
                has_content: true,
            }
        );
        assert!(state.begin_thread_history_request());
        assert_eq!(state.current_thread_messages().len(), 2);
        assert_eq!(state.selected_thread_ts(), Some("1"));
    }

    #[test]
    fn empty_history_and_thread_failures_make_direct_retry_available() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", Vec::new());
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RenderCurrent
        );
        assert!(state.begin_history_request("C1"));

        assert_eq!(
            state.fail_history("C1"),
            WorkspaceFailureOutcome {
                active: true,
                has_content: false,
            }
        );
        assert_eq!(
            state.select_conversation("C1").decision,
            ConversationSelectionDecision::RequestFresh
        );
        apply_fresh(&mut state, "C1", vec![message("1", "parent")]);
        state.open_thread("C1", "1");
        state.apply_thread("C1", "1", Vec::new(), false, None, false);
        assert_eq!(
            state.open_thread("C1", "1"),
            ThreadOpenOutcome::RenderCurrent
        );
        assert!(state.begin_thread_history_request());

        assert_eq!(
            state.fail_thread("C1", "1"),
            WorkspaceFailureOutcome {
                active: true,
                has_content: false,
            }
        );
        assert_eq!(
            state.open_thread("C1", "1"),
            ThreadOpenOutcome::RequestFresh
        );
    }

    #[test]
    fn surface_failures_clear_only_their_loading_state_and_preserve_content() {
        let mut state = WorkspaceViewState::default();
        state.show_search();
        state.search_loading = true;
        state.files_loading = true;
        state.saved_loading = true;
        state.search_results.push(SearchMatch {
            text: Some("preserved".into()),
            ..SearchMatch::default()
        });
        state.files.push(SlackFile {
            id: Some("F1".into()),
            ..SlackFile::default()
        });
        state.saved_items.push(SavedItem {
            channel: Some("C1".into()),
            ..SavedItem::default()
        });

        assert_eq!(
            state.fail_search(),
            WorkspaceFailureOutcome {
                active: true,
                has_content: true,
            }
        );
        assert!(!state.search_loading());
        assert!(state.files_loading());
        assert!(state.saved_loading());
        assert_eq!(state.search_results()[0].text.as_deref(), Some("preserved"));

        state.show_files();
        state.search_loading = true;
        state.files_loading = true;
        state.saved_loading = true;
        assert_eq!(
            state.fail_files(),
            WorkspaceFailureOutcome {
                active: true,
                has_content: true,
            }
        );
        assert!(state.search_loading());
        assert!(!state.files_loading());
        assert!(state.saved_loading());
        assert_eq!(state.files()[0].id.as_deref(), Some("F1"));

        state.show_saved();
        state.search_loading = true;
        state.files_loading = true;
        state.saved_loading = true;
        assert_eq!(
            state.fail_saved(),
            WorkspaceFailureOutcome {
                active: true,
                has_content: true,
            }
        );
        assert!(state.search_loading());
        assert!(state.files_loading());
        assert!(!state.saved_loading());
        assert_eq!(state.saved_items()[0].channel.as_deref(), Some("C1"));
    }

    #[test]
    fn inactive_surface_failure_does_not_change_the_current_view() {
        let mut state = WorkspaceViewState::default();
        state.start_search();
        state.show_threads();

        assert_eq!(
            state.fail_search(),
            WorkspaceFailureOutcome {
                active: false,
                has_content: false,
            }
        );
        assert_eq!(state.main_view(), MainMessageView::Threads);
    }

    #[test]
    fn late_history_updates_only_its_cache_without_navigation_or_read() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("A");
        state.select_conversation("B");

        let outcome = apply_fresh(&mut state, "A", vec![message("1", "late")]);

        assert!(!outcome.visible);
        assert!(!outcome.notify_new_messages);
        assert_eq!(outcome.scroll, None);
        assert_eq!(state.main_view(), MainMessageView::Conversation);
        assert_eq!(state.visible_channel_id(), Some("B"));
        assert_eq!(state.channel_messages("A")[0].body_text(), "late");
    }

    #[test]
    fn late_search_files_and_saved_results_do_not_switch_views() {
        let mut state = WorkspaceViewState::default();
        state.start_search();
        state.show_threads();
        assert!(!state.apply_search_results(vec![SearchMatch {
            text: Some("late search".into()),
            ..SearchMatch::default()
        }]));
        assert_eq!(state.main_view(), MainMessageView::Threads);
        assert_eq!(
            state.search_results()[0].text.as_deref(),
            Some("late search")
        );

        state.start_files();
        state.show_placeholder();
        assert!(!state.apply_files(vec![SlackFile {
            id: Some("F1".into()),
            ..SlackFile::default()
        }]));
        assert_eq!(state.main_view(), MainMessageView::Placeholder);
        assert_eq!(state.files()[0].id.as_deref(), Some("F1"));

        state.start_saved();
        state.show_threads();
        assert!(!state.apply_saved(vec![SavedItem {
            channel: Some("C1".into()),
            ..SavedItem::default()
        }]));
        assert_eq!(state.main_view(), MainMessageView::Threads);
        assert_eq!(state.saved_items()[0].channel.as_deref(), Some("C1"));
    }

    #[test]
    fn pagination_merges_deduplicates_sorts_and_updates_cursor() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        state.apply_history(
            "C1",
            vec![message("2", "two"), message("4", "four")],
            true,
            Some("page-2".into()),
            false,
            false,
        );
        assert_eq!(state.channel_cursor("C1"), Some("page-2"));
        assert!(state.begin_history_request("C1"));

        let outcome = state.apply_history(
            "C1",
            vec![message("3", "three"), message("2", "duplicate")],
            false,
            Some("ignored".into()),
            true,
            false,
        );

        assert_eq!(
            state
                .channel_messages("C1")
                .iter()
                .map(|message| message.ts.as_str())
                .collect::<Vec<_>>(),
            vec!["4", "3", "2"]
        );
        assert_eq!(state.channel_cursor("C1"), None);
        assert_eq!(
            state
                .channel_messages("C1")
                .iter()
                .find(|message| message.ts == "2")
                .unwrap()
                .body_text(),
            "duplicate",
            "canonical append entries must replace duplicate compatibility state"
        );
        assert!(state.begin_history_request("C1"));
        assert_eq!(
            outcome.scroll,
            Some(WorkspaceScrollBehavior::PreservePrepend)
        );
        assert!(!outcome.notify_new_messages);
    }

    #[test]
    fn canonical_history_refresh_removes_absent_stale_entries() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(
            &mut state,
            "C1",
            vec![
                message("3", "stale edit"),
                message("2", "deleted"),
                message("1", "old"),
            ],
        );

        state.apply_history(
            "C1",
            vec![
                message("4", "concurrent post"),
                message("3", "canonical edit"),
            ],
            true,
            Some("older".into()),
            false,
            false,
        );

        assert_eq!(
            state
                .channel_messages("C1")
                .iter()
                .map(|message| (message.ts.as_str(), message.body_text()))
                .collect::<Vec<_>>(),
            vec![
                ("4", "concurrent post".into()),
                ("3", "canonical edit".into())
            ]
        );
        assert_eq!(state.channel_cursor("C1"), Some("older"));
    }

    #[test]
    fn channel_selection_forces_bottom_only_once() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        let first = apply_fresh(&mut state, "C1", vec![message("3", "three")]);
        assert_eq!(first.scroll, Some(WorkspaceScrollBehavior::Bottom));
        let second = apply_fresh(&mut state, "C1", vec![message("3", "three")]);
        assert_eq!(second.scroll, Some(WorkspaceScrollBehavior::StickToBottom));
    }

    #[test]
    fn navigation_closes_thread_but_preserves_last_channel() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("1", "parent")]);
        assert_eq!(
            state.open_thread("C1", "1"),
            ThreadOpenOutcome::RequestFresh
        );

        state.show_threads();

        assert_eq!(state.last_channel_id(), Some("C1"));
        assert_eq!(state.visible_channel_id(), None);
        assert_eq!(state.selected_thread_ts(), None);
        assert_eq!(state.open_thread("C1", "1"), ThreadOpenOutcome::Ignored);

        state.select_conversation("C1");
        assert_eq!(state.visible_channel_id(), Some("C1"));
    }

    #[test]
    fn stale_thread_result_cannot_replace_active_thread() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(
            &mut state,
            "C1",
            vec![message("2", "parent two"), message("1", "parent one")],
        );
        state.open_thread("C1", "1");
        state.open_thread("C1", "2");

        let stale = state.apply_thread("C1", "1", vec![message("1", "stale")], false, None, false);
        assert_eq!(stale, ThreadApplyOutcome::Ignored);
        assert_eq!(state.selected_thread_ts(), Some("2"));
        assert!(state.current_thread_messages().is_empty());

        let current = state.apply_thread(
            "C1",
            "2",
            vec![message("2.1", "reply")],
            true,
            Some("older".into()),
            false,
        );
        assert_eq!(
            current,
            ThreadApplyOutcome::Applied {
                scroll: WorkspaceScrollBehavior::StickToBottom,
                render: true,
            }
        );
        assert_eq!(state.thread_cursor(), Some("older"));
    }

    #[test]
    fn thread_pagination_is_deduplicated_and_preserves_prepend() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("3", "parent")]);
        state.open_thread("C1", "3");
        state.apply_thread(
            "C1",
            "3",
            vec![message("3", "parent"), message("2", "reply")],
            true,
            Some("older".into()),
            false,
        );
        assert!(state.begin_thread_history_request());

        let outcome = state.apply_thread(
            "C1",
            "3",
            vec![message("2", "duplicate"), message("1", "old")],
            false,
            None,
            true,
        );

        assert_eq!(
            outcome,
            ThreadApplyOutcome::Applied {
                scroll: WorkspaceScrollBehavior::PreservePrepend,
                render: true,
            }
        );
        assert_eq!(
            state
                .current_thread_messages()
                .iter()
                .map(|message| message.ts.as_str())
                .collect::<Vec<_>>(),
            vec!["3", "2", "1"]
        );
        assert!(state.begin_thread_history_request());
    }

    #[test]
    fn identical_snapshots_do_not_require_full_timeline_renders() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        let messages = vec![message("1", "parent")];
        assert!(apply_fresh(&mut state, "C1", messages.clone()).render);
        assert!(!apply_fresh(&mut state, "C1", messages.clone()).render);

        state.open_thread("C1", "1");
        assert!(matches!(
            state.apply_thread("C1", "1", messages.clone(), false, None, false),
            ThreadApplyOutcome::Applied { render: true, .. }
        ));
        assert!(matches!(
            state.apply_thread("C1", "1", messages, false, None, false),
            ThreadApplyOutcome::Applied { render: false, .. }
        ));
    }

    #[test]
    fn find_message_uses_authoritative_state() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("1", "parent")]);
        assert_eq!(state.find_message("C1", "1").unwrap().body_text(), "parent");

        state.apply_saved(vec![SavedItem {
            channel: Some("C2".into()),
            message: Some(message("2", "saved")),
            ..SavedItem::default()
        }]);
        assert_eq!(state.find_message("C2", "2").unwrap().body_text(), "saved");
    }

    #[test]
    fn channel_projection_remains_cached_while_another_main_view_is_visible() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("1", "one")]);
        state.show_threads();

        assert_eq!(state.last_channel_id(), Some("C1"));
        assert_eq!(state.channel_messages("C1")[0].body_text(), "one");
        assert_eq!(state.main_view(), MainMessageView::Threads);
        assert_eq!(state.visible_channel_id(), None);
    }

    #[test]
    fn message_focus_follows_active_channel_and_clears_on_navigation() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        let location = SearchMessageLocation::new("C1", "2", None).unwrap();

        assert!(state.focus_message(&location));
        assert_eq!(state.channel_focus_ts("C1"), Some("2"));
        assert_eq!(
            state.take_channel_focus_for_render("C1", &[message("1", "other").into()]),
            None
        );
        assert_eq!(state.channel_focus_ts("C1"), Some("2"));
        assert_eq!(
            state.take_channel_focus_for_render("C1", &[message("2", "target").into()]),
            Some("2".into())
        );
        assert_eq!(state.channel_focus_ts("C1"), None);

        assert!(state.focus_message(&location));

        state.show_threads();
        assert_eq!(state.channel_focus_ts("C1"), None);
        assert!(!state.focus_message(&location));

        state.select_conversation("C2");
        let current = SearchMessageLocation::new("C2", "4", None).unwrap();
        assert!(state.focus_message(&current));
        assert!(!state.focus_message(&location));
        assert_eq!(state.channel_focus_ts("C2"), Some("4"));
    }

    #[test]
    fn message_focus_rejects_stale_channel_and_thread_targets() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("1", "parent")]);
        state.open_thread("C1", "1");
        let current = SearchMessageLocation::new("C1", "2", Some("1")).unwrap();
        let stale = SearchMessageLocation::new("C1", "3", Some("other")).unwrap();

        assert!(state.focus_message(&current));
        assert!(!state.focus_message(&stale));
        assert_eq!(state.thread_focus_ts(), Some("2"));
        assert_eq!(
            state.take_thread_focus_for_render("C1", "1", &[message("2", "reply").into()]),
            Some("2".into())
        );
        assert_eq!(state.thread_focus_ts(), None);

        assert!(state.focus_message(&current));
        state.open_thread("C1", "1");
        assert_eq!(state.thread_focus_ts(), None);
    }

    #[test]
    fn activity_reply_reveals_live_group_and_rejects_late_context() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        state.set_sidebar_mode(SidebarMode::Activity);
        apply_fresh(&mut state, "C1", vec![message("10", "latest")]);
        let location = SearchMessageLocation::new("C1", "2", None).unwrap();
        assert!(state.focus_message(&location));
        assert!(state.apply_message_context(&location, vec![message("2", "target").into()]));
        state.apply_timeline_changes(
            &TimelineTarget::Channel("C1".into()),
            &[MessageChange::Upsert(Box::new(message("11", "sent")))],
        );
        assert!(state.has_channel_context("C1"));
        assert!(!state.reveal_sent_message("C1", "12", None));
        assert!(state.has_channel_context("C1"));
        assert!(state.reveal_sent_message("C1", "11", None));
        assert!(!state.has_channel_context("C1"));
        assert_eq!(state.sidebar_mode(), SidebarMode::Activity);
        let messages = state.channel_messages_shared("C1");
        assert_eq!(
            state
                .take_channel_focus_for_render("C1", &messages)
                .as_deref(),
            Some("11")
        );
        assert_eq!(state.take_channel_focus_for_render("C1", &messages), None);
        assert!(!state.apply_message_context(&location, vec![message("2", "stale").into()]));
        state.select_conversation("C2");
        assert!(!state.reveal_sent_message("C1", "11", None));
        assert_eq!(state.visible_channel_id(), Some("C2"));
    }

    #[test]
    fn activity_reply_in_thread_preserves_group_context() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        let parent = SearchMessageLocation::new("C1", "2", None).unwrap();
        assert!(state.focus_message(&parent));
        assert!(state.apply_message_context(&parent, vec![message("2", "root").into()]));
        state.open_thread("C1", "2");
        state.apply_thread("C1", "2", vec![message("2", "root")], false, None, false);
        let location = SearchMessageLocation::new("C1", "3", Some("2")).unwrap();
        assert!(state.focus_message(&location));
        assert!(state.apply_message_context(&location, vec![message("3", "old reply").into()]));
        let mut reply = message("11", "sent");
        reply.thread_ts = Some("2".into());
        state.apply_timeline_changes(
            &TimelineTarget::Thread {
                channel_id: "C1".into(),
                thread_ts: "2".into(),
            },
            &[MessageChange::Upsert(Box::new(reply))],
        );
        assert!(!state.reveal_sent_message("C1", "11", Some("4")));
        assert!(state.reveal_sent_message("C1", "11", Some("2")));
        let messages = state.current_thread_messages_shared();
        assert_eq!(
            state
                .take_thread_focus_for_render("C1", "2", &messages)
                .as_deref(),
            Some("11")
        );
        assert!(state.has_channel_context("C1"));
    }

    #[test]
    fn message_context_is_transient_and_never_replaces_channel_history() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("10", "latest")]);
        let location = SearchMessageLocation::new("C1", "2", None).unwrap();
        assert!(state.focus_message(&location));
        assert!(state.apply_message_context(
            &location,
            vec![message("2", "target").into(), message("1", "older").into()],
        ));
        assert!(state.has_channel_context("C1"));
        assert_eq!(state.channel_messages("C1")[0].body_text(), "target");
        assert_eq!(state.channel_tail_messages("C1")[0].body_text(), "latest");

        let outcome = state.select_conversation("C1");
        assert_eq!(
            outcome.decision,
            ConversationSelectionDecision::RenderCurrent
        );
        assert!(!state.has_channel_context("C1"));
        assert_eq!(state.channel_messages("C1")[0].body_text(), "latest");
    }

    #[test]
    fn stale_message_context_cannot_change_the_active_view() {
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        apply_fresh(&mut state, "C1", vec![message("10", "latest")]);
        let location = SearchMessageLocation::new("C1", "2", None).unwrap();
        assert!(state.focus_message(&location));
        state.select_conversation("C2");

        assert!(!state.apply_message_context(&location, vec![message("2", "stale").into()]));
        assert_eq!(state.visible_channel_id(), Some("C2"));
        assert_eq!(state.channels["C1"].messages[0].body_text(), "latest");
    }

    #[test]
    fn perf_guard_message_lists_are_shared_not_deep_copied() {
        // Every timeline render deep-copied the channel or thread list to
        // release the view borrow, and every history or thread reload cloned
        // the previous list just to compare it after the merge. Lists are
        // shared `Arc`s now: renders bump a refcount and an unchanged reload
        // or no-op realtime change keeps the very same list.
        let mut state = WorkspaceViewState::default();
        state.select_conversation("C1");
        let page = vec![message("2", "two"), message("1", "one")];
        assert!(apply_fresh(&mut state, "C1", page.clone()).render);
        let rendered = state.channel_messages_shared("C1");
        assert!(Arc::ptr_eq(&rendered, &state.channel_messages_shared("C1")));

        assert!(!apply_fresh(&mut state, "C1", page).render);
        assert!(Arc::ptr_eq(&rendered, &state.channel_messages_shared("C1")));

        let same = MessageChange::Upsert(Box::new((*rendered[0]).clone()));
        assert!(state
            .apply_timeline_changes(&TimelineTarget::Channel("C1".into()), &[same])
            .is_none());
        assert!(Arc::ptr_eq(&rendered, &state.channel_messages_shared("C1")));

        state.open_thread("C1", "1");
        let replies = vec![message("1", "root"), message("1.5", "reply")];
        state.apply_thread("C1", "1", replies.clone(), false, None, false);
        let thread = state.current_thread_messages_shared();
        assert!(matches!(
            state.apply_thread("C1", "1", replies, false, None, false),
            ThreadApplyOutcome::Applied { render: false, .. }
        ));
        assert!(Arc::ptr_eq(
            &thread,
            &state.current_thread_messages_shared()
        ));

        // A realtime reply to the open thread updates the shared list in
        // place: the thread view's own handle must not force a full copy.
        let before = Arc::as_ptr(&thread);
        drop(thread);
        let mut reply = message("1.7", "new reply");
        reply.thread_ts = Some("1".into());
        let target = TimelineTarget::Thread {
            channel_id: "C1".into(),
            thread_ts: "1".into(),
        };
        let applied = state
            .apply_timeline_changes(&target, &[MessageChange::Upsert(Box::new(reply))])
            .expect("reply applies");
        assert!(applied.render);
        let after = state.current_thread_messages_shared();
        assert_eq!(after.len(), 3);
        assert_eq!(Arc::as_ptr(&after), before);
    }

    #[test]
    fn apply_projection_message_changes_preserves_order_and_avoids_redundant_work() {
        let mut messages = Vec::new();
        let m2 = message("2.0", "two");
        let m4 = message("4.0", "four");
        let m1 = message("1.0", "one");
        let m3 = message("3.0", "three");

        // 1. Insert into empty
        let changed = apply_projection_message_changes(
            &mut messages,
            &[MessageChange::Upsert(Box::new(m2.clone()))],
            |_| true,
        );
        assert!(changed);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].ts, "2.0");

        // 2. Insert newer (becomes index 0 in descending order)
        let changed = apply_projection_message_changes(
            &mut messages,
            &[MessageChange::Upsert(Box::new(m4.clone()))],
            |_| true,
        );
        assert!(changed);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].ts, "4.0");
        assert_eq!(messages[1].ts, "2.0");

        // 3. Insert older (becomes end in descending order)
        let changed = apply_projection_message_changes(
            &mut messages,
            &[MessageChange::Upsert(Box::new(m1.clone()))],
            |_| true,
        );
        assert!(changed);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].ts, "4.0");
        assert_eq!(messages[1].ts, "2.0");
        assert_eq!(messages[2].ts, "1.0");

        // 4. Insert middle (ts 3.0 between 4.0 and 2.0)
        let changed = apply_projection_message_changes(
            &mut messages,
            &[MessageChange::Upsert(Box::new(m3.clone()))],
            |_| true,
        );
        assert!(changed);
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].ts, "4.0");
        assert_eq!(messages[1].ts, "3.0");
        assert_eq!(messages[2].ts, "2.0");
        assert_eq!(messages[3].ts, "1.0");

        // 5. Update existing in place
        let mut m3_updated = m3.clone();
        m3_updated.text = Some("three updated".to_string());
        let changed = apply_projection_message_changes(
            &mut messages,
            &[MessageChange::Upsert(Box::new(m3_updated.clone()))],
            |_| true,
        );
        assert!(changed);
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[1].text.as_deref(), Some("three updated"));

        // 6. Delete middle
        let changed = apply_projection_message_changes(
            &mut messages,
            &[MessageChange::Remove {
                message_ts: "3.0".to_string(),
            }],
            |_| true,
        );
        assert!(changed);
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0].ts, "4.0");
        assert_eq!(messages[1].ts, "2.0");
        assert_eq!(messages[2].ts, "1.0");

        // 7. Test timeline_projection_operations without clones
        let ops = timeline_projection_operations(
            &messages,
            &[
                MessageChange::Upsert(Box::new(message("5.0", "five"))),
                MessageChange::Upsert(Box::new(message("0.5", "half"))),
                MessageChange::Remove {
                    message_ts: "2.0".to_string(),
                },
            ],
            |_| true,
        );
        assert_eq!(ops.len(), 3);
        assert!(matches!(
            &ops[0],
            TimelineProjectionOperation::Upsert {
                position: TimelineProjectionPosition::Append,
                inserted: true,
                ..
            }
        ));
        assert!(matches!(
            &ops[1],
            TimelineProjectionOperation::Upsert {
                position: TimelineProjectionPosition::Prepend,
                inserted: true,
                ..
            }
        ));
        assert!(matches!(
            &ops[2],
            TimelineProjectionOperation::Remove { message_ts } if message_ts == "2.0"
        ));
    }

    #[test]
    fn applying_user_groups_projects_labels_and_members() {
        let directory = UserDirectoryState::default();
        directory.apply_user_groups(vec![SlackUserGroup {
            id: "S1".into(),
            handle: Some("@devs".into()),
            name: Some("Developers".into()),
            users: vec!["U1".into(), "U2".into()],
        }]);

        assert_eq!(
            directory
                .user_group_names
                .borrow()
                .get("S1")
                .map(String::as_str),
            Some("devs")
        );
        assert_eq!(
            directory.user_group_members.borrow().get("S1"),
            Some(&vec!["U1".to_string(), "U2".to_string()])
        );
        assert_eq!(directory.user_groups.borrow().len(), 1);
    }

    #[test]
    fn session_reset_clears_user_directory_state() {
        let session = WorkspaceSessionState::default();
        *session.user_directory.discovered_users.borrow_mut() = Arc::new(vec![SlackUser {
            id: Some("U1".into()),
            ..Default::default()
        }]);
        Arc::make_mut(&mut session.user_directory.user_names.borrow_mut())
            .insert("U1".into(), "Ada".into());
        Arc::make_mut(&mut session.user_directory.user_full_names.borrow_mut())
            .insert("U1".into(), "Ada Lovelace".into());
        Arc::make_mut(&mut session.user_directory.user_avatar_urls.borrow_mut())
            .insert("U1".into(), "https://example.com/a.png".into());
        Arc::make_mut(&mut session.user_directory.bot_user_ids.borrow_mut()).insert("U1".into());
        session
            .user_directory
            .user_search_aliases
            .borrow_mut()
            .insert("U1".into(), vec!["ada".into()]);
        Arc::make_mut(&mut session.user_directory.user_group_names.borrow_mut())
            .insert("S1".into(), "eng".into());
        Arc::make_mut(&mut session.user_directory.user_group_members.borrow_mut())
            .insert("S1".into(), vec!["U1".into()]);
        session
            .user_directory
            .user_groups
            .borrow_mut()
            .push(SlackUserGroup::default());
        session
            .user_directory
            .pending_user_ids
            .borrow_mut()
            .insert("U2".into());

        session.reset();

        assert!(session.user_directory.user_groups.borrow().is_empty());

        assert!(session.user_directory.discovered_users.borrow().is_empty());
        assert!(session.user_directory.user_names.borrow().is_empty());
        assert!(session.user_directory.user_full_names.borrow().is_empty());
        assert!(session.user_directory.user_avatar_urls.borrow().is_empty());
        assert!(session.user_directory.bot_user_ids.borrow().is_empty());
        assert!(session
            .user_directory
            .user_search_aliases
            .borrow()
            .is_empty());
        assert!(session.user_directory.user_statuses.borrow().is_empty());
        assert!(session.user_directory.user_group_names.borrow().is_empty());
        assert!(session
            .user_directory
            .user_group_members
            .borrow()
            .is_empty());
        assert!(session.user_directory.pending_user_ids.borrow().is_empty());
    }

    #[test]
    fn perf_guard_discovery_requests_once_per_ttl_and_never_concurrently() {
        let gate = DiscoveryGate::default();
        let start = Instant::now();

        // First use requests; reconnects and repeated opens while it is in
        // flight do not.
        assert!(gate.should_request(start));
        assert!(!gate.should_request(start + Duration::from_secs(1)));
        assert!(!gate.should_request(start + DISCOVERY_RETRY_AFTER - Duration::from_secs(1)));

        // A lost request is retried, a completed listing is trusted for the TTL.
        assert!(gate.should_request(start + DISCOVERY_RETRY_AFTER));
        let done = start + Duration::from_secs(40);
        gate.complete(done);
        for opens in 0..100 {
            assert!(!gate.should_request(done + Duration::from_secs(opens * 30)));
        }
        assert!(gate.should_request(done + DISCOVERY_TTL));
    }

    #[test]
    fn perf_guard_startup_discovery_is_scheduled_once_and_shares_the_gate() {
        let gate = DiscoveryGate::default();
        let start = Instant::now();

        // Reconnects re-run the Authenticated handler but share one timer.
        assert!(gate.schedule_startup());
        assert!(!gate.schedule_startup());
        assert!(!gate.schedule_startup());

        // A picker opened before the timer starts the run right away, and the
        // timer then finds the completed listing fresh.
        assert!(gate.should_request(start));
        gate.complete(start + Duration::from_secs(20));
        assert!(gate.start_scheduled());
        assert!(!gate.should_request(start + DISCOVERY_STARTUP_DELAY));
        assert!(!gate.start_scheduled());
        assert!(!gate.schedule_startup());
    }

    #[test]
    fn perf_guard_picker_during_background_discovery_does_not_start_a_second_run() {
        let gate = DiscoveryGate::default();
        let start = Instant::now();
        assert!(gate.schedule_startup());
        assert!(gate.start_scheduled());
        assert!(gate.should_request(start + DISCOVERY_STARTUP_DELAY));
        // Paced paging takes minutes; opens inside the retry window are no-ops.
        assert!(!gate.should_request(
            start + DISCOVERY_STARTUP_DELAY + DISCOVERY_RETRY_AFTER - Duration::from_secs(1)
        ));
    }

    #[test]
    fn perf_guard_channel_name_lookups_are_deduplicated_and_capped() {
        let mut lookups = ChannelNameLookups::default();
        let ids = (0..10).map(|index| format!("C{index}")).collect::<Vec<_>>();

        let sent = lookups.request(ids.iter().cloned().chain(ids.iter().cloned()));
        assert_eq!(sent, ["C0", "C1", "C2"]);

        // Asking again for in-flight or queued ids sends nothing.
        assert!(lookups.request(ids.iter().cloned()).is_empty());

        // Each answer frees one slot, so the cap holds while the queue drains.
        let mut total = sent.len();
        let mut next = lookups.finish("C0", ChannelLookupOutcome::Resolved).next;
        while let Some(id) = next {
            total += 1;
            assert!(lookups.in_flight.len() <= CHANNEL_LOOKUP_CONCURRENCY);
            next = lookups.finish(&id, ChannelLookupOutcome::Resolved).next;
        }
        assert_eq!(lookups.in_flight.len(), 2);
        assert_eq!(total, 10);
    }

    #[test]
    fn permanent_channel_name_failures_are_not_asked_again_this_session() {
        let mut lookups = ChannelNameLookups::default();
        assert_eq!(lookups.request(["C1".to_string()]), ["C1"]);
        let finish = lookups.finish("C1", ChannelLookupOutcome::Permanent);
        assert_eq!(finish, ChannelLookupFinish::default());
        assert!(lookups.request(["C1".to_string()]).is_empty());

        lookups.reset();
        assert_eq!(lookups.request(["C1".to_string()]), ["C1"]);
    }

    #[test]
    fn only_no_access_answers_mark_a_conversation_inaccessible() {
        let mut lookups = ChannelNameLookups::default();
        lookups.request(["C1".to_string(), "C2".to_string()]);
        lookups.finish("C1", ChannelLookupOutcome::NoAccess);
        lookups.finish("C2", ChannelLookupOutcome::Permanent);

        assert_eq!(*lookups.inaccessible(), HashSet::from(["C1".to_string()]));
        assert!(lookups
            .request(["C1".to_string(), "C2".to_string()])
            .is_empty());

        lookups.reset();
        assert!(lookups.inaccessible().is_empty());
    }

    #[test]
    fn resolved_channel_names_do_not_enter_the_negative_cache() {
        let mut lookups = ChannelNameLookups::default();
        assert_eq!(lookups.request(["C1".to_string()]), ["C1"]);
        lookups.finish("C1", ChannelLookupOutcome::Resolved);
        assert!(lookups.unresolved.is_empty());
    }

    #[test]
    fn transient_channel_name_failures_retry_once_then_give_up() {
        let mut lookups = ChannelNameLookups::default();
        assert_eq!(lookups.request(["C1".to_string()]), ["C1"]);

        // First failure: not negatively cached, retried after the backoff,
        // and not re-requested while it waits.
        let finish = lookups.finish("C1", ChannelLookupOutcome::Transient);
        assert_eq!(finish.retry_after, Some(CHANNEL_LOOKUP_RETRY_AFTER));
        assert!(lookups.unresolved.is_empty());
        assert!(lookups.request(["C1".to_string()]).is_empty());
        assert_eq!(lookups.begin_retry("C1"), ["C1"]);
        assert!(lookups.begin_retry("C1").is_empty());

        // Second failure: no more retries this session.
        let finish = lookups.finish("C1", ChannelLookupOutcome::Transient);
        assert_eq!(finish.retry_after, None);
        assert!(lookups.request(["C1".to_string()]).is_empty());
    }

    #[test]
    fn startup_discovery_timer_is_cancelled_by_a_session_reset() {
        let gate = DiscoveryGate::default();
        assert!(gate.schedule_startup());
        gate.reset();
        assert!(!gate.start_scheduled());
        assert!(gate.schedule_startup());
    }

    #[test]
    fn discovery_gate_reset_allows_a_new_session_to_request() {
        let gate = DiscoveryGate::default();
        let now = Instant::now();
        gate.complete(now);
        assert!(!gate.should_request(now));
        gate.reset();
        assert!(gate.should_request(now));
    }

    use crate::thread_catalog::{ThreadKey, ThreadRecord};
    use crate::unread_ledger::ConversationReadState;

    #[derive(Debug, PartialEq)]
    struct ChannelEquivalenceSnapshot {
        id: String,
        loaded: bool,
        fetched: bool,
        next_cursor: Option<String>,
        messages: Vec<SlackMessage>,
        context_messages: Option<Vec<SlackMessage>>,
    }

    #[derive(Debug, PartialEq)]
    struct OpenThreadEquivalenceSnapshot {
        channel_id: String,
        ts: String,
        messages: Vec<SlackMessage>,
        context_messages: Option<Vec<SlackMessage>>,
    }

    #[derive(Debug, PartialEq)]
    struct UserDirectoryEquivalenceSnapshot {
        user_names: Vec<(String, String)>,
        user_full_names: Vec<(String, String)>,
        user_avatar_urls: Vec<(String, String)>,
        user_search_aliases: Vec<(String, Vec<String>)>,
        user_statuses: Vec<(String, crate::models::SlackUserStatus)>,
        bot_user_ids: Vec<String>,
    }

    #[derive(Debug, PartialEq)]
    struct SessionEquivalenceSnapshot {
        revision: WorkspaceRevision,
        conversations: Vec<SlackConversation>,
        users: Vec<(String, SlackUser)>,
        user_directory: UserDirectoryEquivalenceSnapshot,
        threads: Vec<ThreadRecord>,
        read_states: Vec<(String, ConversationReadState)>,
        main_view: MainMessageView,
        last_channel_id: Option<String>,
        visible_channel_id: Option<String>,
        selected_thread: Option<(String, String)>,
        channels: Vec<ChannelEquivalenceSnapshot>,
        thread_timelines: Vec<((String, String), Vec<SlackMessage>)>,
        open_thread: Option<OpenThreadEquivalenceSnapshot>,
        search_results: serde_json::Value,
        saved_items: serde_json::Value,
    }

    fn sorted_map_entries<V: Clone>(map: &HashMap<String, V>) -> Vec<(String, V)> {
        let mut entries = map
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        entries
    }

    fn snapshot_session(session: &WorkspaceSessionState) -> SessionEquivalenceSnapshot {
        let users = sorted_map_entries(&session.users.borrow());
        let mut bot_user_ids = session
            .user_directory
            .bot_user_ids
            .borrow()
            .iter()
            .cloned()
            .collect::<Vec<_>>();
        bot_user_ids.sort();
        let user_directory = UserDirectoryEquivalenceSnapshot {
            user_names: sorted_map_entries(&session.user_directory.user_names.borrow()),
            user_full_names: sorted_map_entries(&session.user_directory.user_full_names.borrow()),
            user_avatar_urls: sorted_map_entries(&session.user_directory.user_avatar_urls.borrow()),
            user_search_aliases: sorted_map_entries(
                &session.user_directory.user_search_aliases.borrow(),
            ),
            user_statuses: sorted_map_entries(&session.user_directory.user_statuses.borrow()),
            bot_user_ids,
        };

        let mut threads = session.threads.borrow().clone().into_records();
        threads.sort_by(|left, right| {
            (&left.key.channel_id, &left.key.root_ts)
                .cmp(&(&right.key.channel_id, &right.key.root_ts))
        });

        let view = session.view.borrow();
        let mut channels = view
            .channels
            .iter()
            .map(|(id, history)| ChannelEquivalenceSnapshot {
                id: id.clone(),
                loaded: history.loaded,
                fetched: history.fetched,
                next_cursor: history.next_cursor.clone(),
                messages: history.messages.iter().map(|m| (**m).clone()).collect(),
                context_messages: history
                    .context_messages
                    .as_ref()
                    .map(|msgs| msgs.iter().map(|m| (**m).clone()).collect()),
            })
            .collect::<Vec<_>>();
        channels.sort_by(|left, right| left.id.cmp(&right.id));

        let mut thread_timelines = view
            .thread_timelines
            .iter()
            .map(|(key, msgs)| (key.clone(), msgs.iter().map(|m| (**m).clone()).collect()))
            .collect::<Vec<_>>();
        thread_timelines.sort_by(|left, right| left.0.cmp(&right.0));

        let open_thread = view
            .thread
            .as_ref()
            .map(|thread| OpenThreadEquivalenceSnapshot {
                channel_id: thread.channel_id.clone(),
                ts: thread.ts.clone(),
                messages: thread.messages.iter().map(|m| (**m).clone()).collect(),
                context_messages: thread
                    .context_messages
                    .as_ref()
                    .map(|msgs| msgs.iter().map(|m| (**m).clone()).collect()),
            });

        SessionEquivalenceSnapshot {
            revision: session.workspace_patch_revision(),
            conversations: session.conversations.borrow().conversations(),
            users,
            user_directory,
            threads,
            read_states: session.read_states.borrow().entries(),
            main_view: view.main_view(),
            last_channel_id: view.last_channel_id().map(str::to_owned),
            visible_channel_id: view.visible_channel_id().map(str::to_owned),
            selected_thread: view
                .selected_thread_target()
                .map(|(channel_id, ts)| (channel_id.to_owned(), ts.to_owned())),
            channels,
            thread_timelines,
            open_thread,
            search_results: serde_json::to_value(view.search_results()).expect("serialize search"),
            saved_items: serde_json::to_value(view.saved_items()).expect("serialize saved"),
        }
    }

    fn rev(step: u64) -> WorkspaceRevision {
        let mut r = WorkspaceRevision::INITIAL;
        for _ in 0..step {
            r = r.successor();
        }
        r
    }

    #[test]
    fn workspace_patch_merge_filters_stale_revisions_and_advances_on_empty_patch() {
        assert!(WorkspacePatch::merge_after(
            rev(3),
            [
                conversation_patch(
                    rev(2),
                    WorkspaceChange::ConversationUpsert(SlackConversation {
                        id: "C_STALE".into(),
                        ..Default::default()
                    }),
                ),
                conversation_patch(
                    rev(3),
                    WorkspaceChange::ConversationUpsert(SlackConversation {
                        id: "C_DUP".into(),
                        ..Default::default()
                    }),
                ),
            ],
        )
        .is_none());

        let merged_empty = WorkspacePatch::merge_after(
            rev(3),
            [
                conversation_patch(
                    rev(3),
                    WorkspaceChange::ConversationUpsert(SlackConversation {
                        id: "C_IGNORED".into(),
                        ..Default::default()
                    }),
                ),
                WorkspacePatch::empty_for_test(rev(5)),
                WorkspacePatch::empty_for_test(rev(4)),
            ],
        )
        .expect("newer empty patch should still advance high-water revision");
        assert_eq!(merged_empty.revision(), rev(5));
        assert!(merged_empty.changes().is_empty());

        let seq_session = WorkspaceSessionState::default();
        seq_session.apply_workspace_patch(&WorkspacePatch::empty_for_test(rev(3)));
        seq_session.apply_workspace_patch(&WorkspacePatch::empty_for_test(rev(5)));
        seq_session.apply_workspace_patch(&WorkspacePatch::empty_for_test(rev(4)));

        let merged_session = WorkspaceSessionState::default();
        merged_session.apply_workspace_patch(&WorkspacePatch::empty_for_test(rev(3)));
        merged_session.apply_workspace_patch(&merged_empty);

        assert_eq!(
            snapshot_session(&seq_session),
            snapshot_session(&merged_session)
        );
    }

    #[test]
    fn workspace_patch_merge_preserves_unfetched_and_fetched_channel_loaded_state() {
        let patches = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(message("2.0", "live")))],
                }],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Remove {
                        message_ts: "2.0".into(),
                    }],
                }],
            )
            .unwrap(),
        ];

        // Unfetched channel: Upsert then Remove leaves messages empty and loaded == false.
        let seq_unfetched = WorkspaceSessionState::default();
        for patch in &patches {
            seq_unfetched.apply_workspace_patch(patch);
        }
        let merged_unfetched = WorkspaceSessionState::default();
        let merged_patch =
            WorkspacePatch::merge_after(WorkspaceRevision::INITIAL, patches.clone()).unwrap();
        merged_unfetched.apply_workspace_patch(&merged_patch);
        assert!(!seq_unfetched.view.borrow().channels["C1"].loaded);
        assert_eq!(
            snapshot_session(&seq_unfetched),
            snapshot_session(&merged_unfetched)
        );

        // Fetched channel: Upsert then Remove leaves messages empty yet loaded stays true.
        let seq_fetched = WorkspaceSessionState::default();
        seq_fetched
            .view
            .borrow_mut()
            .apply_history("C1", Vec::new(), false, None, false, false);
        for patch in &patches {
            seq_fetched.apply_workspace_patch(patch);
        }
        let merged_fetched = WorkspaceSessionState::default();
        merged_fetched
            .view
            .borrow_mut()
            .apply_history("C1", Vec::new(), false, None, false, false);
        merged_fetched.apply_workspace_patch(&merged_patch);
        assert!(seq_fetched.view.borrow().channels["C1"].loaded);
        assert_eq!(
            snapshot_session(&seq_fetched),
            snapshot_session(&merged_fetched)
        );
    }

    #[test]
    fn workspace_patch_merge_preserves_user_upserts_before_users_reset() {
        let u1 = projected_user("U1", "Ada");
        let u2 = projected_user("U2", "Grace");
        let patches = vec![
            WorkspacePatch::new(rev(1), vec![WorkspaceChange::UserUpsert(u1.clone())]).unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::UsersReset(vec![u1.clone(), u2.clone()])],
            )
            .unwrap(),
        ];

        let merged = WorkspacePatch::merge(patches).unwrap();
        let session = WorkspaceSessionState::default();
        let app = session.apply_workspace_patch(&merged).unwrap();
        // U1 was inserted before UsersReset(U1, U2), so BOTH U1 and U2 changed relative to initial empty state.
        assert_eq!(
            app.changed_user_ids(),
            &["U1".to_string(), "U2".to_string()]
        );
    }

    #[test]
    fn workspace_patch_merge_clears_removed_conversation_timeline_render_while_keeping_derived_views(
    ) {
        let setup_session = || {
            let session = WorkspaceSessionState::default();
            *session.conversations.borrow_mut() =
                ConversationCatalog::from_cached([SlackConversation {
                    id: "C1".into(),
                    name: Some("general".into()),
                    ..Default::default()
                }]);
            let mut view = session.view.borrow_mut();
            view.select_conversation("C1");
            view.start_search();
            view.apply_search_results(vec![SearchMatch {
                channel: Some(crate::models::SlackSearchChannel {
                    id: Some("C1".into()),
                    name: Some("general".into()),
                }),
                ts: Some("10.0".into()),
                text: Some("before".into()),
                ..Default::default()
            }]);
            drop(view);
            session
        };

        let patches = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(message("10.0", "updated")))],
                }],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::ConversationRemoved {
                    channel_id: "C1".into(),
                }],
            )
            .unwrap(),
        ];

        let seq = setup_session();
        for patch in &patches {
            seq.apply_workspace_patch(patch);
        }

        let merged_session = setup_session();
        let merged = WorkspacePatch::merge(patches).unwrap();
        let app = merged_session.apply_workspace_patch(&merged).unwrap();

        assert_eq!(snapshot_session(&seq), snapshot_session(&merged_session));
        // C1 was removed after TimelineChanged: render and operations must be cleared,
        // while derived_view_changed stays true so Search refreshes!
        assert_eq!(app.timeline_changes().len(), 1);
        assert!(!app.timeline_changes()[0].render());
        assert!(app.timeline_changes()[0].operations().is_empty());
        assert!(app.timeline_changes()[0].derived_view_changed());
    }

    #[test]
    fn workspace_patch_merge_coalesces_remove_then_upsert_across_derived_views() {
        let setup_session = || {
            let session = WorkspaceSessionState::default();
            let mut view = session.view.borrow_mut();
            view.select_conversation("C1");
            view.channels
                .entry("C1".to_string())
                .or_default()
                .context_messages = Some(Arc::new(normalize_messages(vec![Arc::new(message(
                "10.0", "ctx-old",
            ))])));
            view.start_search();
            view.apply_search_results(vec![SearchMatch {
                channel: Some(crate::models::SlackSearchChannel {
                    id: Some("C1".into()),
                    name: Some("general".into()),
                }),
                ts: Some("10.0".into()),
                text: Some("search-old".into()),
                ..Default::default()
            }]);
            view.start_saved();
            view.apply_saved(vec![SavedItem {
                channel: Some("C1".into()),
                message: Some(message("10.0", "saved-old")),
                ..Default::default()
            }]);
            view.select_conversation("C1");
            drop(view);
            session
        };

        let patches = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Remove {
                        message_ts: "10.0".into(),
                    }],
                }],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(message("10.0", "reborn")))],
                }],
            )
            .unwrap(),
        ];

        let seq = setup_session();
        for patch in &patches {
            seq.apply_workspace_patch(patch);
        }

        let merged_session = setup_session();
        let merged = WorkspacePatch::merge(patches).unwrap();
        // Coalesced into a SINGLE TimelineChanged for Channel("C1")!
        assert_eq!(merged.changes().len(), 1);
        let app = merged_session.apply_workspace_patch(&merged).unwrap();
        assert_eq!(app.timeline_changes().len(), 1);

        assert_eq!(snapshot_session(&seq), snapshot_session(&merged_session));
        // Search, Saved, and context_messages had 10.0 removed, while channel messages has reborn!
        assert!(merged_session.view.borrow().search_results().is_empty());
        assert!(merged_session.view.borrow().saved_items().is_empty());
        assert_eq!(
            merged_session.view.borrow().channels["C1"]
                .messages
                .iter()
                .map(|m| m.text.as_deref())
                .collect::<Vec<_>>(),
            vec![Some("reborn")]
        );
    }

    #[test]
    fn workspace_patch_merge_coalesces_conversations_and_empty_thread_catalog_barriers() {
        let mut c1_base = SlackConversation {
            id: "C1".into(),
            name: Some("initial".into()),
            is_channel: Some(true),
            is_starred: Some(true),
            ..Default::default()
        };
        c1_base
            .extra
            .insert("topic".into(), serde_json::json!("alpha"));
        let mut c1_meta = SlackConversation {
            id: "C1".into(),
            name: Some("renamed".into()),
            is_private: Some(false),
            ..Default::default()
        };
        c1_meta
            .extra
            .insert("purpose".into(), serde_json::json!("beta"));

        let mut c2_meta1 = SlackConversation {
            id: "C2".into(),
            name: Some("meta-one".into()),
            is_im: Some(true),
            ..Default::default()
        };
        c2_meta1.extra.insert("k1".into(), serde_json::json!(1));
        let mut c2_meta2 = SlackConversation {
            id: "C2".into(),
            user: Some("U9".into()),
            ..Default::default()
        };
        c2_meta2.extra.insert("k2".into(), serde_json::json!(2));

        let t1 = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        let t2 = ThreadRecord::placeholder(ThreadKey::new("C2", "2.0").unwrap());

        let patches = vec![
            WorkspacePatch::new(
                rev(1),
                vec![
                    WorkspaceChange::ConversationUpsert(c1_base),
                    WorkspaceChange::ConversationMetadataUpsert(c2_meta1),
                    WorkspaceChange::ThreadCatalogChanged(vec![t1]),
                ],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![
                    WorkspaceChange::ConversationMetadataUpsert(c1_meta),
                    WorkspaceChange::ConversationMetadataUpsert(c2_meta2),
                    WorkspaceChange::ThreadCatalogChanged(Vec::new()),
                ],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(3),
                vec![WorkspaceChange::ThreadCatalogChanged(vec![t2.clone()])],
            )
            .unwrap(),
        ];

        let seq = WorkspaceSessionState::default();
        for patch in &patches {
            seq.apply_workspace_patch(patch);
        }

        let merged_session = WorkspaceSessionState::default();
        let merged = WorkspacePatch::merge(patches).unwrap();
        merged_session.apply_workspace_patch(&merged);

        assert_eq!(snapshot_session(&seq), snapshot_session(&merged_session));
        assert_eq!(
            merged_session.threads.borrow().clone().into_records(),
            vec![t2]
        );
    }

    #[test]
    fn workspace_patch_merge_preserves_cross_target_order_for_shared_message_in_derived_views() {
        let setup_session = || {
            let session = WorkspaceSessionState::default();
            let mut view = session.view.borrow_mut();
            view.select_conversation("C1");
            view.start_search();
            view.apply_search_results(vec![SearchMatch {
                channel: Some(crate::models::SlackSearchChannel {
                    id: Some("C1".into()),
                    name: Some("general".into()),
                }),
                ts: Some("100.0".into()),
                text: Some("v0".into()),
                ..Default::default()
            }]);
            view.start_saved();
            view.apply_saved(vec![SavedItem {
                channel: Some("C1".into()),
                message: Some(message("100.0", "v0")),
                ..Default::default()
            }]);
            view.select_conversation("C1");
            drop(view);
            session
        };

        let patches = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(message("100.0", "v1")))],
                }],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Thread {
                        channel_id: "C1".into(),
                        thread_ts: "100.0".into(),
                    },
                    changes: vec![MessageChange::Upsert(Box::new(message("100.0", "v2")))],
                }],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(3),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(message("100.0", "v3")))],
                }],
            )
            .unwrap(),
        ];

        let seq = setup_session();
        for patch in &patches {
            seq.apply_workspace_patch(patch);
        }

        let merged_session = setup_session();
        let merged = WorkspacePatch::merge(patches).unwrap();
        let app = merged_session.apply_workspace_patch(&merged).unwrap();

        assert_eq!(snapshot_session(&seq), snapshot_session(&merged_session));
        assert_eq!(app.timeline_changes().len(), 2);
        assert_eq!(
            merged_session.view.borrow().search_results()[0]
                .text
                .as_deref(),
            Some("v3")
        );
        assert_eq!(
            merged_session.view.borrow().saved_items()[0]
                .message
                .as_ref()
                .and_then(|m| m.text.as_deref()),
            Some("v3")
        );
    }

    #[test]
    fn workspace_patch_merge_supersedes_unaccepted_upsert_with_newer_accepted_upsert_and_vice_versa(
    ) {
        let setup_session = || {
            let session = WorkspaceSessionState::default();
            let mut view = session.view.borrow_mut();
            view.select_conversation("C1");
            view.channels
                .entry("C1".to_string())
                .or_default()
                .context_messages = Some(Arc::new(normalize_messages(vec![Arc::new(message(
                "100.0", "ctx0",
            ))])));
            view.start_search();
            view.apply_search_results(vec![SearchMatch {
                channel: Some(crate::models::SlackSearchChannel {
                    id: Some("C1".into()),
                    name: Some("general".into()),
                }),
                ts: Some("100.0".into()),
                text: Some("s0".into()),
                ..Default::default()
            }]);
            view.start_saved();
            view.apply_saved(vec![SavedItem {
                channel: Some("C1".into()),
                message: Some(message("100.0", "sv0")),
                ..Default::default()
            }]);
            view.select_conversation("C1");
            drop(view);
            session
        };

        let mut unaccepted_old = message("100.0", "old");
        unaccepted_old.thread_ts = Some("50.0".into());
        let accepted_new = message("100.0", "new");

        // Subcase A: [unaccepted("old"), accepted("new")] -> derived and base both end at "new".
        let patches_a = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(unaccepted_old))],
                }],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(accepted_new))],
                }],
            )
            .unwrap(),
        ];
        let seq_a = setup_session();
        for patch in &patches_a {
            seq_a.apply_workspace_patch(patch);
        }
        let merged_a = setup_session();
        merged_a.apply_workspace_patch(&WorkspacePatch::merge(patches_a).unwrap());
        assert_eq!(snapshot_session(&seq_a), snapshot_session(&merged_a));
        assert_eq!(
            merged_a.view.borrow().search_results()[0].text.as_deref(),
            Some("new")
        );
        assert_eq!(
            merged_a.view.borrow().saved_items()[0]
                .message
                .as_ref()
                .and_then(|m| m.text.as_deref()),
            Some("new")
        );

        // Subcase B: [accepted("v1"), unaccepted("v2")] -> base stays "v1", derived advances to "v2".
        let accepted_v1 = message("100.0", "v1");
        let mut unaccepted_v2 = message("100.0", "v2");
        unaccepted_v2.thread_ts = Some("50.0".into());
        let patches_b = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(accepted_v1))],
                }],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::TimelineChanged {
                    target: TimelineTarget::Channel("C1".into()),
                    changes: vec![MessageChange::Upsert(Box::new(unaccepted_v2))],
                }],
            )
            .unwrap(),
        ];
        let seq_b = setup_session();
        for patch in &patches_b {
            seq_b.apply_workspace_patch(patch);
        }
        let merged_b = setup_session();
        merged_b.apply_workspace_patch(&WorkspacePatch::merge(patches_b).unwrap());
        assert_eq!(snapshot_session(&seq_b), snapshot_session(&merged_b));
        assert_eq!(
            merged_b.view.borrow().channels["C1"].messages[0]
                .text
                .as_deref(),
            Some("v1")
        );
        assert_eq!(
            merged_b.view.borrow().search_results()[0].text.as_deref(),
            Some("v2")
        );
    }

    #[test]
    fn workspace_patch_merge_preserves_user_directory_across_users_reset_and_partial_user_upserts()
    {
        // Subcase A: unchanged sparse U2 in UsersReset followed by partial UserUpsert(U2 bot-only)
        // must keep U2's prior projected display name ("Grace Hopper").
        let setup_sparse = || {
            let session = WorkspaceSessionState::default();
            let u1_old = projected_user("U1", "Ada Old");
            let u2_sparse = SlackUser {
                id: Some("U2".into()),
                ..Default::default()
            };
            session
                .users
                .borrow_mut()
                .insert("U1".into(), u1_old.clone());
            session.users.borrow_mut().insert("U2".into(), u2_sparse);
            session.user_directory.project_users([&u1_old], true);
            session
                .user_directory
                .merge_user_names([("U2".to_string(), "Grace Hopper".to_string())]);
            session
        };

        let u1_new = projected_user("U1", "Ada New");
        let u2_sparse = SlackUser {
            id: Some("U2".into()),
            ..Default::default()
        };
        let u2_bot_only = SlackUser {
            id: Some("U2".into()),
            is_bot: Some(true),
            ..Default::default()
        };
        let patches_a = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::UsersReset(vec![u1_new, u2_sparse])],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::UserUpsert(u2_bot_only.clone())],
            )
            .unwrap(),
        ];

        let seq_a = setup_sparse();
        for patch in &patches_a {
            seq_a.apply_workspace_patch(patch);
        }
        let merged_a = setup_sparse();
        let app_a = merged_a
            .apply_workspace_patch(&WorkspacePatch::merge(patches_a).unwrap())
            .unwrap();
        assert_eq!(snapshot_session(&seq_a), snapshot_session(&merged_a));
        assert_eq!(
            merged_a
                .user_directory
                .user_names
                .borrow()
                .get("U2")
                .map(String::as_str),
            Some("Grace Hopper")
        );
        assert!(merged_a.user_directory.bot_user_ids.borrow().contains("U2"));
        assert_eq!(app_a.projected_user_ids(), &["U1", "U2"]);

        // Subcase B: UsersReset([U2 named Alice]) followed by partial UserUpsert(U2 bot-only)
        // must keep "Alice" while setting bot = true.
        let patches_b = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::UsersReset(vec![projected_user(
                    "U2", "Alice",
                )])],
            )
            .unwrap(),
            WorkspacePatch::new(rev(2), vec![WorkspaceChange::UserUpsert(u2_bot_only)]).unwrap(),
        ];
        let seq_b = WorkspaceSessionState::default();
        for patch in &patches_b {
            seq_b.apply_workspace_patch(patch);
        }
        let merged_b = WorkspaceSessionState::default();
        merged_b.apply_workspace_patch(&WorkspacePatch::merge(patches_b).unwrap());
        assert_eq!(snapshot_session(&seq_b), snapshot_session(&merged_b));
        assert_eq!(
            merged_b
                .user_directory
                .user_names
                .borrow()
                .get("U2")
                .map(String::as_str),
            Some("Alice")
        );
        assert!(merged_b.user_directory.bot_user_ids.borrow().contains("U2"));
    }

    #[test]
    fn workspace_patch_bootstrap_reset_reports_net_read_state_changes_and_clears_superseded_ids() {
        let unread = ConversationReadState {
            server_has_unreads: true,
            server_mention_count: 2,
            ..Default::default()
        };

        // Subcase A: standalone BootstrapReset reports channels whose read state changed.
        let session_a = WorkspaceSessionState::default();
        session_a
            .read_states
            .borrow_mut()
            .upsert("C2", unread.clone());
        let boot_a = WorkspacePatch::new(
            rev(1),
            vec![WorkspaceChange::BootstrapReset(WorkspaceBootstrapData {
                read_states: UnreadLedger::from_entries(vec![("C1".to_string(), unread.clone())]),
                ..Default::default()
            })],
        )
        .unwrap();
        let app_a = session_a.apply_workspace_patch(&boot_a).unwrap();
        assert_eq!(app_a.read_state_changed_ids(), &["C1", "C2"]);

        // Subcase B: pre-reset ReadStatesChanged("C99") rolled back by BootstrapReset(empty)
        // clears superseded "C99".
        let session_b = WorkspaceSessionState::default();
        let patches_b = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::ReadStatesChanged(vec![(
                    "C99".to_string(),
                    unread.clone(),
                )])],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::BootstrapReset(
                    WorkspaceBootstrapData::default(),
                )],
            )
            .unwrap(),
        ];
        let app_b = session_b
            .apply_workspace_patch(&WorkspacePatch::merge(patches_b).unwrap())
            .unwrap();
        assert!(app_b.read_state_changed_ids().is_empty());

        // Subcase C: pre-reset ReadStatesChanged("C1": unread) followed by
        // BootstrapReset("C1": unread) still reports "C1" relative to baseline!
        let session_c = WorkspaceSessionState::default();
        let patches_c = vec![
            WorkspacePatch::new(
                rev(1),
                vec![WorkspaceChange::ReadStatesChanged(vec![(
                    "C1".to_string(),
                    unread.clone(),
                )])],
            )
            .unwrap(),
            WorkspacePatch::new(
                rev(2),
                vec![WorkspaceChange::BootstrapReset(WorkspaceBootstrapData {
                    read_states: UnreadLedger::from_entries(vec![("C1".to_string(), unread)]),
                    ..Default::default()
                })],
            )
            .unwrap(),
        ];
        let app_c = session_c
            .apply_workspace_patch(&WorkspacePatch::merge(patches_c).unwrap())
            .unwrap();
        assert_eq!(app_c.read_state_changed_ids(), &["C1"]);
    }

    struct SplitMix64(u64);

    impl SplitMix64 {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        fn range(&mut self, upper: usize) -> usize {
            (self.next_u64() as usize) % upper
        }

        fn bool(&mut self) -> bool {
            (self.next_u64() & 1) == 1
        }
    }

    fn random_conversation(rng: &mut SplitMix64, id: &str) -> SlackConversation {
        let mut conv = SlackConversation {
            id: id.to_string(),
            name: rng.bool().then(|| format!("chan-{id}-{}", rng.range(4))),
            user: rng.bool().then(|| format!("U{}", rng.range(4))),
            is_channel: rng.bool().then(|| rng.bool()),
            is_group: rng.bool().then(|| rng.bool()),
            is_im: rng.bool().then(|| rng.bool()),
            is_mpim: rng.bool().then(|| rng.bool()),
            is_private: rng.bool().then(|| rng.bool()),
            is_archived: rng.bool().then(|| rng.bool()),
            is_starred: rng.bool().then(|| rng.bool()),
            ..Default::default()
        };
        if rng.bool() {
            conv.extra.insert(
                format!("k{}", rng.range(3)),
                serde_json::json!(rng.range(10)),
            );
        }
        conv
    }

    fn random_message(rng: &mut SplitMix64, ts_pool: &[&str], roots: &[&str]) -> SlackMessage {
        let ts = ts_pool[rng.range(ts_pool.len())];
        let mut msg = message(ts, &format!("msg-{ts}-v{}", rng.range(8)));
        msg.user = Some(format!("U{}", rng.range(4)));
        match rng.range(4) {
            0 => {}
            1 => {
                // Non-broadcast thread reply: always pick a parent root != ts.
                let candidate = roots[rng.range(roots.len())];
                let parent = if candidate == ts {
                    roots
                        .iter()
                        .copied()
                        .find(|&root| root != ts)
                        .expect("at least two distinct roots")
                } else {
                    candidate
                };
                msg.thread_ts = Some(parent.to_string());
            }
            2 => {
                // Broadcast thread reply
                msg.thread_ts = Some(roots[rng.range(roots.len())].to_string());
                msg.subtype = Some("thread_broadcast".to_string());
            }
            _ => {
                msg.subtype = Some("reply_broadcast".to_string());
                msg.thread_ts = Some(roots[rng.range(roots.len())].to_string());
            }
        }
        msg
    }

    fn random_user_upsert(rng: &mut SplitMix64) -> SlackUser {
        let uid = format!("U{}", rng.range(5));
        match rng.range(5) {
            0 => {
                let mut user = projected_user(&uid, &format!("User-{uid}-{}", rng.range(4)));
                if rng.range(6) == 0 {
                    user.id = Some("   ".to_string());
                }
                user
            }
            1 => SlackUser {
                id: Some(uid),
                is_bot: Some(rng.bool()),
                ..Default::default()
            },
            2 => SlackUser {
                id: Some(uid),
                profile: Some(crate::models::SlackUserProfile {
                    status_text: Some(if rng.bool() {
                        format!("status-{}", rng.range(3))
                    } else {
                        String::new()
                    }),
                    status_emoji: Some(":wave:".to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            3 => {
                let mut user = projected_user(&uid, &format!("NoAvatar-{uid}-{}", rng.range(3)));
                if let Some(profile) = user.profile.as_mut() {
                    profile.image_72 = None;
                }
                user
            }
            _ => SlackUser {
                id: Some(uid.clone()),
                name: Some(format!("Partial-{uid}-{}", rng.range(4))),
                is_bot: rng.bool().then(|| rng.bool()),
                ..Default::default()
            },
        }
    }

    fn random_read_state(rng: &mut SplitMix64, ts_pool: &[&str]) -> ConversationReadState {
        let mut live_mentions = std::collections::BTreeSet::new();
        if rng.bool() {
            live_mentions.insert(ts_pool[rng.range(ts_pool.len())].to_string());
        }
        ConversationReadState {
            last_read: rng
                .bool()
                .then(|| ts_pool[rng.range(ts_pool.len())].to_string()),
            server_latest: rng
                .bool()
                .then(|| ts_pool[rng.range(ts_pool.len())].to_string()),
            server_mention_count: rng.range(5) as u64,
            server_unread_count: rng.range(5) as u64,
            server_has_unreads: rng.bool(),
            live_mentions,
            live_latest_unread: rng
                .bool()
                .then(|| ts_pool[rng.range(ts_pool.len())].to_string()),
        }
    }

    fn random_thread_record(
        rng: &mut SplitMix64,
        channels: &[&str],
        roots: &[&str],
    ) -> ThreadRecord {
        let key = ThreadKey::new(
            channels[rng.range(channels.len())],
            roots[rng.range(roots.len())],
        )
        .unwrap();
        let mut record = ThreadRecord::placeholder(key.clone());
        record.reply_count = rng.range(6) as u64;
        record.read_reply_count = rng.range(6) as u64;
        record.subscribed = match rng.range(3) {
            0 => None,
            1 => Some(true),
            _ => Some(false),
        };
        if rng.bool() {
            record.root = Some(message(&key.root_ts, &format!("root-{}", rng.range(4))).into());
        }
        record
    }

    fn seed_initial_session(seed: u64, ts_pool: &[&str]) -> WorkspaceSessionState {
        let mut rng = SplitMix64::new(seed ^ 0xA5A5_5A5A_F0F0_0F0F);
        let session = WorkspaceSessionState::default();
        let channels = ["C1", "C2", "C3"];

        let mut initial_convs = Vec::new();
        for &cid in &channels {
            if rng.bool() {
                initial_convs.push(random_conversation(&mut rng, cid));
            }
        }
        *session.conversations.borrow_mut() = ConversationCatalog::from_cached(initial_convs);

        for uid in ["U0", "U1", "U2", "U3"] {
            match rng.range(4) {
                0 => {}
                1 => {
                    let full = projected_user(uid, &format!("Rich-{uid}"));
                    session.user_directory.project_users([&full], true);
                    session.users.borrow_mut().insert(uid.to_string(), full);
                }
                2 => {
                    // Sparse `users` entry alongside rich pre-projected `user_directory`.
                    let rich = projected_user(uid, &format!("Cached-{uid}"));
                    session.user_directory.project_users([&rich], true);
                    session.users.borrow_mut().insert(
                        uid.to_string(),
                        SlackUser {
                            id: Some(uid.to_string()),
                            ..Default::default()
                        },
                    );
                }
                _ => {
                    session
                        .user_directory
                        .merge_user_names([(uid.to_string(), format!("Lookup-{uid}"))]);
                }
            }
        }

        let mut view = session.view.borrow_mut();
        for &cid in &channels {
            match rng.range(4) {
                0 => {}
                1 => {
                    let msgs = (0..rng.range(3))
                        .map(|_| message(ts_pool[rng.range(ts_pool.len())], "hist"))
                        .collect();
                    view.apply_history(cid, msgs, rng.bool(), None, false, false);
                }
                2 => {
                    let msgs = vec![
                        Arc::new(message(ts_pool[1], "ctx1")),
                        Arc::new(message(ts_pool[3], "ctx2")),
                    ];
                    view.channels
                        .entry(cid.to_string())
                        .or_default()
                        .context_messages = Some(Arc::new(normalize_messages(msgs)));
                }
                _ => {
                    view.fail_history(cid);
                }
            }
        }

        let mut search_matches = Vec::with_capacity(channels.len() * ts_pool.len());
        let mut saved_items = Vec::with_capacity(channels.len() * ts_pool.len());
        for &cid in &channels {
            for &ts in ts_pool {
                search_matches.push(SearchMatch {
                    channel: Some(crate::models::SlackSearchChannel {
                        id: Some(cid.to_string()),
                        name: Some("chan".to_string()),
                    }),
                    ts: Some(ts.to_string()),
                    text: Some(format!("s-{cid}-{ts}")),
                    ..Default::default()
                });
                saved_items.push(SavedItem {
                    channel: Some(cid.to_string()),
                    message: Some(message(ts, &format!("sv-{cid}-{ts}"))),
                    ..Default::default()
                });
            }
        }
        view.start_search();
        view.apply_search_results(search_matches);
        view.start_saved();
        view.apply_saved(saved_items);

        match rng.range(4) {
            0 => {
                view.select_conversation(channels[rng.range(channels.len())]);
            }
            1 => {
                let cid = channels[rng.range(channels.len())];
                let root = ts_pool[rng.range(2)];
                view.select_conversation(cid);
                view.open_thread(cid, root);
                if rng.bool() {
                    view.apply_thread(cid, root, vec![message(root, "parent")], false, None, false);
                } else if let Some(thread) = view.thread.as_mut() {
                    thread.context_messages = Some(Arc::new(normalize_messages(vec![Arc::new(
                        message(root, "tctx"),
                    )])));
                }
            }
            2 => view.show_threads(),
            _ => {}
        }
        drop(view);

        let base_steps = rng.range(4) as u64;
        if base_steps > 0 {
            session.apply_workspace_patch(&WorkspacePatch::empty_for_test(rev(base_steps)));
        }
        session
    }

    #[test]
    fn workspace_patch_merge_after_matches_sequential_application_across_250_random_sequences() {
        let channels = ["C1", "C2", "C3"];
        let roots = ["100.0", "200.0"];
        let ts_pool = ["100.0", "200.0", "300.0", "400.0", "500.0"];

        for seed in 0..250u64 {
            let seq_session = seed_initial_session(seed, &ts_pool);
            let merged_session = seed_initial_session(seed, &ts_pool);
            let base_rev = seq_session.workspace_patch_revision();

            let mut rng = SplitMix64::new(seed.wrapping_mul(6364136223846793005).wrapping_add(1));
            let patch_count = 1 + rng.range(20);
            let mut next_step = (0..10u64).find(|&s| rev(s) == base_rev).unwrap_or(0);
            let mut patches = Vec::with_capacity(patch_count);

            for _ in 0..patch_count {
                let patch_rev = match rng.range(8) {
                    // Stale or duplicate revision
                    0 if next_step > 0 => rev(rng.range(next_step as usize + 1) as u64),
                    // Monotonic step (+1 or +2)
                    _ => {
                        next_step += 1 + (rng.range(2) as u64);
                        rev(next_step)
                    }
                };

                if rng.range(12) == 0 && patch_rev > WorkspaceRevision::INITIAL {
                    patches.push(WorkspacePatch::empty_for_test(patch_rev));
                    continue;
                }

                let barrier_free = seed % 2 == 1;
                let change_count = 1 + rng.range(5);
                let mut changes = Vec::with_capacity(change_count);
                for _ in 0..change_count {
                    let kind = if barrier_free {
                        // Exercise long barrier-free segments with dense cross-target
                        // `(Channel, Thread)` and same-`ts` interleavings.
                        match rng.range(8) {
                            0 => 0,
                            1 => 1,
                            2 => 4,
                            3..=5 => 6,
                            6 => 8,
                            _ => 10,
                        }
                    } else {
                        rng.range(12)
                    };
                    let change = match kind {
                        0 => {
                            let cid = channels[rng.range(channels.len())];
                            WorkspaceChange::ConversationUpsert(random_conversation(&mut rng, cid))
                        }
                        1 => {
                            let cid = channels[rng.range(channels.len())];
                            WorkspaceChange::ConversationMetadataUpsert(random_conversation(
                                &mut rng, cid,
                            ))
                        }
                        2 => WorkspaceChange::ConversationRemoved {
                            channel_id: channels[rng.range(channels.len())].to_string(),
                        },
                        3 => {
                            let mut convs = Vec::new();
                            for &cid in &channels {
                                if rng.bool() {
                                    convs.push(random_conversation(&mut rng, cid));
                                }
                            }
                            WorkspaceChange::ConversationsReset(convs)
                        }
                        4 => WorkspaceChange::UserUpsert(random_user_upsert(&mut rng)),
                        5 => {
                            let mut users = Vec::new();
                            for i in 0..4 {
                                if rng.bool() {
                                    let uid = format!("U{i}");
                                    if rng.bool() {
                                        users.push(projected_user(
                                            &uid,
                                            &format!("Reset-{uid}-{}", rng.range(3)),
                                        ));
                                    } else {
                                        users.push(SlackUser {
                                            id: Some(uid),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                            WorkspaceChange::UsersReset(users)
                        }
                        6 | 7 => {
                            let target = if rng.bool() {
                                TimelineTarget::Channel(
                                    channels[rng.range(channels.len())].to_string(),
                                )
                            } else {
                                TimelineTarget::Thread {
                                    channel_id: channels[rng.range(channels.len())].to_string(),
                                    thread_ts: roots[rng.range(roots.len())].to_string(),
                                }
                            };
                            let msg_op_count = 1 + rng.range(5);
                            let mut msg_changes = Vec::with_capacity(msg_op_count);
                            for _ in 0..msg_op_count {
                                if rng.range(3) == 0 {
                                    msg_changes.push(MessageChange::Remove {
                                        message_ts: ts_pool[rng.range(ts_pool.len())].to_string(),
                                    });
                                } else {
                                    msg_changes.push(MessageChange::Upsert(Box::new(
                                        random_message(&mut rng, &ts_pool, &roots),
                                    )));
                                }
                            }
                            WorkspaceChange::TimelineChanged {
                                target,
                                changes: msg_changes,
                            }
                        }
                        8 => {
                            let records = (0..(1 + rng.range(3)))
                                .map(|_| random_thread_record(&mut rng, &channels, &roots))
                                .collect();
                            WorkspaceChange::ThreadCatalogChanged(records)
                        }
                        9 => WorkspaceChange::ThreadCatalogChanged(Vec::new()),
                        10 => {
                            let states = (0..(1 + rng.range(3)))
                                .map(|_| {
                                    (
                                        channels[rng.range(channels.len())].to_string(),
                                        random_read_state(&mut rng, &ts_pool),
                                    )
                                })
                                .collect();
                            WorkspaceChange::ReadStatesChanged(states)
                        }
                        _ => {
                            let mut convs = Vec::new();
                            for &cid in &channels {
                                if rng.bool() {
                                    convs.push(random_conversation(&mut rng, cid));
                                }
                            }
                            let mut users = Vec::new();
                            for i in 0..3 {
                                if rng.bool() {
                                    users.push(projected_user(
                                        &format!("U{i}"),
                                        &format!("Boot{i}"),
                                    ));
                                }
                            }
                            let threads = (0..rng.range(3))
                                .map(|_| random_thread_record(&mut rng, &channels, &roots))
                                .collect();
                            let mut read_entries = Vec::new();
                            for &cid in &channels {
                                if rng.bool() {
                                    read_entries.push((
                                        cid.to_string(),
                                        random_read_state(&mut rng, &ts_pool),
                                    ));
                                }
                            }
                            let read_states = UnreadLedger::from_entries(read_entries);
                            WorkspaceChange::BootstrapReset(WorkspaceBootstrapData {
                                conversations: convs,
                                users,
                                histories: HashMap::new(),
                                threads,
                                read_states,
                            })
                        }
                    };
                    changes.push(change);
                }

                if patch_rev > WorkspaceRevision::INITIAL {
                    patches.push(WorkspacePatch::new(patch_rev, changes).unwrap());
                }
            }

            for patch in &patches {
                seq_session.apply_workspace_patch(patch);
            }
            if let Some(merged) = WorkspacePatch::merge_after(base_rev, patches) {
                merged_session.apply_workspace_patch(&merged);
            }

            assert_eq!(
                snapshot_session(&seq_session),
                snapshot_session(&merged_session),
                "merge_after diverged from sequential application on seed {seed}"
            );
        }
    }
}

#[cfg(test)]
#[test]
fn perf_guard_replace_if_changed_preserves_pointers() {
    use crate::models::{count_slack_message_clones, SlackMessage};
    use std::sync::Arc;

    let msg1 = SlackMessage {
        ts: "2".to_string(),
        text: Some("first".to_string()),
        ..Default::default()
    };
    let msg2 = SlackMessage {
        ts: "1".to_string(),
        text: Some("second".to_string()),
        ..Default::default()
    };

    let mut messages = Arc::new(vec![Arc::new(msg1.clone()), Arc::new(msg2.clone())]);
    let ptr1 = Arc::as_ptr(&messages[0]);
    let ptr2 = Arc::as_ptr(&messages[1]);
    let outer_ptr = Arc::as_ptr(&messages);

    // 0 messages changed
    let merged = merge_message_refresh(&[], vec![msg1.clone(), msg2.clone()]);
    let (clones, changed) =
        count_slack_message_clones(|| replace_if_changed(&mut messages, merged));
    assert!(!changed);
    assert_eq!(clones, 0);
    assert!(std::ptr::eq(Arc::as_ptr(&messages), outer_ptr));
    assert!(std::ptr::eq(Arc::as_ptr(&messages[0]), ptr1));

    // 1 message changed
    let msg2_edit = SlackMessage {
        text: Some("edited".to_string()),
        ..msg2.clone()
    };
    let merged = merge_message_refresh(&[], vec![msg1.clone(), msg2_edit.clone()]);
    let changed = replace_if_changed(&mut messages, merged);
    assert!(changed);
    // msg1 should still point to the same Arc
    assert!(std::ptr::eq(Arc::as_ptr(&messages[0]), ptr1));
    // msg2 should be a new pointer
    assert!(!std::ptr::eq(Arc::as_ptr(&messages[1]), ptr2));
}

#[cfg(test)]
#[test]
fn perf_guard_apply_history_pagination_and_refresh_clone_zero_messages() {
    let mut state = WorkspaceViewState::default();
    let channel_id = "C1";
    fn message(ts: &str, text: &str) -> crate::models::SlackMessage {
        crate::models::SlackMessage {
            ts: ts.to_string(),
            text: Some(text.to_string()),
            ..crate::models::SlackMessage::default()
        }
    }

    let initial_messages: Vec<crate::models::SlackMessage> = (0..100)
        .map(|i| message(&format!("{i}.000"), "test"))
        .collect();
    state.apply_history(channel_id, initial_messages, true, None, false, false);

    let original_arcs = state.channels[channel_id].messages.clone();
    assert_eq!(original_arcs.len(), 100);

    // Older page
    let page_messages: Vec<crate::models::SlackMessage> = (100..120)
        .map(|i| message(&format!("{i}.000"), "test"))
        .collect();

    let (clones, _) = crate::models::count_slack_message_clones(|| {
        state.apply_history(channel_id, page_messages, true, None, true, false);
    });

    assert_eq!(clones, 0);
    let new_arcs = &state.channels[channel_id].messages;
    assert_eq!(new_arcs.len(), 120);

    // Assert Arc::ptr_eq holds for all 100 original messages
    for old_arc in original_arcs.iter() {
        let found = new_arcs.iter().find(|m| m.ts == old_arc.ts).unwrap();
        assert!(std::sync::Arc::ptr_eq(old_arc, found));
    }

    let after_older_arcs = state.channels[channel_id].messages.clone();

    // Refresh with an identical 20-message latest snapshot
    let snapshot_messages: Vec<crate::models::SlackMessage> = (0..20)
        .map(|i| message(&format!("{i}.000"), "test"))
        .collect();

    let (clones, _) = crate::models::count_slack_message_clones(|| {
        state.apply_history(channel_id, snapshot_messages, true, None, false, false);
    });

    assert_eq!(clones, 0);
    let final_arcs = &state.channels[channel_id].messages;
    assert_eq!(final_arcs.len(), 20);

    for final_arc in final_arcs.iter() {
        let found = after_older_arcs
            .iter()
            .find(|m| m.ts == final_arc.ts)
            .unwrap();
        assert!(std::sync::Arc::ptr_eq(final_arc, found));
    }
}
