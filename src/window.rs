/* window.rs
 *
 * Copyright 2026 Vincent van Adrighem
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <https://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::activity::{self, ActivityObservation};
use crate::attention::AttentionDecision;
use crate::attention_settings;
use crate::auth;
use crate::composer::{
    all_mention_candidates, channel_candidates, channel_completion_index, channel_token_at_caret,
    common_prefix_len, completion_key_action, composer_draft_from_message,
    decode_rich_composer_draft, emoji_token_at_caret, encode_rich_composer_draft,
    expand_composer_semantic_selection, hydrate_composer_mentions, mention_completion_index,
    mention_token_at_caret, message_edit_key_action, replace_channel_token, replace_emoji_token,
    replace_mention_token, search_channel_index, search_mention_index,
    serialize_composer_semantics, text_view_enter_action, text_view_text, validate_slash_command,
    ChannelCandidate, ChannelCompletionIndex, ChannelToken, CompletionKeyAction,
    ComposerAttachmentDraft, ComposerBlockKind, ComposerBlockSpan, ComposerEntityKind,
    ComposerEntitySpan, ComposerStyleSpan, ComposerTextStyle, EmojiToken, MentionCandidate,
    MentionCompletionIndex, MentionSpan, MentionTarget, MentionToken, MessageEditKeyAction,
    RichComposerDraft, SlashCommandValidation, TextViewEnterAction, COMPOSER_COMPLETION_LIMIT,
};
use crate::config;
use crate::conversation_catalog::ConversationTitlesCache;
use crate::drafts::{DraftKey, DraftSettings, Drafts};
use crate::emoji::{
    emoji_completion_index, emoji_picker_accessible_label, move_emoji_picker_selection,
    search_emoji_index, EmojiCatalog, EmojiCompletionIndex, EmojiEntry, EmojiPickerMove,
    EmojiValue,
};
use crate::huddles::fallback::external_huddle_url;
use crate::huddles::presentation::{present_huddle, HuddlePrimaryAction};
use crate::huddles::state::{
    HuddleCommand, HuddleDevice, HuddleDeviceKind, HuddleEvent, HuddlePhase,
    HuddleScreenShareState, HuddleSnapshot,
};
use crate::message_handoff::{
    open_resolved_handoff, ExternalOpenCompletion, ExternalOpenError, ExternalOpener,
    HandoffProvenance, MessageControlRegistry, MessageRef, SafeSlackPermalink, TimelineSurfaceId,
};
use crate::message_markup::{MessageRenderContext, TimelineScrollBehavior};
use crate::models::{
    AuthInfo, SavedItem, SearchMatch, SlackConversation, SlackFile, SlackMessage, SlackUser,
    SlackUserStatus,
};
use crate::realtime::{RealtimePhase, RealtimeStatus, RealtimeTransport};
use crate::rendering::{
    self, attachment_image_asset_request, bounded_image_asset_request,
    document_image_asset_request, image_asset_request, message_uses_image_asset_matching,
};
use crate::runtime::{
    preview_workspace_cache_key, preview_workspace_scope, AppRuntime, ChannelInfoResult,
    OperationContext, RequestId, RuntimeCommand, RuntimeCommandRejection, RuntimeEvent,
    RuntimeEventKind, RuntimeEventMeta, RuntimeFailure, RuntimeFailureCategory, RuntimeIdentity,
    RuntimeOperation, RuntimeTarget, SessionId, UploadAttachment,
};
use crate::runtime_mailbox::RuntimeEventReceiver;
use crate::search::{CompletionCache, CompletionMatches, StampedCell};
use crate::shortcuts::WINDOW_SHORTCUTS;
use crate::sidebar::{
    self, ConversationKind, ConversationPickerAction, KeyedSidebarItem, SidebarItemModel,
    SidebarProjection, SidebarProjectionOperation, SidebarRowModel, SidebarSectionKind,
};
#[cfg(test)]
use crate::sidebar::{ConversationPickerItem, ConversationPickerSections, SidebarItemKey};
use crate::slack_link::{
    resolve_slack_uri, slack_app_web_fallback, SlackFileAction, SlackUri, SlackUriResolution,
    SlackUriTarget,
};
use crate::status_dialog::*;
use crate::thread_pane::ThreadPane;
use crate::timeline::cache::decode;
use crate::workspace_pipeline::{TimelineTarget, WorkspacePatch, WorkspaceRevision};
use crate::workspace_state::{
    ChannelLookupOutcome, ConversationOpenCoordinator, ConversationOpenIntent,
    ConversationOpenPosition, ConversationOpenRenderAction, ConversationPatchRemoval,
    ConversationSelectionDecision, MainMessageView, SharedMessages, SidebarMode,
    ThreadApplyOutcome, ThreadOpenOutcome, TimelineProjectionApplication,
    TimelineProjectionOperation, WorkspaceLifecycle, WorkspaceLifecycleEvent,
    WorkspaceScrollBehavior, WorkspaceSessionState, DISCOVERY_STARTUP_DELAY,
};
use canvas_tabs::{CanvasSource, CanvasTabSelection};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct UiInvalidations(pub u16);

impl UiInvalidations {
    pub const SIDEBAR: Self = Self(1 << 0);
    pub const MAIN: Self = Self(1 << 1);
    pub const THREAD: Self = Self(1 << 2);
    pub const TITLE: Self = Self(1 << 3);
    pub const PICKER: Self = Self(1 << 4);
    pub const PEOPLE_PICKER: Self = Self(1 << 5);
    pub const COMPLETION: Self = Self(1 << 6);
    pub const ACTIVITY: Self = Self(1 << 7);
    /// The main timeline's "New" separator and dwell-read recheck.
    pub const MAIN_READ_MARKS: Self = Self(1 << 8);
    /// The open thread's "New" separator and dwell-read recheck.
    pub const THREAD_READ_MARKS: Self = Self(1 << 9);
    /// Image assets that arrived since the last flush
    /// (`imp::ConduitWindow::arrived_image_keys`).
    pub const IMAGES: Self = Self(1 << 10);
    /// Incremental sidebar conversation row updates (`PendingUiInvalidations`).
    pub const SIDEBAR_ROWS: Self = Self(1 << 11);
    /// Unread mention and reaction count on the Activity rail button.
    pub const ACTIVITY_BADGE: Self = Self(1 << 12);
    /// Unread followed-thread count on the Threads rail button.
    pub const THREADS_BADGE: Self = Self(1 << 13);
    /// The conversation tab strip and canvas page (`canvas_tabs`). Never
    /// implies `MAIN`: canvas changes leave the timeline alone.
    pub const CANVAS: Self = Self(1 << 14);

    pub fn contains(self, invalidation: Self) -> bool {
        self.0 & invalidation.0 != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, invalidations: Self) -> bool {
        let was_empty = self.0 == 0;
        self.0 |= invalidations.0;
        was_empty
    }

    pub fn take(&mut self) -> Self {
        std::mem::take(self)
    }

    /// Drops `invalidations` from the pending set, for surfaces that were
    /// just rendered synchronously and no longer need their queued flush.
    pub fn remove(&mut self, invalidations: Self) {
        self.0 &= !invalidations.0;
    }
}

impl std::ops::BitOr for UiInvalidations {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

/// Coalesced per-frame UI invalidation flags and incremental sidebar row IDs.
///
/// Keeps `SIDEBAR` and `SIDEBAR_ROWS` mutually exclusive so a full sidebar
/// rebuild always supersedes and clears dirty row IDs.
#[derive(Debug, Default)]
struct PendingUiInvalidations {
    flags: UiInvalidations,
    dirty_sidebar_conversation_ids: BTreeSet<String>,
}

impl PendingUiInvalidations {
    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.flags.is_empty()
    }

    #[cfg(test)]
    fn flags(&self) -> UiInvalidations {
        self.flags
    }

    #[cfg(test)]
    fn dirty_sidebar_conversation_ids(&self) -> &BTreeSet<String> {
        &self.dirty_sidebar_conversation_ids
    }

    fn queue(&mut self, mut invalidations: UiInvalidations) -> bool {
        if invalidations.contains(UiInvalidations::SIDEBAR) {
            invalidations.remove(UiInvalidations::SIDEBAR_ROWS);
            self.flags.remove(UiInvalidations::SIDEBAR_ROWS);
            self.dirty_sidebar_conversation_ids.clear();
        } else if self.flags.contains(UiInvalidations::SIDEBAR) {
            invalidations.remove(UiInvalidations::SIDEBAR_ROWS);
        }
        if invalidations.is_empty() {
            return false;
        }
        self.flags.insert(invalidations);
        true
    }

    fn queue_sidebar_rows(&mut self, channel_ids: &[String]) -> bool {
        if channel_ids.is_empty() || self.flags.contains(UiInvalidations::SIDEBAR) {
            return false;
        }
        self.dirty_sidebar_conversation_ids
            .extend(channel_ids.iter().cloned());
        self.flags.insert(UiInvalidations::SIDEBAR_ROWS);
        true
    }

    fn clear_flags(&mut self, flags: UiInvalidations) {
        self.flags.remove(flags);
        if flags.contains(UiInvalidations::SIDEBAR) || flags.contains(UiInvalidations::SIDEBAR_ROWS)
        {
            self.dirty_sidebar_conversation_ids.clear();
        }
    }

    fn take(&mut self) -> (UiInvalidations, Vec<String>) {
        let flags = self.flags.take();
        let dirty_ids = if flags.contains(UiInvalidations::SIDEBAR) {
            self.dirty_sidebar_conversation_ids.clear();
            Vec::new()
        } else if flags.contains(UiInvalidations::SIDEBAR_ROWS) {
            std::mem::take(&mut self.dirty_sidebar_conversation_ids)
                .into_iter()
                .collect()
        } else {
            self.dirty_sidebar_conversation_ids.clear();
            Vec::new()
        };
        (flags, dirty_ids)
    }

    fn reset(&mut self) {
        self.flags = UiInvalidations::default();
        self.dirty_sidebar_conversation_ids.clear();
    }
}

#[derive(Debug, Clone)]
struct HuddleDevicePicker {
    dropdown: gtk::DropDown,
    ids: Rc<RefCell<Vec<String>>>,
    updating: Rc<Cell<bool>>,
}

#[derive(Debug, Clone)]
struct HuddlePreflightDialog {
    dialog: adw::AlertDialog,
    microphone: HuddleDevicePicker,
    speaker: HuddleDevicePicker,
    camera: HuddleDevicePicker,
}

#[derive(Debug, Clone)]
struct ComposerMentionMark {
    start: gtk::TextMark,
    end: gtk::TextMark,
    user_id: String,
    label: String,
}

#[derive(Debug)]
struct ComposerEntityMark {
    start: gtk::TextMark,
    end: gtk::TextMark,
    label: String,
    kind: ComposerEntityKind,
}

#[derive(Debug, Clone)]
struct MessageEditState {
    target: ComposerTarget,
    channel_id: String,
    original: std::sync::Arc<SlackMessage>,
    original_draft: RichComposerDraft,
    uses_rich_blocks: bool,
    submitted: bool,
}

/// Opens permalinks through the window's asynchronous URI launcher.
struct SystemExternalOpener<'a>(&'a ConduitWindow);

impl ExternalOpener for SystemExternalOpener<'_> {
    fn open(&self, permalink: &SafeSlackPermalink, done: ExternalOpenCompletion) {
        self.0
            .launch_external_uri(permalink.as_str(), move |_, outcome| match outcome {
                ExternalLaunch::Opened => done(Ok(())),
                ExternalLaunch::Dismissed => {}
                ExternalLaunch::Failed(error) => done(Err(ExternalOpenError::new(error))),
            });
    }
}

/// What `launch_file` asks the desktop to do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileLaunch {
    Open,
    ShowInFolder,
}

/// How an asynchronous external launch ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ExternalLaunch {
    Opened,
    /// The user dismissed the portal's application chooser.
    Dismissed,
    Failed(String),
}

impl From<Result<(), glib::Error>> for ExternalLaunch {
    fn from(result: Result<(), glib::Error>) -> Self {
        match result {
            Ok(()) => Self::Opened,
            Err(error)
                if error.matches(gtk::DialogError::Dismissed)
                    || error.matches(gio::IOErrorEnum::Cancelled) =>
            {
                Self::Dismissed
            }
            Err(error) => Self::Failed(error.message().to_string()),
        }
    }
}

mod imp {
    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(resource = "/eu/vanadrighem/conduit/window.ui")]
    pub struct ConduitWindow {
        #[template_child]
        pub content_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub status_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub auth_intro_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub client_id_entry: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub browser_session_check: TemplateChild<gtk::CheckButton>,
        #[template_child]
        pub xoxc_token_entry: TemplateChild<adw::PasswordEntryRow>,
        #[template_child]
        pub xoxd_token_entry: TemplateChild<adw::PasswordEntryRow>,
        #[template_child]
        pub user_agent_entry: TemplateChild<adw::EntryRow>,
        #[template_child]
        pub setup_hint_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub browser_session_howto_link: TemplateChild<gtk::LinkButton>,
        #[template_child]
        pub connect_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub connection_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub workspace_title_label: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub workspace_split: TemplateChild<adw::NavigationSplitView>,
        #[template_child]
        pub navigation_toggle_group: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub workspace_avatar: TemplateChild<adw::Avatar>,
        #[template_child]
        pub threads_unread_badge: TemplateChild<gtk::Label>,
        #[template_child]
        pub activity_unread_badge: TemplateChild<gtk::Label>,
        #[template_child]
        pub sidebar_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub sidebar_activity_page: TemplateChild<gtk::Box>,
        #[template_child]
        pub refresh_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub sidebar_filter_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub sidebar_unread_filter_switch: TemplateChild<gtk::Switch>,
        #[template_child]
        pub conversation_list: TemplateChild<gtk::ListView>,
        #[template_child]
        pub workspace_status_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub connection_status_icon: TemplateChild<gtk::Image>,
        #[template_child]
        pub message_status_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub message_title_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub message_title_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub message_title_lock: TemplateChild<gtk::Image>,
        #[template_child]
        pub message_title_action: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub message_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub navigation_back_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub message_pane: TemplateChild<gtk::Box>,
        #[template_child]
        pub conversation_tab_bar: TemplateChild<adw::ToggleGroup>,
        #[template_child]
        pub conversation_view_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub canvas_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub canvas_edited_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub canvas_reload_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub canvas_open_in_slack_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub canvas_scroller: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub canvas_document_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub canvas_state_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub canvas_status_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub canvas_toasts: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub message_view_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub message_composer: TemplateChild<gtk::Box>,
        #[template_child]
        pub message_format_breakpoint: TemplateChild<adw::BreakpointBin>,
        #[template_child]
        pub message_format_toolbar: TemplateChild<gtk::Box>,
        #[template_child]
        pub message_format_overflow: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub message_attachment_previews: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub thread_split: TemplateChild<adw::OverlaySplitView>,
        #[template_child]
        pub thread_resize_handle: TemplateChild<gtk::Separator>,
        #[template_child]
        pub message_format_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub message_format_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub message_emoji_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub message_mention_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub message_placeholder: TemplateChild<gtk::Label>,
        #[template_child]
        pub message_scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub message_entry: TemplateChild<gtk::TextView>,
        #[template_child]
        pub send_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub literal_send_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub upload_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub upload_progress: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub message_search_bar: TemplateChild<gtk::SearchBar>,
        #[template_child]
        pub message_search_entry: TemplateChild<gtk::SearchEntry>,
        #[template_child]
        pub message_search_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub search_type_dropdown: TemplateChild<gtk::DropDown>,
        #[template_child]
        pub search_from_dropdown: TemplateChild<gtk::DropDown>,
        #[template_child]
        pub search_in_dropdown: TemplateChild<gtk::DropDown>,
        #[template_child]
        pub search_date_dropdown: TemplateChild<gtk::DropDown>,
        #[template_child]
        pub huddle_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub huddle_title_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub huddle_detail_label: TemplateChild<gtk::Label>,
        #[template_child]
        pub huddle_primary_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub huddle_external_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub huddle_controls_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub huddle_mute_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub huddle_camera_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub huddle_share_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub huddle_leave_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub huddle_dismiss_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub thread_title: TemplateChild<adw::WindowTitle>,
        #[template_child]
        pub thread_pane: TemplateChild<gtk::Box>,
        #[template_child]
        pub thread_view_box: TemplateChild<gtk::Box>,
        #[template_child]
        pub thread_format_revealer: TemplateChild<gtk::Revealer>,
        #[template_child]
        pub thread_format_toggle: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        pub thread_emoji_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub thread_mention_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub thread_broadcast_check: TemplateChild<gtk::CheckButton>,
        #[template_child]
        pub thread_placeholder: TemplateChild<gtk::Label>,
        #[template_child]
        pub thread_scrolled_window: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub thread_entry: TemplateChild<gtk::TextView>,
        #[template_child]
        pub thread_format_breakpoint: TemplateChild<adw::BreakpointBin>,
        #[template_child]
        pub thread_format_toolbar: TemplateChild<gtk::Box>,
        #[template_child]
        pub thread_format_overflow: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub thread_attachment_previews: TemplateChild<gtk::FlowBox>,
        #[template_child]
        pub thread_upload_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub thread_upload_progress: TemplateChild<gtk::ProgressBar>,
        #[template_child]
        pub thread_send_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub thread_literal_send_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub close_thread_button: TemplateChild<gtk::Button>,

        pub runtime: RefCell<Option<AppRuntime>>,
        #[cfg(test)]
        pub(super) test_runtime: RefCell<Option<crate::runtime::InertTestRuntime>>,
        pub(super) request_coordinator: RefCell<RequestCoordinator>,
        pub(super) message_control_registry: RefCell<MessageControlRegistry>,
        pub(super) conversation_opening: RefCell<ConversationOpenCoordinator>,
        /// Frozen "first unread message" anchor per timeline surface (keyed by
        /// channel_id for the main view, "channel_id:thread_ts" for threads),
        /// computed once when a conversation/thread becomes visible and kept
        /// fixed across re-renders so the unread separator doesn't vanish out
        /// from under the user as read-state advances live while they scroll.
        pub settings: RefCell<Option<gio::Settings>>,
        pub connect_requested: Cell<bool>,
        pub auth_debug: Cell<bool>,
        pub(super) workspace: WorkspaceSessionState,
        pub pending_opened_conversation_ids: RefCell<HashSet<String>>,
        /// Shared so the render context's title cache can detect changes
        /// by pointer; replace or `Arc::make_mut` it, never mutate in place.
        pub discovered_channels: StampedCell<Arc<Vec<SlackConversation>>>,
        pub(super) conversation_titles: RefCell<ConversationTitlesCache>,
        pub(super) conversation_picker_view: RefCell<Option<ConversationPickerView>>,
        pub(super) conversation_picker_refresh: Cell<PickerRefreshGate>,
        pub(super) people_picker_refresh: Cell<PickerRefreshGate>,
        pub(super) people_picker_view: RefCell<Option<PeoplePickerView>>,
        pub(super) slash_commands: RefCell<Vec<String>>,
        pub(super) learned_commands: RefCell<std::collections::BTreeSet<String>>,
        pub(super) slash_catalog_denied: Cell<bool>,
        pub(super) command_refresh: Cell<Option<Instant>>,
        pub(super) completion_indexes: RefCell<CompletionIndexes>,
        pub(super) collapsed_sidebar_sections: RefCell<HashSet<SidebarSectionKind>>,
        pub(super) pending_last_conversation: RefCell<Option<LastConversation>>,
        pub(super) read_hold: RefCell<ReadHold>,
        pub status_expiry_generation: Cell<u64>,
        pub pending_profile_user_id: RefCell<Option<String>>,
        pub workspace_id: RefCell<Option<String>>,
        pub workspace_team_id: RefCell<Option<String>>,
        pub workspace_name: RefCell<Option<String>>,
        pub workspace_url: RefCell<Option<String>>,
        /// Workspace icon source, loaded through the image asset cache.
        pub workspace_icon_url: RefCell<Option<String>>,
        pub workspace_ready: Cell<bool>,
        // Cached data can make the workspace ready for routing before the initial live sync ends.
        pub initial_sync_complete: Cell<bool>,
        pub(super) pending_notification_target: RefCell<Option<NotificationTarget>>,
        pub(super) pending_message_notifications:
            RefCell<HashMap<(String, String), PendingMessageNotification>>,
        pub(super) pending_slack_uris: RefCell<VecDeque<SlackUri>>,
        pub(super) huddle_snapshot: RefCell<HuddleSnapshot>,
        pub(super) huddle_devices: RefCell<Vec<HuddleDevice>>,
        pub(super) huddle_preflight_dialog: RefCell<Option<HuddlePreflightDialog>>,
        pub(super) status_dialog: RefCell<Option<StatusDialogState>>,
        pub(super) pending_status_update: RefCell<Option<PendingStatusUpdate>>,
        pub(super) notified_huddle_call_id: RefCell<Option<String>>,
        pub drafts: RefCell<Drafts>,
        pub draft_save_generation: Cell<u64>,
        pub draft_persist_pending: Cell<bool>,
        pub pending_sent_drafts: RefCell<HashMap<DraftKey, String>>,
        pub pending_upload_drafts: RefCell<HashMap<DraftKey, Option<String>>>,
        pub sidebar_error: RefCell<Option<String>>,
        pub current_user_id: RefCell<Option<String>>,
        pub message_font_settings_handler: RefCell<Option<(gtk::Settings, glib::SignalHandlerId)>>,
        pub(super) media_viewer: RefCell<Option<MediaViewer>>,
        pub(super) thread_pane_controller: RefCell<Option<ThreadPane>>,
        pub image_assets: RefCell<CachedImageAssets>,
        pub(super) pending_image_assets: RefCell<BoundedImageAssetKeys>,
        pub(super) failed_image_assets: RefCell<BoundedImageAssetKeys>,
        pub(super) recovering_image_assets: RefCell<BoundedImageAssetKeys>,
        /// Image assets that arrived, failed or were evicted since the last
        /// frame flush (`UiInvalidations::IMAGES`).
        pub(super) arrived_image_keys: RefCell<HashSet<String>>,
        /// The canvas page controller, built in `setup_canvas_tabs`.
        pub(super) canvas_view: RefCell<Option<Rc<crate::canvas::CanvasView>>>,
        /// The active conversation tab: window view state, reset to
        /// Messages on every conversation switch.
        pub(super) canvas_tab_selection: RefCell<CanvasTabSelection>,
        /// Canvas tabs the strip holds toggles for.
        pub(super) canvas_tabs_shown: RefCell<Vec<crate::models::CanvasTab>>,
        /// Set while the strip's toggles change programmatically.
        pub(super) canvas_tabs_syncing: Cell<bool>,
        /// Whether the strip is shown and its cycling shortcuts are on.
        pub(super) canvas_tabs_active: Cell<bool>,
        /// The conversation properties the strip last synced from, so a
        /// patch that leaves them alone queues no `CANVAS` work.
        pub(super) canvas_source: RefCell<CanvasSource>,
        /// The pending debounced reload of the visible canvas.
        pub(super) canvas_stale_timer: RefCell<Option<glib::SourceId>>,
        /// Titles of canvas files, for tabs whose Slack label is empty.
        pub(super) canvas_titles: RefCell<HashMap<String, String>>,
        /// File ids a title request was sent for this session.
        pub(super) canvas_titles_requested: RefCell<HashSet<String>>,
        /// The repeating revalidation of the visible canvas, running only
        /// while a canvas tab is up and the window is active.
        pub(super) canvas_poll_timer: RefCell<Option<glib::SourceId>>,
        /// When the shown canvas was last asked for, to catch up on
        /// re-activation.
        pub(super) canvas_poll_last: Cell<Option<std::time::Instant>>,
        /// Stands in for `is-active` in tests: a test window never is.
        #[cfg(test)]
        pub(super) canvas_window_active_override: Cell<bool>,
        /// Toasts the canvas page showed, for tests.
        #[cfg(test)]
        pub(super) canvas_toasts_shown: RefCell<Vec<String>>,
        /// Main timeline re-renders since startup, for tests.
        #[cfg(test)]
        pub(super) main_message_rerenders: Cell<usize>,
        /// Tab strip syncs (`CANVAS` flushes) since startup, for tests.
        #[cfg(test)]
        pub(super) canvas_tab_syncs: Cell<usize>,
        pub(super) avatar_user_index: RefCell<AvatarUserIndex>,
        pub custom_emojis: StampedCell<Arc<HashMap<String, String>>>,
        pub realtime_status: Cell<RealtimeStatus>,
        pub(super) message_composer_completion: RefCell<Option<ComposerCompletion>>,
        pub(super) thread_composer_completion: RefCell<Option<ComposerCompletion>>,
        pub(super) message_composer_toolbar: RefCell<Option<ComposerToolbar>>,
        pub(super) thread_composer_toolbar: RefCell<Option<ComposerToolbar>>,
        pub(super) composer_format_css_provider: RefCell<Option<gtk::CssProvider>>,
        pub(super) workspace_theme_css_provider: RefCell<Option<gtk::CssProvider>>,
        pub(super) message_mentions: RefCell<Vec<ComposerMentionMark>>,
        pub(super) thread_mentions: RefCell<Vec<ComposerMentionMark>>,
        pub(super) message_entities: RefCell<Vec<ComposerEntityMark>>,
        pub(super) thread_entities: RefCell<Vec<ComposerEntityMark>>,
        pub(super) message_attachments: RefCell<Vec<ComposerAttachmentDraft>>,
        /// True while an input method preedit is shown, per composer (message, thread).
        pub(super) composer_preedit_active: Cell<[bool; 2]>,
        /// True while a composer height-cap pass is already queued.
        pub(super) composer_cap_pending: Cell<bool>,
        pub(super) thread_attachments: RefCell<Vec<ComposerAttachmentDraft>>,
        pub(super) message_edit: RefCell<Option<MessageEditState>>,
        pub(super) pending_ui_invalidations: RefCell<PendingUiInvalidations>,
        pub(super) ui_flush_scheduled: Cell<bool>,
        #[cfg(test)]
        pub(super) workspace_patch_applies: Cell<usize>,
        #[cfg(test)]
        pub(super) workspace_timeline_projections: Cell<usize>,
        #[cfg(test)]
        pub(super) ui_invalidation_flushes: Cell<usize>,
        pub(super) native_timeline_view:
            RefCell<Option<crate::timeline_message_widget::NativeTimelineView>>,
        pub(super) sidebar_projection: RefCell<SidebarProjection>,
        pub(super) sidebar_filter_generation: Cell<u64>,
        pub(super) picker_filter_generation: Cell<u64>,
        pub(super) navigation_history: RefCell<NavigationHistory<MainNavigationTarget>>,
        pub(super) restoring_navigation: Cell<bool>,
        pub(super) profile_visible: Cell<bool>,
        pub(super) secondary_view: RefCell<Option<crate::secondary_views::SecondaryView>>,
        pub(super) activity_view: RefCell<Option<crate::secondary_views::ActivityView>>,
        /// Marks the Activity list stale while the conversation sidebar is up.
        pub(super) activity_refresh: Cell<PickerRefreshGate>,
        pub(super) activity_save_pending: Cell<bool>,
        /// Scrolls the next sidebar render to the highlighted row: a
        /// conversation opened from Activity may be outside the visible rows.
        pub(super) reveal_sidebar_selection: Cell<bool>,
        /// Query of the search currently shown, for result highlighting.
        pub(super) search_query: RefCell<String>,
        /// User ids behind the "From" dropdown rows after "From anyone".
        pub(super) search_from_options: RefCell<Vec<String>>,
        /// `in:` modifiers behind the "In" dropdown rows after "In any conversation".
        pub(super) search_in_options: RefCell<Vec<String>>,
        /// Set while the dropdown models are rebuilt, so that does not search.
        pub(super) updating_search_filters: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ConduitWindow {
        const NAME: &'static str = "ConduitWindow";
        type Type = super::ConduitWindow;
        type ParentType = adw::ApplicationWindow;

        fn class_init(klass: &mut Self::Class) {
            klass.bind_template();
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    impl ObjectImpl for ConduitWindow {
        fn signals() -> &'static [glib::subclass::Signal] {
            static SIGNALS: LazyLock<Vec<glib::subclass::Signal>> = LazyLock::new(|| {
                vec![glib::subclass::Signal::builder("realtime-status-changed").build()]
            });
            SIGNALS.as_ref()
        }

        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.setup_adaptive_layout();
            obj.setup_cached_theme();
            obj.setup_runtime();
            obj.setup_message_view();
            obj.setup_activity_view();
            obj.configure_accessibility();
            obj.configure_auth_ui();
            obj.setup_settings();
            obj.setup_sidebar_list();
            obj.setup_callbacks();
            obj.setup_composer_cards();
            if std::env::var_os("CONDUIT_TEST_WORKSPACE").is_some() {
                if let Ok(names) = std::env::var("CONDUIT_TEST_COMMANDS") {
                    self.slash_commands
                        .replace(names.split_whitespace().map(str::to_owned).collect());
                    self.command_refresh.set(Some(Instant::now()));
                }
                let huddle_test = std::env::var_os("CONDUIT_TEST_HUDDLE").is_some();
                let status_test = std::env::var_os("CONDUIT_TEST_STATUS_DIALOG").is_some();
                let message_edit_test = std::env::var_os("CONDUIT_TEST_MESSAGE_EDIT").is_some();
                let initial_sync_test = std::env::var_os("CONDUIT_TEST_INITIAL_SYNC").is_some();
                let empty_new_message_test =
                    std::env::var_os("CONDUIT_TEST_EMPTY_NEW_MESSAGE").is_some();
                let conversation_restore_test =
                    std::env::var_os("CONDUIT_TEST_CONVERSATION_RESTORE").is_some();
                if status_test && std::env::var_os("CONDUIT_TEST_STATUS_NARROW").is_some() {
                    obj.set_default_size(360, 720);
                }
                let test_channel_id = if huddle_test { "CTEST" } else { "C_TEST" };
                obj.apply_workspace_lifecycle(WorkspaceLifecycleEvent::ConnectRequested);
                obj.apply_workspace_lifecycle(WorkspaceLifecycleEvent::Authenticated);
                obj.show_workspace(AuthInfo {
                    team: Some("Test Workspace".to_string()),
                    team_id: huddle_test.then(|| "TTEST".to_string()),
                    user: (huddle_test || status_test || message_edit_test)
                        .then(|| "Test User".to_string()),
                    user_id: (huddle_test || status_test || message_edit_test)
                        .then(|| "UTEST".to_string()),
                    ..AuthInfo::default()
                });
                if initial_sync_test || empty_new_message_test {
                    if empty_new_message_test {
                        let weak_window = obj.downgrade();
                        glib::idle_add_local_once(move || {
                            if let Some(window) = weak_window.upgrade() {
                                let _ = gtk::prelude::WidgetExt::activate_action(
                                    &window,
                                    "win.new-message",
                                    None,
                                );
                            }
                        });
                    }
                    return;
                }
                let mut test_conversations = vec![SlackConversation {
                    id: test_channel_id.to_string(),
                    name: Some("general".to_string()),
                    is_channel: Some(true),
                    ..SlackConversation::default()
                }];
                if conversation_restore_test {
                    test_conversations.push(SlackConversation {
                        id: "C_RESTORED".to_string(),
                        name: Some("restored".to_string()),
                        is_channel: Some(true),
                        ..SlackConversation::default()
                    });
                }
                let test_users = vec![
                    SlackUser {
                        id: Some("UADA".to_string()),
                        name: Some("ada".to_string()),
                        real_name: Some("Ada Lovelace".to_string()),
                        profile: Some(crate::models::SlackUserProfile {
                            display_name: Some("Ada Lovelace".to_string()),
                            real_name: Some("Ada Lovelace".to_string()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    SlackUser {
                        id: Some("UGRACE".to_string()),
                        name: Some("grace".to_string()),
                        real_name: Some("Grace Hopper".to_string()),
                        profile: Some(crate::models::SlackUserProfile {
                            display_name: Some("Grace Hopper".to_string()),
                            real_name: Some("Grace Hopper".to_string()),
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                ];
                if conversation_restore_test {
                    let bootstrap_patch = crate::workspace_pipeline::WorkspacePatch::new(
                        WorkspaceRevision::INITIAL.successor(),
                        vec![crate::workspace_pipeline::WorkspaceChange::BootstrapReset(
                            crate::workspace_pipeline::WorkspaceBootstrapData {
                                conversations: test_conversations,
                                users: test_users.clone(),
                                ..Default::default()
                            },
                        )],
                    )
                    .expect("test bootstrap patch should contain workspace data");
                    obj.apply_workspace_patch(&bootstrap_patch, 1);
                } else {
                    obj.populate_conversations(test_conversations);
                    obj.populate_user_names(
                        test_users
                            .iter()
                            .filter_map(|user| Some((user.id.clone()?, user.display_name()?)))
                            .collect(),
                    );
                }
                *self.workspace.user_directory.discovered_users.borrow_mut() = Arc::new(test_users);
                if status_test && std::env::var_os("CONDUIT_TEST_STATUS_PRESET").is_some() {
                    let emoji = if std::env::var_os("CONDUIT_TEST_STATUS_CUSTOM_PRESET").is_some() {
                        ":late_status_parrot:"
                    } else {
                        ":house:"
                    };
                    Arc::make_mut(&mut self.workspace.user_directory.user_statuses.borrow_mut())
                        .insert(
                            "UTEST".to_string(),
                            SlackUserStatus {
                                text: "Working remotely".to_string(),
                                emoji: emoji.to_string(),
                                expiration: 0,
                            },
                        );
                    obj.refresh_workspace_title_status();
                }
                obj.apply_workspace_lifecycle(WorkspaceLifecycleEvent::SyncCompleted);
                if let Some(channel_id) = std::env::var_os("CONDUIT_TEST_SELECT_CONVERSATION")
                    .and_then(|channel_id| channel_id.into_string().ok())
                {
                    let title = obj.conversation_title(&channel_id);
                    obj.select_conversation(&channel_id, &title);
                } else if obj.selected_channel_id().is_none() {
                    obj.select_conversation(test_channel_id, "#general");
                }
                if message_edit_test {
                    let mut messages = vec![
                        SlackMessage {
                            user: Some("UOTHER".to_string()),
                            text: Some("Newer message from someone else".to_string()),
                            ts: "3.0".to_string(),
                            ..SlackMessage::default()
                        },
                        SlackMessage {
                            user: Some("UTEST".to_string()),
                            text: Some("Last sent message".to_string()),
                            ts: "2.0".to_string(),
                            ..SlackMessage::default()
                        },
                        SlackMessage {
                            user: Some("UTEST".to_string()),
                            text: Some("Older sent message".to_string()),
                            ts: "1.0".to_string(),
                            ..SlackMessage::default()
                        },
                    ];
                    for message in &mut messages {
                        message.refresh_canonical_content();
                    }
                    obj.imp().workspace.view.borrow_mut().apply_history(
                        test_channel_id,
                        messages,
                        false,
                        None,
                        false,
                        true,
                    );
                    let messages = obj
                        .imp()
                        .workspace
                        .view
                        .borrow()
                        .channel_messages_shared(test_channel_id);
                    obj.populate_history(test_channel_id, messages);
                    if std::env::var_os("CONDUIT_TEST_THREAD_COMPOSER").is_some() {
                        let mut thread_messages = vec![
                            SlackMessage {
                                user: Some("UTEST".to_string()),
                                text: Some("Thread root message".to_string()),
                                ts: "1.0".to_string(),
                                ..SlackMessage::default()
                            },
                            SlackMessage {
                                user: Some("UOTHER".to_string()),
                                text: Some("Thread reply from someone else".to_string()),
                                ts: "1.2".to_string(),
                                thread_ts: Some("1.0".to_string()),
                                ..SlackMessage::default()
                            },
                            SlackMessage {
                                user: Some("UTEST".to_string()),
                                text: Some("Last sent thread reply".to_string()),
                                ts: "1.1".to_string(),
                                thread_ts: Some("1.0".to_string()),
                                ..SlackMessage::default()
                            },
                        ];
                        for message in &mut thread_messages {
                            message.refresh_canonical_content();
                        }
                        let thread_messages = thread_messages
                            .into_iter()
                            .map(std::sync::Arc::new)
                            .collect::<Vec<_>>();
                        obj.imp()
                            .workspace
                            .view
                            .borrow_mut()
                            .open_thread(test_channel_id, "1.0");
                        obj.imp().workspace.view.borrow_mut().apply_thread(
                            test_channel_id,
                            "1.0",
                            thread_messages.iter().map(|m| (**m).clone()).collect(),
                            false,
                            None,
                            true,
                        );
                        obj.populate_thread(
                            test_channel_id,
                            "1.0",
                            Arc::new(thread_messages),
                            TimelineScrollBehavior::Preserve,
                        );
                    }
                }
                if huddle_test {
                    let huddle = crate::huddles::model::ActiveHuddle {
                        team_id: "TTEST".to_string(),
                        channel_id: test_channel_id.to_string(),
                        call_id: "RTEST".to_string(),
                        name: Some("Test huddle".to_string()),
                        participant_ids: vec!["UTEST".to_string()],
                        started_at: None,
                        huddle_link: None,
                    };
                    obj.handle_huddle_event(HuddleEvent::Snapshot(Box::new(HuddleSnapshot {
                        phase: HuddlePhase::Discovered,
                        huddle: Some(huddle),
                        participants: vec![crate::huddles::state::HuddleParticipant::from_user_id(
                            "UTEST".to_string(),
                        )],
                        ..Default::default()
                    })));
                }
                if std::env::var_os("CONDUIT_TEST_THREAD_COMPOSER").is_some() {
                    obj.imp().thread_split.set_show_sidebar(true);
                }
                if std::env::var_os("CONDUIT_TEST_COMPOSER_HYDRATION").is_some() {
                    let target = if std::env::var_os("CONDUIT_TEST_THREAD_COMPOSER").is_some() {
                        ComposerTarget::Thread
                    } else {
                        ComposerTarget::Message
                    };
                    Arc::make_mut(&mut obj.imp().workspace.user_directory.user_names.borrow_mut())
                        .remove("UGRACE");
                    obj.set_composer_canonical_text(target, "Draft <@UGRACE>");
                    obj.populate_user_names(HashMap::from([(
                        "UGRACE".to_string(),
                        "Grace Hopper".to_string(),
                    )]));
                }
                if status_test {
                    let weak_window = obj.downgrade();
                    glib::idle_add_local_once(move || {
                        if let Some(window) = weak_window.upgrade() {
                            let _ = gtk::prelude::WidgetExt::activate_action(
                                &window,
                                "win.change-status",
                                None,
                            );
                        }
                    });
                    if std::env::var_os("CONDUIT_TEST_STATUS_LATE_EMOJI").is_some() {
                        let weak_window = obj.downgrade();
                        glib::timeout_add_local_once(Duration::from_millis(100), move || {
                            if let Some(window) = weak_window.upgrade() {
                                let url = "https://emoji.example/late-status-parrot.gif";
                                seed_test_status_emoji_cache(url);
                                window.replace_custom_emojis(HashMap::from([(
                                    "late_status_parrot".to_string(),
                                    url.to_string(),
                                )]));
                            }
                        });
                    }
                }
            } else if !cfg!(test) {
                obj.show_loading("Checking secure storage");
                obj.send_session_command(RuntimeCommand::LoadStoredToken);
            }
        }

        fn dispose(&self) {
            if let Some(provider) = self.composer_format_css_provider.borrow_mut().take() {
                gtk::style_context_remove_provider_for_display(&self.obj().display(), &provider);
            }
            if let Some(provider) = self.workspace_theme_css_provider.borrow_mut().take() {
                gtk::style_context_remove_provider_for_display(&self.obj().display(), &provider);
            }
            if let Some((settings, handler)) =
                self.message_font_settings_handler.borrow_mut().take()
            {
                settings.disconnect(handler);
            }

            // These popovers are manually parented to GtkTextView so they can
            // point at the composer caret. Detach them before the template
            // children are disposed; GtkTextView cannot remove unregistered
            // direct children itself and otherwise loops while warning.
            for completion in [
                &self.message_composer_completion,
                &self.thread_composer_completion,
            ] {
                if let Some(completion) = completion.borrow_mut().take() {
                    completion.popover.popdown();
                    if completion.popover.parent().is_some() {
                        completion.popover.unparent();
                    }
                }
            }
            for toolbar in [
                &self.message_composer_toolbar,
                &self.thread_composer_toolbar,
            ] {
                toolbar.borrow_mut().take();
            }
            let status_dialog = self.status_dialog.borrow_mut().take();
            if let Some(state) = status_dialog {
                state.dialog.force_close();
            }
            self.runtime.borrow_mut().take();
            #[cfg(test)]
            {
                self.test_runtime.borrow_mut().take();
            }
        }
    }

    impl WidgetImpl for ConduitWindow {}
    impl WindowImpl for ConduitWindow {}
    impl ApplicationWindowImpl for ConduitWindow {}
    impl AdwApplicationWindowImpl for ConduitWindow {}
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerTarget {
    Message,
    Thread,
}

fn hex_to_rgba(hex: &str, alpha: f32) -> Option<String> {
    let hex = hex.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some(format!("rgba({r}, {g}, {b}, {alpha:.2})"))
}

fn save_cached_theme_file(theme: &crate::slack::SidebarTheme) {
    if cfg!(test) {
        return;
    }
    let path = crate::config::state_cache_dir().join("cached_theme.json");
    if let Ok(json) = serde_json::to_string(theme) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, json);
    }
}

fn load_cached_theme_file() -> Option<crate::slack::SidebarTheme> {
    if cfg!(test) {
        return None;
    }
    let path = crate::config::state_cache_dir().join("cached_theme.json");
    let content = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn workspace_theme_css(theme: &crate::slack::SidebarTheme) -> String {
    let top_nav_bg = theme.top_nav_bg.as_deref().unwrap_or(&theme.column_bg);
    let top_nav_text = theme.top_nav_text.as_deref().unwrap_or(&theme.text_color);
    let mention_badge = theme.mention_badge.as_deref().unwrap_or("#e01e5a");
    let active_item = &theme.active_item;
    let pill_bg = hex_to_rgba(&theme.active_item, 0.15).unwrap_or_else(|| "#D6ECFF".to_string());

    format!(
        "window {{\n\
             --headerbar-bg-color: {top_nav_bg};\n\
             --headerbar-backdrop-color: {top_nav_bg};\n\
             --headerbar-fg-color: {top_nav_text};\n\
             --headerbar-shade-color: transparent;\n\
         }}\n\
         toolbarview > .top-bar,\n\
         toolbarview > .top-bar:backdrop {{\n\
             background-color: var(--headerbar-bg-color);\n\
             color: var(--headerbar-fg-color);\n\
         }}\n\
         .conduit-themed-sidebar {{\n\
             background-color: {};\n\
             color: {};\n\
         }}\n\
         .conduit-themed-sidebar row {{ color: {}; }}\n\
         .conduit-themed-sidebar row:hover,\n\
         .conduit-themed-sidebar row:selected {{ background-color: {}; }}\n\
         .conduit-themed-sidebar .sidebar-row-content.active-conversation,\n\
         .conduit-themed-sidebar row:selected .sidebar-row-content.active-conversation {{\n\
             background-color: {}; color: {}; border-radius: 9px;\n\
         }}\n\
         .conduit-themed-sidebar .sidebar-row-content.active-conversation label {{ color: {}; }}\n\
         .conduit-themed-sidebar .sidebar-row-content.active-conversation popover label {{ color: inherit; }}\n\
         .conduit-themed-sidebar .sidebar-row-content.active-conversation popover button.destructive-action label {{ color: @destructive_color; }}\n\
         .mention-badge-pill {{ background-color: {mention_badge}; }}\n\
         .conduit-themed-sidebar row label.mention-badge-pill,\n\
         .conduit-themed-sidebar row:selected label.mention-badge-pill,\n\
         .conduit-themed-sidebar .sidebar-row-content.active-conversation label.mention-badge-pill {{ color: #ffffff; }}\n\
         .unread-separator-line {{ background-color: {}; }}\n\
         .unread-separator-label {{ color: {}; }}\n\
         .thread-reply-pill {{ background-color: {pill_bg}; color: {}; }}\n\
         .reaction-pill-active {{ background-color: {pill_bg}; color: {}; }}\n\
         .presence-active {{ background-color: {}; color: {}; }}\n\
         .conduit-themed-sidebar switch:checked {{ background-color: {active_item}; }}\n",
        theme.column_bg,
        theme.text_color,
        theme.text_color,
        theme.menu_bg_hover,
        theme.active_item,
        theme.active_item_text,
        theme.active_item_text,
        theme.active_item,
        theme.active_item,
        theme.active_item,
        theme.active_item,
        theme.active_presence,
        theme.active_presence,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComposerAttachmentPreviewKind {
    Image,
    Video,
    File,
}

fn composer_attachment_preview_kind(path: &Path) -> ComposerAttachmentPreviewKind {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("apng" | "avif" | "bmp" | "gif" | "heic" | "jpeg" | "jpg" | "png" | "webp") => {
            ComposerAttachmentPreviewKind::Image
        }
        Some("avi" | "m4v" | "mkv" | "mov" | "mp4" | "mpeg" | "mpg" | "webm") => {
            ComposerAttachmentPreviewKind::Video
        }
        _ => ComposerAttachmentPreviewKind::File,
    }
}

/// [`composer_attachment_preview_kind`], except that an image `within_budget`
/// rejects (unreadable, or declaring too many pixels) previews as a plain
/// file: gdk-pixbuf's glycin loaders abort the process on a large enough
/// canvas.
fn composer_attachment_preview(
    path: &Path,
    within_budget: impl FnOnce(&Path) -> bool,
) -> ComposerAttachmentPreviewKind {
    match composer_attachment_preview_kind(path) {
        ComposerAttachmentPreviewKind::Image if !within_budget(path) => {
            ComposerAttachmentPreviewKind::File
        }
        kind => kind,
    }
}

/// The preview of an image attachment. A worker decodes it once the picture
/// is mapped, behind a placeholder of the size the header declares.
fn composer_image_preview(path: &Path) -> gtk::Picture {
    let picture = decode::deferred_texture_picture(path);
    picture.set_can_shrink(true);
    picture.set_content_fit(gtk::ContentFit::Cover);
    picture.set_size_request(72, 54);
    picture
}

const COMPOSER_BOLD_TAG: &str = "composer-bold";
const COMPOSER_ITALIC_TAG: &str = "composer-italic";
const COMPOSER_UNDERLINE_TAG: &str = "composer-underline";
const COMPOSER_STRIKE_TAG: &str = "composer-strike";
const COMPOSER_CODE_TAG: &str = "composer-code";

/// Family part of a Pango font description string such as "Monospace 10"
/// or "JetBrains Mono Bold 11" (style and size words are dropped).
fn font_family_from_description(description: &str) -> Option<String> {
    gtk::pango::FontDescription::from_string(description)
        .family()
        .map(|family| family.to_string())
        .filter(|family| !family.is_empty())
}

/// The desktop's monospace family (GNOME "Monospace Font" setting).
fn system_monospace_family() -> String {
    font_family_from_description(&adw::StyleManager::default().monospace_font_name())
        .unwrap_or_else(|| "monospace".to_string())
}
const COMPOSER_BULLETED_LIST_TAG: &str = "composer-bulleted-list";
const COMPOSER_NUMBERED_LIST_TAG: &str = "composer-numbered-list";
const COMPOSER_QUOTE_TAG: &str = "composer-quote";
const COMPOSER_PREFORMATTED_TAG: &str = "composer-preformatted";
const COMPOSER_MIN_CONTENT_HEIGHT: i32 = 34;
/// Cap used until the hosting pane has been allocated.
const COMPOSER_FALLBACK_MAX_HEIGHT: i32 = 132;
const COMPOSER_FORMAT_CONTROL_SIZE: i32 = 34;
const COMPOSER_FORMAT_CONTROL_SPACING: i32 = 2;
const COMPOSER_FORMAT_CONTROL_CSS: &str = r#"
button.composer-format-control,
menubutton.composer-format-control,
menubutton.composer-format-control > button {
  min-width: 0;
  min-height: 0;
  padding: 0;
}
.composer-card {
  background-color: @view_bg_color;
  border: 1px solid color-mix(in srgb, currentColor 20%, transparent);
  border-radius: 8px;
  padding: 6px 6px 4px 6px;
}
.composer-card:focus-within {
  border-color: @accent_color;
}
.composer-card scrolledwindow,
.composer-card textview,
.composer-card textview > text {
  background: transparent;
  color: inherit;
}
.composer-card button.composer-action {
  min-width: 28px;
  min-height: 28px;
  padding: 0 6px;
}
.composer-card button.composer-send {
  min-width: 28px;
  min-height: 28px;
  padding: 0 6px;
  background: transparent;
  color: color-mix(in srgb, currentColor 40%, transparent);
}
.composer-card button.composer-send.composer-send-ready {
  background-color: @accent_bg_color;
  color: @accent_fg_color;
}
.composer-card button.composer-send.message-edit-action {
  background-color: @success_bg_color;
  color: @success_fg_color;
}
.composer-card progressbar.composer-progress {
  margin-top: 4px;
}
.composer-card progressbar.composer-progress trough,
.composer-card progressbar.composer-progress progress {
  min-height: 3px;
}
button.message-edit-action {
  background-color: @success_bg_color;
  color: @success_fg_color;
}
listview.navigation-sidebar row.activatable:hover {
  background-color: color-mix(in srgb, currentColor 5%, transparent);
}
listview.navigation-sidebar row:selected {
  background-color: color-mix(in srgb, currentColor 12%, transparent);
}
listview.navigation-sidebar row:selected .sidebar-row-content.active-conversation {
  background-color: transparent;
}
listview.navigation-sidebar row:not(:selected) .sidebar-row-content.active-conversation {
  background-color: color-mix(in srgb, currentColor 12%, transparent);
  border-radius: 9px;
}
listview.conduit-sidebar-list > row {
  padding: 0;
}
listview.conduit-sidebar-list .sidebar-row-content {
  padding: 1px 14px;
  border-radius: 9px;
}
listview.navigation-sidebar label.status-emoji {
  line-height: 1;
}
label.mention-badge-pill {
  background-color: #CD2553;
  color: #ffffff;
  border-radius: 9999px;
  padding: 0 7px;
  min-width: 10px;
  font-weight: bold;
  font-size: 0.8em;
}
.conduit-navigation-rail {
  background-color: var(--headerbar-bg-color);
  color: var(--headerbar-fg-color);
  padding: 12px 6px;
}
.conduit-navigation-rail avatar.workspace-icon {
  border-radius: 10px;
}
.conduit-navigation-rail toggle-group {
  background: none;
  box-shadow: none;
}
.conduit-navigation-rail toggle-group > toggle {
  background: none;
  box-shadow: none;
  color: inherit;
  min-width: 52px;
  padding: 0;
  margin: 10px 0;
}
.conduit-navigation-rail toggle-group > separator {
  opacity: 0;
}
.conduit-navigation-rail image.navigation-rail-icon {
  padding: 6px 10px;
  border-radius: 10px;
}
.conduit-navigation-rail toggle-group > toggle:hover image.navigation-rail-icon {
  background-color: color-mix(in srgb, currentColor 12%, transparent);
}
.conduit-navigation-rail toggle-group > toggle:checked image.navigation-rail-icon {
  background-color: color-mix(in srgb, currentColor 22%, transparent);
}
.conduit-navigation-rail label.navigation-rail-badge {
  margin-top: -4px;
  margin-right: -4px;
}
"#;
const MAX_COMPOSER_ATTACHMENTS: usize = 10;
/// Typing pause before an open search refines its results.
const SEARCH_REFINE_DELAY_MS: u32 = 500;

fn composer_format_toolbar_width(control_count: usize) -> i32 {
    let control_count = i32::try_from(control_count).expect("composer control count fits i32");
    if control_count == 0 {
        return 0;
    }
    control_count * COMPOSER_FORMAT_CONTROL_SIZE
        + (control_count - 1) * COMPOSER_FORMAT_CONTROL_SPACING
}

use crate::asset_server::*;

static SIDEBAR_RENDER_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn log_performance(started: Instant, message: impl FnOnce(f64) -> String) {
    if crate::debug::enabled() {
        crate::debug::log(
            "performance",
            &message(started.elapsed().as_secs_f64() * 1_000.0),
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConversationPanePasteFocus {
    MainPane,
    ThreadPane,
    Composer,
    TextInput,
    Outside,
}

fn conversation_pane_image_paste_target(
    focus: ConversationPanePasteFocus,
    clipboard_has_image: bool,
    key: gtk::gdk::Key,
    state: gtk::gdk::ModifierType,
) -> Option<ComposerTarget> {
    if !clipboard_has_image || !is_unmodified_paste_accelerator(key, state) {
        return None;
    }
    match focus {
        ConversationPanePasteFocus::MainPane => Some(ComposerTarget::Message),
        ConversationPanePasteFocus::ThreadPane => Some(ComposerTarget::Thread),
        ConversationPanePasteFocus::Composer
        | ConversationPanePasteFocus::TextInput
        | ConversationPanePasteFocus::Outside => None,
    }
}

fn is_unmodified_paste_accelerator(key: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> bool {
    matches!(key, gtk::gdk::Key::v | gtk::gdk::Key::V)
        && state.contains(gtk::gdk::ModifierType::CONTROL_MASK)
        && !state.intersects(
            gtk::gdk::ModifierType::SHIFT_MASK
                | gtk::gdk::ModifierType::ALT_MASK
                | gtk::gdk::ModifierType::SUPER_MASK
                | gtk::gdk::ModifierType::META_MASK,
        )
}

const COMPOSER_TARGETS: [ComposerTarget; 2] = [ComposerTarget::Message, ComposerTarget::Thread];
const UI_EVENT_BATCH_LIMIT: usize = 8;
const MAX_PENDING_SLACK_URIS: usize = 16;
const MAX_PENDING_MESSAGE_NOTIFICATIONS: usize = 128;

#[derive(Debug, Clone)]
enum ComposerCompletionToken {
    Command,
    Emoji(EmojiToken),
    Mention(MentionToken),
    Channel(ChannelToken),
}

#[derive(Debug, Clone, PartialEq)]
enum ComposerCompletionEntry {
    Command(String),
    Emoji(EmojiEntry),
    Mention(MentionCandidate),
    Channel(ChannelCandidate),
}

#[derive(Debug)]
struct ComposerCompletion {
    popover: gtk::Popover,
    list: gtk::ListBox,
    entries: Vec<ComposerCompletionEntry>,
    token: Option<ComposerCompletionToken>,
    /// The matches of the last search, so a query that extends them filters
    /// those instead of the whole index.
    matches: Option<CompletionMatches>,
}

/// Candidate indexes for `@`, `#` and `:` completion, built on first use and
/// rebuilt when the stamps of their source data differ (see
/// [`mention_index_key`]), so no change path has to invalidate them.
#[derive(Debug, Default)]
struct CompletionIndexes {
    mentions: CompletionCache<MentionCompletionIndex>,
    channels: CompletionCache<ChannelCompletionIndex>,
    emoji: CompletionCache<EmojiCompletionIndex>,
}

/// Stamps of everything `@` candidates are built from: the known users, the
/// discovered users and the user groups.
fn mention_index_key(workspace: &WorkspaceSessionState) -> [u64; 3] {
    [
        workspace.users.stamp(),
        workspace.user_directory.discovered_users.stamp(),
        workspace.user_directory.user_groups.stamp(),
    ]
}

/// Stamps of everything `#` candidates are built from: the discovered
/// channels and the conversation catalog.
fn channel_index_key(
    discovered_channels: &StampedCell<Arc<Vec<SlackConversation>>>,
    workspace: &WorkspaceSessionState,
) -> [u64; 2] {
    [
        discovered_channels.stamp(),
        workspace.conversations.borrow().content_stamp(),
    ]
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
enum ComposerFormatAction {
    Bold,
    Italic,
    Underline,
    Strike,
    InlineCode,
    BulletedList,
    NumberedList,
    Quote,
    CodeBlock,
}

#[derive(Debug, Clone, Copy)]
struct ComposerFormatControl {
    action: ComposerFormatAction,
    label: &'static str,
    accessible_name: &'static str,
}

fn composer_format_controls() -> &'static [ComposerFormatControl] {
    &[
        ComposerFormatControl {
            action: ComposerFormatAction::Bold,
            label: "B",
            accessible_name: "Bold",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::Italic,
            label: "I",
            accessible_name: "Italic",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::Underline,
            label: "U",
            accessible_name: "Underline",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::Strike,
            label: "S",
            accessible_name: "Strikethrough",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::InlineCode,
            label: "`",
            accessible_name: "Inline code",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::BulletedList,
            label: "•",
            accessible_name: "Bulleted list",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::NumberedList,
            label: "1.",
            accessible_name: "Numbered list",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::Quote,
            label: "❝",
            accessible_name: "Quote",
        },
        ComposerFormatControl {
            action: ComposerFormatAction::CodeBlock,
            label: "```",
            accessible_name: "Code block",
        },
    ]
}

fn configure_composer_format_control<T>(button: &T)
where
    T: IsA<gtk::Button> + IsA<gtk::Widget>,
{
    button.add_css_class("composer-format-control");
    button.set_can_shrink(true);
    button.set_hexpand(false);
    button.set_size_request(COMPOSER_FORMAT_CONTROL_SIZE, COMPOSER_FORMAT_CONTROL_SIZE);
}

fn configure_composer_format_menu_control(button: &gtk::MenuButton) {
    button.add_css_class("composer-format-control");
    button.set_can_shrink(true);
    button.set_hexpand(false);
    button.set_size_request(COMPOSER_FORMAT_CONTROL_SIZE, COMPOSER_FORMAT_CONTROL_SIZE);
}

#[derive(Debug, Clone)]
struct ComposerToolbar {
    buttons: HashMap<ComposerFormatAction, gtk::ToggleButton>,
    updating: Rc<Cell<bool>>,
}

fn composer_emoji_preview(entry: &EmojiEntry) -> gtk::Widget {
    match &entry.value {
        EmojiValue::Unicode(value) => {
            let preview = gtk::Label::new(Some(value));
            preview.add_css_class("title-3");
            preview.upcast()
        }
        EmojiValue::CustomImage(url) => {
            // Only cached downloads, never the raw URL: the emoji loader caps
            // the fetch size and the picture loader the decoded pixel count.
            let slot = adw::Bin::new();
            slot.set_size_request(24, 24);
            slot.update_property(&[gtk::accessible::Property::Label(&entry.label)]);
            let show = |slot: &adw::Bin, path: &Path| {
                slot.set_child(Some(
                    &crate::timeline_message_widget::load_animated_or_static_picture(
                        path,
                        24,
                        24,
                        gtk::ContentFit::Contain,
                    ),
                ));
            };
            if let Some(path) = crate::emoji_picker_window::resolve_custom_emoji_cached_file(url) {
                show(&slot, &path);
            } else {
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
                crate::emoji_picker_window::request_custom_emoji_file(url, move |path| {
                    let _ = tx.send(path);
                });
                let weak_slot = slot.downgrade();
                glib::spawn_future_local(async move {
                    let Some(path) = rx.recv().await else {
                        return;
                    };
                    if let Some(slot) = weak_slot.upgrade() {
                        show(&slot, &path);
                    }
                });
            }
            slot.upcast()
        }
    }
}

fn composer_mention_kind(candidate: &MentionCandidate) -> &'static str {
    if MentionTarget::classify(&candidate.user_id).is_person() {
        "Person"
    } else {
        "Group"
    }
}

fn composer_person_detail(candidate: &MentionCandidate) -> Option<String> {
    let mut details = Vec::new();
    if let Some(full_name) = candidate
        .full_name
        .as_deref()
        .filter(|name| !name.eq_ignore_ascii_case(&candidate.display_name))
    {
        details.push(full_name.to_string());
    }
    if let Some(username) = candidate
        .username
        .as_deref()
        .filter(|name| !name.eq_ignore_ascii_case(&candidate.display_name))
    {
        details.push(format!("@{username}"));
    }
    (!details.is_empty()).then(|| details.join("  "))
}

fn composer_completion_row(entry: &ComposerCompletionEntry) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(8);
    content.set_margin_end(8);

    match entry {
        ComposerCompletionEntry::Command(name) => {
            let label = gtk::Label::new(Some(name));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            content.append(&label);
            row.update_property(&[gtk::accessible::Property::Label(name)]);
        }
        ComposerCompletionEntry::Emoji(entry) => {
            let preview = composer_emoji_preview(entry);
            let label = gtk::Label::new(Some(&format!(":{}:  {}", entry.name, entry.label)));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            content.append(&preview);
            content.append(&label);
            row.update_property(&[gtk::accessible::Property::Label(
                &emoji_picker_accessible_label(entry),
            )]);
        }
        ComposerCompletionEntry::Mention(candidate) => {
            let kind = composer_mention_kind(candidate);
            let icon_name = if kind == "Person" {
                "avatar-default-symbolic"
            } else {
                "system-users-symbolic"
            };
            let preview = gtk::Image::from_icon_name(icon_name);
            preview.set_pixel_size(24);

            let labels = gtk::Box::new(gtk::Orientation::Vertical, 1);
            labels.set_hexpand(true);
            let primary = gtk::Label::new(Some(&format!("@{}", candidate.display_name)));
            primary.set_xalign(0.0);
            labels.append(&primary);
            let detail = composer_person_detail(candidate);
            if let Some(detail) = detail.as_deref() {
                let secondary = gtk::Label::new(Some(detail));
                secondary.add_css_class("dim-label");
                secondary.set_xalign(0.0);
                labels.append(&secondary);
            }

            content.append(&preview);
            content.append(&labels);
            let accessible = detail.map_or_else(
                || format!("{kind}: {}", candidate.display_name),
                |detail| {
                    format!(
                        "{kind}: {}, {}",
                        candidate.display_name,
                        detail.replace("  ", ", ")
                    )
                },
            );
            row.update_property(&[gtk::accessible::Property::Label(&accessible)]);
        }
        ComposerCompletionEntry::Channel(candidate) => {
            let icon_name = if candidate.is_private {
                "channel-secure-symbolic"
            } else {
                "channel-public-symbolic"
            };
            let preview = gtk::Image::from_icon_name(icon_name);
            preview.set_pixel_size(24);

            let label = gtk::Label::new(Some(&format!("#{}", candidate.title)));
            label.set_xalign(0.0);
            label.set_hexpand(true);

            content.append(&preview);
            content.append(&label);
            let kind = if candidate.is_private {
                "Private channel"
            } else {
                "Channel"
            };
            row.update_property(&[gtk::accessible::Property::Label(&format!(
                "{kind}: {}",
                candidate.title
            ))]);
        }
    }

    row.set_child(Some(&content));
    row
}

fn composer_completion_description(
    entry: &ComposerCompletionEntry,
    index: usize,
    total: usize,
) -> String {
    let position = format!("{} of {}", index + 1, total);
    match entry {
        ComposerCompletionEntry::Command(name) => format!("Command suggestion {position}: {name}"),
        ComposerCompletionEntry::Emoji(entry) => {
            format!(
                "Emoji suggestion {position}: :{}:, {}",
                entry.name, entry.label
            )
        }
        ComposerCompletionEntry::Mention(candidate) => {
            let detail = composer_person_detail(candidate)
                .map(|detail| format!(", {}", detail.replace("  ", ", ")))
                .unwrap_or_default();
            format!(
                "{} suggestion {position}: {}{detail}",
                composer_mention_kind(candidate),
                candidate.display_name
            )
        }
        ComposerCompletionEntry::Channel(candidate) => {
            let kind = if candidate.is_private {
                "Private channel"
            } else {
                "Channel"
            };
            format!("{kind} suggestion {position}: {}", candidate.title)
        }
    }
}

glib::wrapper! {
    pub struct ConduitWindow(ObjectSubclass<imp::ConduitWindow>)
        @extends gtk::Widget, gtk::Window, gtk::ApplicationWindow, adw::ApplicationWindow,
        @implements gio::ActionGroup, gio::ActionMap;
}

use crate::picker_views::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MediaKind {
    Image,
    Video,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MediaGalleryItem {
    pub(crate) url: String,
    pub(crate) name: String,
    pub(crate) kind: MediaKind,
}

#[derive(Debug)]
struct MediaViewer {
    surface_stack: gtk::Stack,
    /// Toolbar and content: a page of `surface_stack`, or the child of
    /// `popout` while the viewer is popped out.
    root: gtk::Box,
    /// The viewer's own window while it is popped out.
    popout: Option<gtk::Window>,
    close_button: gtk::Button,
    popout_button: gtk::Button,
    /// Save results, over the content so they follow it into the popout.
    toasts: adw::ToastOverlay,
    /// Where media was saved since the viewer opened, by media URL.
    saved_files: HashMap<String, gio::File>,
    content_stack: gtk::Stack,
    image_scroller: gtk::ScrolledWindow,
    image: ViewerImage,
    title: gtk::Label,
    zoom_label: gtk::Label,
    zoom_out_button: gtk::Button,
    zoom_in_button: gtk::Button,
    zoom_reset_button: gtk::Button,
    previous_button: gtk::Button,
    next_button: gtk::Button,
    gallery: Vec<MediaGalleryItem>,
    index: usize,
    zoom: f64,
    loaded_path: Option<PathBuf>,
}

/// The image the media viewer shows. A worker decodes it, and a result lands
/// only while it is still the one asked for: closing the viewer or moving to
/// another item makes it stale.
#[derive(Debug, Clone)]
struct ViewerImage {
    picture: gtk::Picture,
    texture: Rc<RefCell<Option<gtk::gdk::Texture>>>,
    ticket: decode::DecodeTicket,
}

impl ViewerImage {
    fn new() -> Self {
        let picture = gtk::Picture::new();
        picture.set_halign(gtk::Align::Center);
        picture.set_valign(gtk::Align::Center);
        picture.set_content_fit(gtk::ContentFit::Contain);
        Self {
            picture,
            texture: Rc::default(),
            ticket: decode::DecodeTicket::default(),
        }
    }

    /// Drops the image shown, and whatever is still decoding for it.
    fn clear(&self) {
        self.ticket.invalidate();
        self.texture.take();
        self.picture.set_paintable(None::<&gtk::gdk::Paintable>);
    }

    /// Decodes the image at `path` off the GTK thread and keeps it. `done`
    /// runs once on the GTK thread with how that went, unless the image was
    /// cleared or another one asked for first. The worker judges the decode
    /// budget on the bytes it reads.
    fn load(&self, path: &Path, done: impl Fn(Result<(), String>) + 'static) {
        self.clear();
        let done = Rc::new(done);
        let show = {
            let image = self.clone();
            let done = done.clone();
            Rc::new(move |texture: &gtk::gdk::Texture| {
                image.texture.replace(Some(texture.clone()));
                done(Ok(()));
            })
        };
        let on_decoded = show.clone();
        let on_failed = done.clone();
        let requested = decode::request_texture_notifying(
            path,
            decode::TextureSpec::Full,
            &self.ticket,
            move |texture| on_decoded(texture),
            Some(Box::new(move |error| {
                let (decode::DecodeError::Permanent(message)
                | decode::DecodeError::Transient(message)) = error;
                on_failed(Err(message.clone()));
            })),
        );
        match requested {
            decode::Requested::Ready(texture) => show(&texture),
            decode::Requested::Failed => done(Err("it cannot be decoded".to_string())),
            decode::Requested::Pending => {}
        }
    }

    /// Size of the image as decoded, `(0, 0)` while there is none.
    fn natural_size(&self) -> (i32, i32) {
        self.texture
            .borrow()
            .as_ref()
            .map_or((0, 0), |texture| (texture.width(), texture.height()))
    }

    /// Lays the image out at exactly `size`. The fitted paintable lets the
    /// picture get smaller than its texture; the size request lets it get
    /// larger, and keeps the scroller from squeezing it into the viewport.
    fn set_display_size(&self, size: (i32, i32)) {
        let texture = self.texture.borrow();
        let Some(texture) = texture.as_ref() else {
            return;
        };
        let fitted = decode::DeferredPaintable::fitted(
            texture.upcast_ref::<gtk::gdk::Paintable>(),
            size.0.max(size.1),
        );
        self.picture.set_paintable(Some(&fitted));
        self.picture.set_size_request(size.0, size.1);
    }
}

pub(crate) fn sidebar_section_accessible_label(title: &str, collapsed: bool) -> String {
    format!(
        "{} {title}",
        if collapsed {
            gettext("Expand")
        } else {
            gettext("Collapse")
        }
    )
}

fn sidebar_list_store() -> gio::ListStore {
    gio::ListStore::new::<glib::BoxedAnyObject>()
}

fn boxed_sidebar_item(item: &KeyedSidebarItem) -> glib::BoxedAnyObject {
    glib::BoxedAnyObject::new(item.clone())
}

fn apply_sidebar_store_operations(
    store: &gio::ListStore,
    items: &[KeyedSidebarItem],
    operations: &[SidebarProjectionOperation],
) {
    crate::debug::pipeline_counters().record_sidebar_operations(operations.len());
    for operation in operations {
        match *operation {
            SidebarProjectionOperation::Reset => {
                let additions = items.iter().map(boxed_sidebar_item).collect::<Vec<_>>();
                store.splice(0, store.n_items(), &additions);
            }
            SidebarProjectionOperation::Splice {
                position,
                removed,
                inserted,
            } => {
                let additions = items[position..position + inserted]
                    .iter()
                    .map(boxed_sidebar_item)
                    .collect::<Vec<_>>();
                store.splice(position as u32, removed as u32, &additions);
            }
            SidebarProjectionOperation::Update { position } => {
                let replacement = boxed_sidebar_item(&items[position]);
                store.splice(position as u32, 1, &[replacement]);
            }
        }
    }
}

fn sidebar_selected_position(items: &[KeyedSidebarItem]) -> u32 {
    items
        .iter()
        .position(|item| {
            matches!(
                &item.model,
                SidebarItemModel::Conversation(model) if model.selected
            )
        })
        .and_then(|position| u32::try_from(position).ok())
        .unwrap_or(gtk::INVALID_LIST_POSITION)
}

fn sidebar_row_has_stable_incremental_membership(row: &SidebarRowModel) -> bool {
    // Group DMs enter and leave the list as their latest message ages, so
    // only a selected or starred one is stable.
    match row.kind {
        ConversationKind::GroupDirectMessage => row.selected || row.starred,
        ConversationKind::DirectMessage => row.selected || row.in_priority(),
        _ => true,
    }
}

fn toggle_sidebar_section_state(
    collapsed_sections: &mut HashSet<SidebarSectionKind>,
    section: SidebarSectionKind,
) {
    if !collapsed_sections.insert(section) {
        collapsed_sections.remove(&section);
    }
}

fn valid_channel_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty()
        && name.len() <= 80
        && name.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, '-' | '_')
        })
}

fn media_gallery_items(messages: &[Arc<SlackMessage>]) -> Vec<MediaGalleryItem> {
    file_media_gallery_items(messages.iter().flat_map(|message| message.display_files()))
}

fn file_media_gallery_items<'a>(
    files: impl IntoIterator<Item = &'a SlackFile>,
) -> Vec<MediaGalleryItem> {
    files
        .into_iter()
        .filter_map(|file| {
            let kind = match file.supported_media_kind()? {
                "image" => MediaKind::Image,
                "video" => MediaKind::Video,
                _ => return None,
            };
            Some(MediaGalleryItem {
                url: file.media_url()?.to_string(),
                name: file.display_title().to_string(),
                kind,
            })
        })
        .collect()
}

fn apply_media_zoom(viewer: &MediaViewer) {
    viewer
        .zoom_label
        .set_label(&format!("{:.0}%", viewer.zoom * 100.0));
    let viewport_width = viewer.image_scroller.width().max(1);
    let viewport_height = viewer.image_scroller.height().max(1);
    let size = media_zoom_size(
        viewer.image.natural_size(),
        (viewport_width, viewport_height),
        viewer.zoom,
    );
    viewer.image.set_display_size(size);
    keep_scroll_centre(&viewer.image_scroller.hadjustment(), size.0);
    keep_scroll_centre(&viewer.image_scroller.vadjustment(), size.1);
}

/// Gives `adjustment` the range of content `length` long, with the content
/// at the centre of the viewport staying there. The viewport sets the same
/// range when it next lays out, and keeps the value.
fn keep_scroll_centre(adjustment: &gtk::Adjustment, length: i32) {
    let page = adjustment.page_size();
    let old_upper = adjustment.upper();
    let centre = if old_upper > 0.0 {
        (adjustment.value() + page / 2.0) / old_upper
    } else {
        0.5
    };
    let upper = f64::from(length).max(page);
    adjustment.configure(
        centre * upper - page / 2.0,
        0.0,
        upper,
        adjustment.step_increment(),
        adjustment.page_increment(),
        page,
    );
}

fn media_zoom_size(natural: (i32, i32), viewport: (i32, i32), zoom: f64) -> (i32, i32) {
    let natural_width = natural.0.max(1) as f64;
    let natural_height = natural.1.max(1) as f64;
    let fit_scale = (viewport.0.max(1) as f64 / natural_width)
        .min(viewport.1.max(1) as f64 / natural_height)
        .min(1.0);
    (
        (natural_width * fit_scale * zoom).round().max(1.0) as i32,
        (natural_height * fit_scale * zoom).round().max(1.0) as i32,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceNavigationSelection {
    Messages,
    Activity,
    Threads,
    Files,
    Saved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MainNavigationTarget {
    Conversation(String),
    Threads,
    Search,
    Files,
    Saved,
}

const MAX_NAVIGATION_HISTORY: usize = 100;

/// Browser-style visit history: `back` holds earlier visits (newest last),
/// `forward` the visits undone by going back (next one last).
#[derive(Debug)]
struct NavigationHistory<T> {
    back: Vec<T>,
    forward: Vec<T>,
}

impl<T> Default for NavigationHistory<T> {
    fn default() -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
        }
    }
}

impl<T: PartialEq> NavigationHistory<T> {
    fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    /// Earlier visits, most recent first: entry `i` is `i + 1` steps back.
    fn back_entries(&self) -> impl Iterator<Item = &T> {
        self.back.iter().rev()
    }

    fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }

    /// Records leaving `current` for a new `target`, which replaces any
    /// forward history.
    fn visit(&mut self, current: T, target: &T) {
        if &current == target || self.back.last() == Some(&current) {
            return;
        }
        self.back.push(current);
        trim_navigation_stack(&mut self.back);
        self.forward.clear();
    }

    /// Moves `steps` visits back as if stepping once per visit. `current`
    /// and the visits passed over become forward history.
    fn go_back(&mut self, current: Option<T>, steps: usize) -> Option<T> {
        jump_navigation(&mut self.back, &mut self.forward, current, steps)
    }

    fn go_forward(&mut self, current: Option<T>, steps: usize) -> Option<T> {
        jump_navigation(&mut self.forward, &mut self.back, current, steps)
    }
}

fn jump_navigation<T>(
    from: &mut Vec<T>,
    to: &mut Vec<T>,
    current: Option<T>,
    steps: usize,
) -> Option<T> {
    if steps == 0 || steps > from.len() {
        return None;
    }
    let mut passed = from.split_off(from.len() - steps);
    let target = passed.remove(0);
    to.extend(current);
    to.extend(passed.into_iter().rev());
    trim_navigation_stack(to);
    Some(target)
}

fn trim_navigation_stack<T>(stack: &mut Vec<T>) {
    if stack.len() > MAX_NAVIGATION_HISTORY {
        stack.drain(..stack.len() - MAX_NAVIGATION_HISTORY);
    }
}

impl WorkspaceNavigationSelection {
    fn toggle_name(self) -> &'static str {
        match self {
            Self::Messages => "messages",
            Self::Activity => "activity",
            Self::Threads => "threads",
            Self::Files => "files",
            Self::Saved => "saved",
        }
    }

    fn from_toggle_name(name: &str) -> Option<Self> {
        match name {
            "messages" => Some(Self::Messages),
            "activity" => Some(Self::Activity),
            "threads" => Some(Self::Threads),
            "files" => Some(Self::Files),
            "saved" => Some(Self::Saved),
            _ => None,
        }
    }
}

fn workspace_navigation_selection(
    main_view: MainMessageView,
) -> Option<WorkspaceNavigationSelection> {
    match main_view {
        MainMessageView::Conversation => Some(WorkspaceNavigationSelection::Messages),
        MainMessageView::Threads => Some(WorkspaceNavigationSelection::Threads),
        MainMessageView::Files => Some(WorkspaceNavigationSelection::Files),
        MainMessageView::Saved => Some(WorkspaceNavigationSelection::Saved),
        MainMessageView::Placeholder | MainMessageView::Search => None,
    }
}

/// The Activity list replaces the conversation sidebar whatever the main
/// view shows, so it owns the rail selection while it is up.
fn navigation_selection(
    sidebar_mode: SidebarMode,
    main_view: MainMessageView,
) -> Option<WorkspaceNavigationSelection> {
    match sidebar_mode {
        SidebarMode::Activity => Some(WorkspaceNavigationSelection::Activity),
        SidebarMode::Conversations => workspace_navigation_selection(main_view),
    }
}

/// What Messages on the rail does with the main pane.
#[derive(Debug, Clone, PartialEq, Eq)]
enum MessagesReturn {
    /// The conversation is still on screen (Activity only replaced the
    /// sidebar), so it stays as it is, thread pane included.
    Keep,
    /// Another view replaced the conversation: open it again.
    Reopen(String),
    Placeholder,
}

fn messages_return(main_view: MainMessageView, last_channel_id: Option<&str>) -> MessagesReturn {
    match (main_view, last_channel_id) {
        (MainMessageView::Conversation, Some(_)) => MessagesReturn::Keep,
        (_, Some(channel_id)) => MessagesReturn::Reopen(channel_id.to_string()),
        (_, None) => MessagesReturn::Placeholder,
    }
}

fn workspace_composer_visible(main_view: MainMessageView) -> bool {
    main_view == MainMessageView::Conversation
}

/// The native secondary view that renders `main_view`, if any.
fn secondary_kind(main_view: MainMessageView) -> Option<crate::secondary_views::SecondaryKind> {
    use crate::secondary_views::SecondaryKind;
    match main_view {
        MainMessageView::Threads => Some(SecondaryKind::Threads),
        MainMessageView::Search => Some(SecondaryKind::Search),
        MainMessageView::Files => Some(SecondaryKind::Files),
        MainMessageView::Saved => Some(SecondaryKind::Saved),
        MainMessageView::Conversation | MainMessageView::Placeholder => None,
    }
}

fn sidebar_conversation_can_leave(conversation: &SlackConversation) -> bool {
    !conversation.is_im.unwrap_or(false)
        && !conversation.is_mpim.unwrap_or(false)
        && (conversation.is_channel.unwrap_or(false)
            || conversation.is_group.unwrap_or(false)
            || conversation.is_private.unwrap_or(false))
        && !conversation.is_archived.unwrap_or(false)
}

fn sidebar_conversation_leave_requires_confirmation(conversation: &SlackConversation) -> bool {
    sidebar_conversation_can_leave(conversation)
        && (conversation.is_private.unwrap_or(false) || conversation.is_group.unwrap_or(false))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SidebarConversationStarAction {
    starred: bool,
}

impl SidebarConversationStarAction {
    fn label(self) -> &'static str {
        if self.starred {
            "Star"
        } else {
            "Unstar"
        }
    }
}

fn sidebar_conversation_star_action(
    conversation: &SlackConversation,
) -> Option<SidebarConversationStarAction> {
    matches!(
        sidebar::conversation_kind(conversation),
        ConversationKind::PublicChannel
            | ConversationKind::PrivateChannel
            | ConversationKind::DirectMessage
            | ConversationKind::GroupDirectMessage
    )
    .then_some(SidebarConversationStarAction {
        starred: !conversation.is_starred(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ConversationProfileAction {
    user_id: String,
}

impl ConversationProfileAction {
    fn label(&self) -> &'static str {
        "Profile"
    }
}

fn conversation_profile_action(
    conversation: &SlackConversation,
) -> Option<ConversationProfileAction> {
    (sidebar::conversation_kind(conversation) == ConversationKind::DirectMessage)
        .then_some(conversation.user.as_deref())
        .flatten()
        .map(str::trim)
        .filter(|user_id| !user_id.is_empty())
        .map(|user_id| ConversationProfileAction {
            user_id: user_id.to_string(),
        })
}

fn message_title_profile_action(
    main_view: MainMessageView,
    profile_visible: bool,
    editing_message: bool,
    conversation: Option<&SlackConversation>,
) -> Option<ConversationProfileAction> {
    if main_view != MainMessageView::Conversation || profile_visible || editing_message {
        return None;
    }
    conversation.and_then(conversation_profile_action)
}

/// Channels and group DMs make the title a button for the details dialog.
fn message_title_opens_details(
    main_view: MainMessageView,
    editing_message: bool,
    conversation: Option<&SlackConversation>,
) -> bool {
    main_view == MainMessageView::Conversation
        && !editing_message
        && conversation.is_some_and(|conversation| {
            matches!(
                crate::channel_details::title_behavior(sidebar::conversation_kind(conversation)),
                Some(crate::channel_details::TitleBehavior::OpenDetails(_))
            )
        })
}

fn message_title_shows_private_lock(
    main_view: MainMessageView,
    editing_message: bool,
    conversation: Option<&SlackConversation>,
) -> bool {
    main_view == MainMessageView::Conversation
        && !editing_message
        && conversation.is_some_and(|conversation| {
            sidebar::conversation_kind(conversation) == ConversationKind::PrivateChannel
        })
}

fn message_title_profile_label(title: &str) -> String {
    gettext("Open profile for {name}").replace("{name}", title)
}

fn message_title_profile_status_description(status: &str) -> String {
    gettext("Status: {status}").replace("{status}", status)
}

fn message_title_profile_tooltip(label: &str, status_description: Option<&str>) -> String {
    status_description.map_or_else(|| label.to_string(), |status| format!("{label}\n{status}"))
}

fn accepts_user_profile_completion(
    profile_visible: bool,
    pending_user_id: Option<&str>,
    completed_user_id: &str,
) -> bool {
    profile_visible && pending_user_id == Some(completed_user_id)
}

pub(crate) fn sidebar_context_menu_key(key: gtk::gdk::Key, state: gtk::gdk::ModifierType) -> bool {
    key == gtk::gdk::Key::Menu
        || (key == gtk::gdk::Key::F10 && state.contains(gtk::gdk::ModifierType::SHIFT_MASK))
}

fn conversation_sync_completion_needs_catalog_sync(workspace_ready: bool) -> bool {
    !workspace_ready
}

fn upsert_discovered_channel(discovered: &mut Vec<SlackConversation>, channel: SlackConversation) {
    match discovered
        .iter_mut()
        .find(|existing| existing.id == channel.id)
    {
        Some(existing) => *existing = channel,
        None => discovered.push(channel),
    }
}

fn remove_patch_departures_from_discovery(
    discovered: &mut Vec<SlackConversation>,
    removals: &[ConversationPatchRemoval],
) {
    for removal in removals {
        if removal
            .conversation()
            .is_some_and(sidebar_conversation_leave_requires_confirmation)
        {
            discovered.retain(|conversation| conversation.id != removal.channel_id());
        }
    }
}

#[derive(Clone, Debug, Default)]
struct RequestCoordinator {
    session: SessionId,
    next_request: u64,
    latest: HashMap<OperationContext, RequestId>,
}

impl RequestCoordinator {
    fn issue(&mut self, command: &RuntimeCommand) -> RuntimeIdentity {
        self.next_request = self.next_request.saturating_add(1);
        let request = RequestId::new(self.next_request);
        if command.supersedes_previous() {
            self.latest.insert(command.operation_context(), request);
        }
        RuntimeIdentity {
            session: self.session,
            request,
        }
    }

    fn begin_session(&mut self, command: &RuntimeCommand) -> RuntimeIdentity {
        self.invalidate_session();
        self.issue(command)
    }

    fn invalidate_session(&mut self) {
        self.session = self.session.next();
        self.latest.clear();
    }

    fn accepts(&self, meta: &RuntimeEventMeta) -> bool {
        meta.session == self.session
            && meta.request.is_none_or(|request| {
                self.latest
                    .get(&meta.context)
                    .is_none_or(|latest| *latest == request)
            })
    }
}

fn runtime_event_is_start_failure(event: &RuntimeEvent) -> bool {
    matches!(event.kind, RuntimeEventKind::RuntimeStartFailed(_))
}

enum DrainedRuntimeEvent {
    Single(RuntimeEvent),
    CoalescedWorkspacePatch {
        meta: RuntimeEventMeta,
        merged: Option<WorkspacePatch>,
        patch_count: usize,
    },
}

fn coalesce_runtime_event(
    event: RuntimeEvent,
    accepted: bool,
    base_revision: WorkspaceRevision,
    events: &mut RuntimeEventReceiver,
    patch_batch: &mut Vec<WorkspacePatch>,
) -> DrainedRuntimeEvent {
    if !accepted || event.meta.request.is_some() {
        return DrainedRuntimeEvent::Single(event);
    }
    let RuntimeEvent {
        meta,
        kind: RuntimeEventKind::WorkspacePatch(first_patch),
    } = event
    else {
        return DrainedRuntimeEvent::Single(event);
    };
    patch_batch.clear();
    events.drain_workspace_patches(meta.session, patch_batch);
    if patch_batch.is_empty() {
        return DrainedRuntimeEvent::Single(RuntimeEvent {
            meta,
            kind: RuntimeEventKind::WorkspacePatch(first_patch),
        });
    }
    let patch_count = 1 + patch_batch.len();
    let merged = WorkspacePatch::merge_after(
        base_revision,
        std::iter::once(first_patch).chain(patch_batch.drain(..)),
    );
    DrainedRuntimeEvent::CoalescedWorkspacePatch {
        meta,
        merged,
        patch_count,
    }
}

fn message_notification_body(
    message: Option<&SlackMessage>,
    user_names: &HashMap<String, String>,
    user_full_names: &HashMap<String, String>,
) -> Option<String> {
    let visible_text = message.map(|m| m.visible_text()).unwrap_or_default();
    let text = rendering::notification_plain_text(&visible_text, user_names, user_full_names)?;
    if !text.is_empty() {
        Some(text)
    } else if message.is_some_and(|message| message.display_files().next().is_some()) {
        Some(gettext("Shared a file"))
    } else {
        Some(gettext("New message"))
    }
}

fn message_notification_content(
    conversation_title: &str,
    channel_notification: bool,
    message: &SlackMessage,
    user_names: &HashMap<String, String>,
    user_full_names: &HashMap<String, String>,
) -> Option<(String, String)> {
    let body = message_notification_body(Some(message), user_names, user_full_names)?;
    if !channel_notification {
        return Some((conversation_title.to_string(), body));
    }

    let sender = message
        .user
        .as_deref()
        .and_then(|user_id| {
            user_full_names
                .get(user_id)
                .or_else(|| user_names.get(user_id))
                .cloned()
        })
        .or_else(|| message.user.is_none().then(|| message.author_label()))?;
    Some((conversation_title.to_string(), format!("{sender}: {body}")))
}

fn message_notification_conversation(
    conversation: Option<&SlackConversation>,
    user_names: &HashMap<String, String>,
    user_full_names: &HashMap<String, String>,
    current_user_id: Option<&str>,
) -> Option<(String, bool)> {
    let Some(conversation) = conversation else {
        return Some((gettext("Slack"), false));
    };
    let resolved_user = |user_id: &str| {
        user_full_names
            .get(user_id)
            .or_else(|| user_names.get(user_id))
            .is_some_and(|name| !name.trim().is_empty())
    };

    if conversation.is_im.unwrap_or(false) {
        let Some(user_id) = conversation.user.as_deref() else {
            return Some((gettext("Direct message"), false));
        };
        if !resolved_user(user_id) {
            return None;
        }
        return Some((
            conversation.navigation_name_with_users(user_names, user_full_names, current_user_id),
            false,
        ));
    }

    if conversation.is_mpim.unwrap_or(false) {
        let participants = conversation
            .group_direct_message_user_ids()
            .into_iter()
            .filter(|user_id| Some(user_id.as_str()) != current_user_id)
            .collect::<Vec<_>>();
        if participants.iter().any(|user_id| !resolved_user(user_id)) {
            return None;
        }
        let title = if participants.is_empty() {
            gettext("Group direct message")
        } else {
            conversation.navigation_name_with_users(user_names, user_full_names, current_user_id)
        };
        return Some((title, false));
    }

    Some((
        conversation.navigation_name_with_users(user_names, user_full_names, current_user_id),
        conversation.is_channel.unwrap_or(false)
            || conversation.is_group.unwrap_or(false)
            || conversation.is_private.unwrap_or(false),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct NotificationTarget {
    workspace_id: String,
    channel_id: String,
    thread_ts: Option<String>,
}

#[derive(Debug, Clone)]
struct PendingMessageNotification {
    channel_id: String,
    message: SlackMessage,
    decision: AttentionDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotificationTargetResolution {
    Wait,
    Open,
    RejectWorkspace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ConversationTargetAction {
    SelectConversation(String),
    OpenDirectMessage(String),
}

fn notification_target_resolution(
    current_workspace_id: Option<&str>,
    workspace_ready: bool,
    target: &NotificationTarget,
) -> NotificationTargetResolution {
    match current_workspace_id {
        None => NotificationTargetResolution::Wait,
        Some(workspace_id) if workspace_id != target.workspace_id => {
            NotificationTargetResolution::RejectWorkspace
        }
        Some(_) if !workspace_ready => NotificationTargetResolution::Wait,
        Some(_) => NotificationTargetResolution::Open,
    }
}

fn is_focus_in_conversation_or_thread(window: &ConduitWindow) -> bool {
    let Some(focus) = window.focus() else {
        return false;
    };
    let imp = window.imp();
    let message_pane = imp.message_pane.get();
    let thread_pane = imp.thread_pane.get();
    focus == message_pane
        || focus.is_ancestor(&message_pane)
        || focus == thread_pane
        || focus.is_ancestor(&thread_pane)
}

fn conversation_target_action<'a>(
    channel_or_user_id: &str,
    conversations: impl IntoIterator<Item = &'a SlackConversation>,
) -> ConversationTargetAction {
    if channel_or_user_id.starts_with('U') || channel_or_user_id.starts_with('W') {
        if let Some(channel_id) = conversations
            .into_iter()
            .filter(|conversation| {
                conversation.is_im.unwrap_or(false)
                    && conversation.user.as_deref() == Some(channel_or_user_id)
            })
            .map(|conversation| conversation.id.clone())
            .min()
        {
            return ConversationTargetAction::SelectConversation(channel_id);
        }
        return ConversationTargetAction::OpenDirectMessage(channel_or_user_id.to_string());
    }
    ConversationTargetAction::SelectConversation(channel_or_user_id.to_string())
}

fn workspace_identity(auth: &AuthInfo) -> Option<String> {
    let workspace = [
        auth.team_id.as_deref(),
        auth.url.as_deref(),
        auth.team.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|value| !value.is_empty())?;
    let user = [auth.user_id.as_deref(), auth.user.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|value| !value.is_empty());
    Some(user.map_or_else(
        || workspace.to_string(),
        |user| format!("{workspace}:{user}"),
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LastConversation {
    workspace_id: String,
    channel_id: String,
}

impl LastConversation {
    fn new(workspace_id: &str, channel_id: &str) -> Option<Self> {
        let workspace_id = workspace_id.trim();
        let channel_id = channel_id.trim();
        if workspace_id.is_empty() || channel_id.is_empty() {
            return None;
        }
        Some(Self {
            workspace_id: workspace_id.to_string(),
            channel_id: channel_id.to_string(),
        })
    }

    fn to_settings_value(&self) -> (String, String) {
        (self.workspace_id.clone(), self.channel_id.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LastConversationRestoreDecision {
    Wait,
    Select(String),
    Discard,
    Superseded,
}

fn last_conversation_restore_decision<'a>(
    pending: &LastConversation,
    workspace_id: Option<&str>,
    selected_channel_id: Option<&str>,
    authoritative: bool,
    explicit_intent_opened: bool,
    conversations: impl IntoIterator<Item = &'a SlackConversation>,
) -> LastConversationRestoreDecision {
    if explicit_intent_opened || selected_channel_id.is_some() {
        return LastConversationRestoreDecision::Superseded;
    }
    let Some(workspace_id) = workspace_id else {
        return LastConversationRestoreDecision::Wait;
    };
    if workspace_id != pending.workspace_id {
        return LastConversationRestoreDecision::Discard;
    }
    if conversations
        .into_iter()
        .any(|conversation| conversation.id == pending.channel_id)
    {
        return LastConversationRestoreDecision::Select(pending.channel_id.clone());
    }
    if authoritative {
        LastConversationRestoreDecision::Discard
    } else {
        LastConversationRestoreDecision::Wait
    }
}

fn submitted_draft_matches(
    current_text: Option<&str>,
    stored_text: Option<&str>,
    submitted: &str,
) -> bool {
    current_text
        .or(stored_text)
        .is_some_and(|text| text.trim() == submitted)
}

fn latest_editable_message<T: std::borrow::Borrow<SlackMessage> + Clone>(
    target: ComposerTarget,
    messages: &[T],
    current_user_id: Option<&str>,
) -> Option<T> {
    let current_user_id = current_user_id?;
    messages
        .iter()
        .find(|message| {
            let msg = message.borrow();
            msg.editable_by(Some(current_user_id))
                && (target == ComposerTarget::Thread || !msg.is_thread_reply())
        })
        .cloned()
}

fn remove_submitted_attachments(
    current: &mut RichComposerDraft,
    submitted: &RichComposerDraft,
) -> bool {
    let before = current.attachments.len();
    current
        .attachments
        .retain(|attachment| !submitted.attachments.contains(attachment));
    current.attachments.len() != before
}

fn draft_persist_required(drafts_changed: bool, persist_pending: bool) -> bool {
    drafts_changed || persist_pending
}

fn record_draft_submission(
    pending: &mut HashMap<DraftKey, String>,
    key: DraftKey,
    text: &str,
) -> bool {
    if pending.contains_key(&key) {
        return false;
    }
    pending.insert(key, text.to_string());
    true
}

fn record_upload_submission(
    pending: &mut HashMap<DraftKey, Option<String>>,
    key: DraftKey,
    initial_comment: Option<String>,
) -> bool {
    if pending.contains_key(&key) {
        return false;
    }
    pending.insert(key, initial_comment);
    true
}

fn clipboard_formats_include_image(formats: &gtk::gdk::ContentFormats) -> bool {
    formats.contains_type(gtk::gdk::Texture::static_type())
        || formats
            .mime_types()
            .iter()
            .any(|mime_type| clipboard_mime_type_is_image(mime_type))
}

fn clipboard_mime_type_is_image(mime_type: &str) -> bool {
    mime_type
        .split(';')
        .next()
        .is_some_and(|mime_type| mime_type.trim().starts_with("image/"))
}

fn screenshot_filename() -> String {
    let timestamp = glib::DateTime::now_local()
        .ok()
        .and_then(|date_time| date_time.format("%Y-%m-%d_%H-%M-%S").ok())
        .map(|value| value.to_string())
        .unwrap_or_else(|| "clipboard".to_string());
    format!("Screenshot-{timestamp}-{:08x}.png", rand::random::<u32>())
}

#[derive(Debug)]
enum ScreenshotWriteError {
    Prepare(std::io::Error),
    Encode(String),
    Write(std::io::Error),
}

impl std::fmt::Display for ScreenshotWriteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Prepare(error) => {
                write!(formatter, "Could not prepare screenshot upload: {error}")
            }
            Self::Encode(error) => write!(formatter, "Could not encode clipboard image: {error}"),
            Self::Write(error) => write!(formatter, "Could not save clipboard image: {error}"),
        }
    }
}

/// Encodes `texture` as PNG into `path` under `directory`. Blocking: runs on
/// a worker thread, never on the GTK thread.
fn write_screenshot_png(
    texture: &gtk::gdk::Texture,
    directory: &Path,
    path: &Path,
) -> Result<(), ScreenshotWriteError> {
    std::fs::create_dir_all(directory).map_err(ScreenshotWriteError::Prepare)?;
    let bytes = texture.save_to_png_bytes();
    if bytes.is_empty() {
        return Err(ScreenshotWriteError::Encode(
            "the encoder produced no data".to_string(),
        ));
    }
    std::fs::write(path, &bytes).map_err(ScreenshotWriteError::Write)
}

/// A CPU-memory copy of `texture`, safe to download from a worker thread.
/// Clipboard textures are decoded image data and already memory-backed; a
/// GL or dmabuf texture is downloaded here, on the GTK thread that owns its
/// context (a plain pixel copy, the expensive PNG encode stays off-thread).
fn memory_backed_texture(texture: gtk::gdk::Texture) -> gtk::gdk::Texture {
    if texture.is::<gtk::gdk::MemoryTexture>() {
        return texture;
    }
    let format = gtk::gdk::MemoryFormat::R8g8b8a8Premultiplied;
    let mut downloader = gtk::gdk::TextureDownloader::new(&texture);
    downloader.set_format(format);
    let (bytes, stride) = downloader.download_bytes();
    gtk::gdk::MemoryTexture::new(texture.width(), texture.height(), format, &bytes, stride).upcast()
}

fn referenced_staged_uploads(drafts: &Drafts, directory: &Path) -> HashSet<PathBuf> {
    drafts
        .to_persisted()
        .into_values()
        .filter_map(|stored| decode_rich_composer_draft(&stored))
        .flat_map(|draft| draft.attachments)
        .filter(|attachment| {
            attachment.remove_after_upload && attachment.path.parent() == Some(directory)
        })
        .map(|attachment| attachment.path)
        .collect()
}

fn clear_stale_upload_staging(drafts: &Drafts) {
    if cfg!(test) {
        return;
    }
    let directory = config::upload_staging_dir();
    clear_stale_upload_staging_in_dir(drafts, &directory);
}

fn clear_stale_upload_staging_in_dir(drafts: &Drafts, directory: &Path) {
    let referenced = referenced_staged_uploads(drafts, directory);
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            crate::debug::log("ui", &format!("StaleUploadCleanupFailed error={error}"));
            return;
        }
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if referenced.contains(&path) {
            continue;
        }
        let removable = entry
            .file_type()
            .is_ok_and(|file_type| file_type.is_file() || file_type.is_symlink());
        if removable {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn sidebar_error_change_needs_render(has_conversations: bool) -> bool {
    !has_conversations
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RuntimeFailureRecovery {
    Session,
    Sidebar,
    History(String),
    Thread {
        channel_id: String,
        thread_ts: String,
    },
    Search,
    Files,
    SavedItems,
    FollowedThreads,
    User(String),
    ConversationDetails(String),
    Image(String),
    Media,
    Attachment,
    PostMessage {
        channel_id: String,
        thread_ts: Option<String>,
    },
    UpdateMessage {
        channel_id: String,
        message_ts: String,
    },
    DeleteMessage,
    Reaction {
        channel_id: String,
        thread_ts: Option<String>,
    },
    Saved {
        channel_id: String,
        thread_ts: Option<String>,
    },
    ConversationStar,
    UserStatus,
    Upload {
        channel_id: String,
        thread_ts: Option<String>,
    },
    NonDisruptive,
}

fn runtime_failure_recovery(context: &OperationContext) -> RuntimeFailureRecovery {
    match (&context.operation, &context.target) {
        (
            RuntimeOperation::Startup
            | RuntimeOperation::Authenticate
            | RuntimeOperation::SignOut
            | RuntimeOperation::Disconnect,
            RuntimeTarget::Workspace,
        ) => RuntimeFailureRecovery::Session,
        (RuntimeOperation::Conversations, RuntimeTarget::Workspace) => {
            RuntimeFailureRecovery::Sidebar
        }
        (
            RuntimeOperation::History | RuntimeOperation::OlderHistory,
            RuntimeTarget::Channel(channel_id),
        ) => RuntimeFailureRecovery::History(channel_id.clone()),
        (
            RuntimeOperation::Thread | RuntimeOperation::OlderThread,
            RuntimeTarget::Thread {
                channel_id,
                thread_ts,
            },
        ) => RuntimeFailureRecovery::Thread {
            channel_id: channel_id.clone(),
            thread_ts: thread_ts.clone(),
        },
        (RuntimeOperation::Search, RuntimeTarget::Workspace) => RuntimeFailureRecovery::Search,
        (RuntimeOperation::Files, RuntimeTarget::Workspace | RuntimeTarget::File(_)) => {
            RuntimeFailureRecovery::Files
        }
        (RuntimeOperation::SavedItems, RuntimeTarget::Workspace) => {
            RuntimeFailureRecovery::SavedItems
        }
        (RuntimeOperation::FollowedThreads, RuntimeTarget::Workspace) => {
            RuntimeFailureRecovery::FollowedThreads
        }
        (RuntimeOperation::User, RuntimeTarget::User(user_id)) => {
            RuntimeFailureRecovery::User(user_id.clone())
        }
        (
            RuntimeOperation::ConversationDetails | RuntimeOperation::ConversationEdit,
            RuntimeTarget::Channel(channel_id),
        ) => RuntimeFailureRecovery::ConversationDetails(channel_id.clone()),
        (RuntimeOperation::ImageAsset, RuntimeTarget::Image(key)) => {
            RuntimeFailureRecovery::Image(key.clone())
        }
        (RuntimeOperation::Media, RuntimeTarget::Media(_)) => RuntimeFailureRecovery::Media,
        (RuntimeOperation::AttachmentDownload, RuntimeTarget::Attachment(_)) => {
            RuntimeFailureRecovery::Attachment
        }
        (RuntimeOperation::MessagePermalink, RuntimeTarget::ExactMessage { .. }) => {
            RuntimeFailureRecovery::NonDisruptive
        }
        (
            RuntimeOperation::PostMessage | RuntimeOperation::ExecuteSlashCommand,
            RuntimeTarget::Message {
                channel_id,
                thread_ts,
            },
        ) => RuntimeFailureRecovery::PostMessage {
            channel_id: channel_id.clone(),
            thread_ts: thread_ts.clone(),
        },
        (RuntimeOperation::UpdateMessage, RuntimeTarget::ExactMessage { channel_id, ts }) => {
            RuntimeFailureRecovery::UpdateMessage {
                channel_id: channel_id.clone(),
                message_ts: ts.clone(),
            }
        }
        (RuntimeOperation::DeleteMessage, _) => RuntimeFailureRecovery::DeleteMessage,
        (
            RuntimeOperation::Reaction,
            RuntimeTarget::Message {
                channel_id,
                thread_ts,
            },
        ) => RuntimeFailureRecovery::Reaction {
            channel_id: channel_id.clone(),
            thread_ts: thread_ts.clone(),
        },
        (
            RuntimeOperation::Saved,
            RuntimeTarget::Message {
                channel_id,
                thread_ts,
            },
        ) => RuntimeFailureRecovery::Saved {
            channel_id: channel_id.clone(),
            thread_ts: thread_ts.clone(),
        },
        (RuntimeOperation::ConversationStar, RuntimeTarget::Channel(_)) => {
            RuntimeFailureRecovery::ConversationStar
        }
        (RuntimeOperation::UserStatus, RuntimeTarget::Workspace) => {
            RuntimeFailureRecovery::UserStatus
        }
        (
            RuntimeOperation::FileUpload,
            RuntimeTarget::Upload {
                channel_id,
                thread_ts,
            },
        ) => RuntimeFailureRecovery::Upload {
            channel_id: channel_id.clone(),
            thread_ts: thread_ts.clone(),
        },
        _ => RuntimeFailureRecovery::NonDisruptive,
    }
}

fn runtime_failure_recovery_for_failure(
    context: &OperationContext,
    failure: &RuntimeFailure,
) -> RuntimeFailureRecovery {
    if failure.category == RuntimeFailureCategory::Authentication {
        RuntimeFailureRecovery::Session
    } else {
        runtime_failure_recovery(context)
    }
}

fn current_user_status_error_message(failure: &RuntimeFailure) -> String {
    if failure.category == RuntimeFailureCategory::Validation
        && failure.message.contains("for this conversation")
    {
        gettext(
            "Slack did not allow Conduit to change your status. Reconnect the workspace with profile access and try again.",
        )
    } else if failure.category == RuntimeFailureCategory::Internal {
        gettext("Slack could not change your status. Try again.")
    } else {
        failure.message.clone()
    }
}

fn mutation_target_is_active(
    visible_channel: Option<&str>,
    selected_thread: Option<&str>,
    target_channel: &str,
    target_thread: Option<&str>,
) -> bool {
    visible_channel == Some(target_channel)
        && target_thread.is_none_or(|thread_ts| selected_thread == Some(thread_ts))
}

fn current_unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs().min(i64::MAX as u64) as i64)
        .unwrap_or_default()
}

#[cfg(test)]
fn apply_user_status_snapshot(
    current: &mut HashMap<String, SlackUserStatus>,
    statuses: HashMap<String, SlackUserStatus>,
    replace_existing: bool,
    preserve_user_ids: &HashSet<String>,
) -> Vec<String> {
    let previous = current.clone();
    if replace_existing {
        let mut next = statuses;
        for user_id in preserve_user_ids {
            if let Some(status) = previous.get(user_id) {
                next.insert(user_id.clone(), status.clone());
            } else {
                next.remove(user_id);
            }
        }
        *current = next;
    } else {
        for (user_id, status) in statuses {
            if !preserve_user_ids.contains(&user_id) {
                current.entry(user_id).or_insert(status);
            }
        }
    }

    previous
        .keys()
        .chain(current.keys())
        .filter(|user_id| previous.get(*user_id) != current.get(*user_id))
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect()
}

fn current_user_header_title(
    current_user_id: Option<&str>,
    user_names: &HashMap<String, String>,
    workspace_name: Option<&str>,
) -> String {
    current_user_id
        .and_then(|user_id| user_names.get(user_id))
        .map(String::as_str)
        .or(workspace_name)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| gettext("Workspace"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceLifecycleSurface {
    Connect,
    Loading,
    Workspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorkspaceLifecyclePresentation {
    surface: WorkspaceLifecycleSurface,
    status: &'static str,
    workspace_interactive: bool,
}

fn workspace_lifecycle_presentation(
    lifecycle: WorkspaceLifecycle,
    workspace_available: bool,
    initial_sync_complete: bool,
) -> WorkspaceLifecyclePresentation {
    use WorkspaceLifecycle as Lifecycle;
    use WorkspaceLifecycleSurface as Surface;

    match lifecycle {
        Lifecycle::Disconnected => WorkspaceLifecyclePresentation {
            surface: Surface::Connect,
            status: "Choose a workspace to continue",
            workspace_interactive: false,
        },
        Lifecycle::Connecting => WorkspaceLifecyclePresentation {
            surface: Surface::Loading,
            status: "Connecting to Slack…",
            workspace_interactive: false,
        },
        Lifecycle::Syncing => WorkspaceLifecyclePresentation {
            surface: if workspace_available && initial_sync_complete {
                Surface::Workspace
            } else {
                Surface::Loading
            },
            status: "Syncing workspace…",
            workspace_interactive: initial_sync_complete,
        },
        Lifecycle::Ready => WorkspaceLifecyclePresentation {
            surface: Surface::Workspace,
            status: "",
            workspace_interactive: true,
        },
        Lifecycle::Degraded => WorkspaceLifecyclePresentation {
            surface: if workspace_available && initial_sync_complete {
                Surface::Workspace
            } else if workspace_available {
                Surface::Loading
            } else {
                Surface::Connect
            },
            status: "Connection interrupted. Retrying…",
            workspace_interactive: initial_sync_complete,
        },
        Lifecycle::AuthenticationRequired => WorkspaceLifecyclePresentation {
            surface: Surface::Connect,
            status: "Slack authentication failed. Sign in again.",
            workspace_interactive: false,
        },
        Lifecycle::StartupFailed => WorkspaceLifecyclePresentation {
            surface: Surface::Connect,
            status: "Conduit could not start.",
            workspace_interactive: false,
        },
    }
}

fn initial_sync_completion(completed_before: bool, lifecycle: WorkspaceLifecycle) -> bool {
    match lifecycle {
        WorkspaceLifecycle::Ready => true,
        WorkspaceLifecycle::Syncing | WorkspaceLifecycle::Degraded => completed_before,
        WorkspaceLifecycle::Disconnected
        | WorkspaceLifecycle::Connecting
        | WorkspaceLifecycle::AuthenticationRequired
        | WorkspaceLifecycle::StartupFailed => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaceholderSurface {
    Messages,
    SearchResults,
    Files,
    SavedItems,
    Threads,
}

impl PlaceholderSurface {
    fn title(self) -> String {
        match self {
            Self::Messages => gettext("Messages"),
            Self::SearchResults => gettext("Search results"),
            Self::Files => gettext("Files"),
            Self::SavedItems => gettext("Later"),
            Self::Threads => gettext("Threads"),
        }
    }

    fn error_message(self, error: &str) -> String {
        let template = match self {
            Self::Messages => gettext("Could not load messages. Try again. {error}"),
            Self::SearchResults => gettext("Could not load search results. Try again. {error}"),
            Self::Files => gettext("Could not load files. Try again. {error}"),
            Self::SavedItems => gettext("Could not load saved items. Try again. {error}"),
            Self::Threads => gettext("Could not load threads. Try again. {error}"),
        };
        template.replace("{error}", error)
    }

    fn secondary_kind(self) -> Option<crate::secondary_views::SecondaryKind> {
        use crate::secondary_views::SecondaryKind;
        match self {
            Self::Messages => None,
            Self::SearchResults => Some(SecondaryKind::Search),
            Self::Files => Some(SecondaryKind::Files),
            Self::SavedItems => Some(SecondaryKind::Saved),
            Self::Threads => Some(SecondaryKind::Threads),
        }
    }
}

fn localized_replies_error(error: &str) -> String {
    gettext("Could not load replies. Try again. {error}").replace("{error}", error)
}

fn user_projection_invalidations<'a, I>(
    conversations: I,
    affected_user_ids: &[String],
    current_user_id: Option<&str>,
    visible_channel_id: Option<&str>,
    open_picker_lists_people: Option<bool>,
) -> UiInvalidations
where
    I: IntoIterator<Item = &'a SlackConversation>,
    I::IntoIter: Clone,
{
    let conversations = conversations.into_iter();
    let affected = affected_user_ids
        .iter()
        .map(String::as_str)
        .collect::<HashSet<_>>();
    let conversation_uses_affected_user = |conversation: &SlackConversation| {
        conversation
            .display_user_ids()
            .iter()
            .any(|user_id| affected.contains(user_id.as_str()))
    };
    let sidebar = conversations.clone().any(conversation_uses_affected_user);
    let title = current_user_id.is_some_and(|user_id| affected.contains(user_id))
        || visible_channel_id
            .and_then(|channel_id| {
                conversations
                    .clone()
                    .find(|conversation| conversation.id == channel_id)
            })
            .is_some_and(conversation_uses_affected_user);

    let mut invalidations = UiInvalidations::default();
    if sidebar {
        invalidations.insert(UiInvalidations::SIDEBAR);
    }
    // A picker without discovery lists only known conversations, the same
    // rows the sidebar check covers; one with discovery lists every person.
    let picker = open_picker_lists_people
        .is_some_and(|lists_people| sidebar || (lists_people && !affected.is_empty()));
    if picker {
        invalidations.insert(UiInvalidations::PICKER);
    }
    if title {
        invalidations.insert(UiInvalidations::TITLE);
    }
    invalidations
}

fn promoted_recent_reactions<'a>(
    names: impl IntoIterator<Item = &'a str>,
    name: &str,
) -> Vec<String> {
    let mut promoted = Vec::with_capacity(config::RECENT_REACTION_HISTORY_LIMIT);
    if !name.trim().is_empty() {
        promoted.push(name.to_string());
    }
    for existing in names {
        if promoted.len() == config::RECENT_REACTION_HISTORY_LIMIT {
            break;
        }
        if !existing.trim().is_empty() {
            promoted.push(existing.to_string());
        }
    }
    promoted
}

fn retain_image_asset_request(
    requests: &mut HashMap<String, String>,
    request: Option<(String, String)>,
) {
    let Some((key, url)) = request else {
        return;
    };
    if requests.contains_key(&key) || requests.len() >= CONDUIT_ASSET_REGISTRY_MAX_ENTRIES {
        return;
    }
    requests.insert(key, url);
}

fn message_image_asset_requests<'a, T: std::borrow::Borrow<SlackMessage> + 'a>(
    messages: impl IntoIterator<Item = &'a T>,
    avatar_urls: &HashMap<String, String>,
    custom_emojis: &HashMap<String, String>,
) -> Vec<(String, String)> {
    let mut requests = HashMap::new();
    let catalog = crate::emoji::EmojiCatalog::new(custom_emojis);
    for message in messages {
        let msg = message.borrow();
        for request in msg.display_files().filter_map(image_asset_request) {
            retain_image_asset_request(&mut requests, Some(request));
        }
        for request in msg
            .attachments
            .as_ref()
            .into_iter()
            .flatten()
            .filter_map(attachment_image_asset_request)
        {
            retain_image_asset_request(&mut requests, Some(request));
        }
        for request in msg
            .document
            .image_urls()
            .filter_map(document_image_asset_request)
        {
            retain_image_asset_request(&mut requests, Some(request));
        }
        for reaction in msg.reactions.as_ref().into_iter().flatten() {
            if let Some(name) = reaction.name.as_deref() {
                let clean_name = name.trim_matches(':');
                if let Some(crate::emoji::EmojiValue::CustomImage(url)) =
                    catalog.resolve(clean_name)
                {
                    retain_image_asset_request(&mut requests, bounded_image_asset_request(&url));
                }
            }
        }
        crate::rendering::any_custom_emoji_url_in_message(msg, &catalog, |url| {
            retain_image_asset_request(&mut requests, bounded_image_asset_request(url));
            false
        });
        if let Some(url) = msg
            .user
            .as_ref()
            .and_then(|user_id| avatar_urls.get(user_id))
            .map(String::as_str)
            .or_else(|| msg.avatar_url())
        {
            retain_image_asset_request(&mut requests, bounded_image_asset_request(url));
        }
    }
    let mut requests = requests.into_iter().collect::<Vec<_>>();
    requests.sort_by(|left, right| left.0.cmp(&right.0));
    requests
}

fn messages_use_image_asset<T: std::borrow::Borrow<SlackMessage>>(
    messages: &[T],
    custom_emojis: &HashMap<String, String>,
    is_key: impl Fn(&str) -> bool,
) -> bool {
    let catalog = crate::emoji::EmojiCatalog::new(custom_emojis);
    messages
        .iter()
        .map(std::borrow::Borrow::borrow)
        .any(|message| message_uses_image_asset_matching(message, &catalog, &is_key))
}

/// Timestamps of the messages whose rows show an image asset `is_key`
/// accepts, either directly or as the avatar of one of `avatar_user_ids`.
/// The single source of truth for which timeline rows arriving images must
/// re-render; one pass serves a whole batch of arrivals.
fn messages_showing_image_asset<T: std::borrow::Borrow<SlackMessage>>(
    messages: &[T],
    custom_emojis: &HashMap<String, String>,
    is_key: impl Fn(&str) -> bool,
    avatar_user_ids: &HashSet<String>,
) -> HashSet<String> {
    let catalog = crate::emoji::EmojiCatalog::new(custom_emojis);
    messages
        .iter()
        .map(std::borrow::Borrow::borrow)
        .filter(|message| {
            message_uses_image_asset_matching(message, &catalog, &is_key)
                || (!avatar_user_ids.is_empty()
                    && rendering::extract_user_ids(message)
                        .iter()
                        .any(|user_id| avatar_user_ids.contains(user_id)))
        })
        .map(|message| message.ts.clone())
        .collect()
}

/// Reverse index of the shared avatar map (avatar URL to user ids), rebuilt
/// only when the map's `Arc` changes, so an arriving image finds its users
/// without scanning every user.
#[derive(Debug, Default)]
struct AvatarUserIndex {
    source: Option<Arc<HashMap<String, String>>>,
    users_by_url: HashMap<String, Vec<String>>,
    builds: usize,
}

impl AvatarUserIndex {
    fn users_by_url(
        &mut self,
        avatar_urls: &Arc<HashMap<String, String>>,
    ) -> &HashMap<String, Vec<String>> {
        if !self
            .source
            .as_ref()
            .is_some_and(|source| Arc::ptr_eq(source, avatar_urls))
        {
            self.users_by_url.clear();
            for (user_id, url) in avatar_urls.iter() {
                self.users_by_url
                    .entry(url.clone())
                    .or_default()
                    .push(user_id.clone());
            }
            self.source = Some(avatar_urls.clone());
            self.builds += 1;
        }
        &self.users_by_url
    }
}

/// Collects every user id the rendered messages depend on (author, mentions, reactions, thread replies).
fn collect_message_user_ids<T: std::borrow::Borrow<SlackMessage>>(
    messages: &[T],
    out: &mut HashSet<String>,
) {
    for message in messages {
        let msg = message.borrow();
        out.extend(rendering::extract_user_ids(msg));
        out.extend(msg.reply_users.iter().flatten().cloned());
    }
}

/// Collects the user ids a followed-thread root row depends on (reply avatars included).
fn collect_thread_root_user_ids(message: &SlackMessage, out: &mut HashSet<String>) {
    collect_message_user_ids(std::slice::from_ref(&message), out);
    out.extend(message.reply_users.iter().flatten().cloned());
}

/// Collects the user ids a search result row depends on (author and text mentions).
fn collect_search_result_user_ids(result: &SearchMatch, out: &mut HashSet<String>) {
    out.extend(result.user.iter().cloned());
    if let Some(text) = result.text.as_deref() {
        let mut mentions = Vec::new();
        rendering::extract_mentions(text, &mut mentions);
        out.extend(mentions);
    }
}

fn message_permalink(workspace_url: &str, channel_id: &str, ts: &str) -> Option<String> {
    crate::slack::constructed_message_permalink(workspace_url, channel_id, ts)
}

#[derive(Clone, Copy)]
struct ForwardMessageContext<'a> {
    source_channel_id: &'a str,
    target_channel_id: &'a str,
    message_ts: &'a str,
    source_message: Option<&'a SlackMessage>,
    source_conversation: Option<&'a SlackConversation>,
    workspace_url: Option<&'a str>,
    user_display_name: Option<&'a str>,
    user_avatar_url: Option<&'a str>,
}

fn build_forward_message_payload(context: ForwardMessageContext<'_>) -> (String, Option<String>) {
    let is_visible_to_receiver = if context.target_channel_id == context.source_channel_id {
        true
    } else if let Some(source) = context.source_conversation {
        matches!(
            crate::sidebar::conversation_kind(source),
            crate::sidebar::ConversationKind::PublicChannel
        )
    } else {
        false
    };

    let permalink = context
        .workspace_url
        .and_then(|url| message_permalink(url, context.source_channel_id, context.message_ts));

    if let (true, Some(permalink)) = (is_visible_to_receiver, permalink) {
        (permalink, None)
    } else {
        let author_name = context
            .user_display_name
            .map(str::to_string)
            .or_else(|| context.source_message.map(|message| message.author_label()))
            .unwrap_or_else(|| "Unknown".to_string());

        let text = context
            .source_message
            .and_then(|message| message.text.as_deref())
            .unwrap_or_default();
        let footer = context
            .source_conversation
            .and_then(|conversation| conversation.name.as_deref())
            .map(|name| format!("Slack conversation in #{name}"))
            .unwrap_or_else(|| "Slack conversation".to_string());

        let ts_val = serde_json::to_value(context.message_ts)
            .unwrap_or_else(|_| serde_json::Value::String(context.message_ts.to_string()));

        let mut attachment = serde_json::json!({
            "author_name": author_name,
            "text": text,
            "footer": footer,
            "ts": ts_val,
            "mrkdwn_in": ["text", "pretext"],
            "is_msg_unfurl": true,
        });

        if let Some(icon) = context.user_avatar_url {
            attachment["author_icon"] = serde_json::Value::String(icon.to_string());
        }
        if let Some(blocks) = context
            .source_message
            .and_then(|message| message.blocks.clone())
        {
            attachment["blocks"] = blocks;
        }

        let attachments_json = serde_json::to_string(&vec![attachment]).ok();
        let fallback_text = if !text.is_empty() {
            format!("[Forwarded message from {author_name}]: {text}")
        } else {
            format!("[Forwarded message from {author_name}]")
        };

        (fallback_text, attachments_json)
    }
}

fn actively_reading_channel(
    window_active: bool,
    selected_channel: Option<&str>,
    channel_id: &str,
) -> bool {
    window_active && selected_channel == Some(channel_id)
}

fn command_reply_dialog(
    command: &str,
    text: &str,
    context: &MessageRenderContext,
) -> adw::AlertDialog {
    let label = gtk::Label::builder()
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.0)
        .yalign(0.0)
        .max_width_chars(64)
        .build();
    label.set_markup(&crate::message_markup::mrkdwn_to_pango(text, context));
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(360)
        .child(&label)
        .build();
    let dialog = adw::AlertDialog::builder()
        .heading(format!("{command} reply"))
        .extra_child(&scroll)
        .close_response("close")
        .default_response("close")
        .build();
    dialog.add_response("close", &gettext("Close"));
    dialog
}

fn attention_notification_should_deliver(
    window_active: bool,
    selected_channel: Option<&str>,
    channel_id: &str,
    muted: bool,
) -> bool {
    !muted && !actively_reading_channel(window_active, selected_channel, channel_id)
}

const THREAD_PANE_MIN_FRACTION: f64 = 0.2;
const THREAD_PANE_MAX_FRACTION: f64 = 2.0 / 3.0;

fn resized_end_sidebar_fraction(
    starting_sidebar_width: f64,
    horizontal_offset: f64,
    split_width: f64,
) -> Option<f64> {
    (split_width > 0.0).then(|| {
        ((starting_sidebar_width - horizontal_offset) / split_width)
            .clamp(THREAD_PANE_MIN_FRACTION, THREAD_PANE_MAX_FRACTION)
    })
}

/// Conversation the user marked unread while viewing it. Auto-read stays off
/// for it until another conversation is selected, so the rewind is not undone
/// by the rows still on screen.
#[derive(Debug, Default)]
struct ReadHold(Option<String>);

impl ReadHold {
    fn hold(&mut self, channel_id: &str) {
        self.0 = Some(channel_id.to_string());
    }

    fn holds(&self, channel_id: &str) -> bool {
        self.0.as_deref() == Some(channel_id)
    }

    fn release(&mut self, channel_id: &str) {
        self.0.take_if(|held| held == channel_id);
    }

    /// Selecting another conversation ends the hold; reselecting the held one
    /// keeps it.
    fn select(&mut self, channel_id: &str) {
        self.0.take_if(|held| held != channel_id);
    }
}

/// Finds the earliest message timestamp strictly after `last_read`, i.e. the
/// unread-separator anchor. `None` if there's no `last_read` or nothing
/// unread. Pure/order-independent over `messages` (doesn't assume sorted).
fn earliest_unread_ts<T: std::borrow::Borrow<SlackMessage>>(
    last_read: Option<&str>,
    messages: &[T],
) -> Option<String> {
    last_read.and_then(|last_read| {
        messages
            .iter()
            .map(std::borrow::Borrow::borrow)
            .filter(|message| crate::models::slack_timestamp_is_after(&message.ts, last_read))
            .fold(None::<&str>, |earliest, message| match earliest {
                Some(current) if crate::models::slack_timestamp_is_after(current, &message.ts) => {
                    Some(&message.ts)
                }
                Some(current) => Some(current),
                None => Some(&message.ts),
            })
            .map(str::to_string)
    })
}

fn timeline_scroll_behavior(behavior: WorkspaceScrollBehavior) -> TimelineScrollBehavior {
    match behavior {
        WorkspaceScrollBehavior::PreservePrepend => TimelineScrollBehavior::PreservePrepend,
        WorkspaceScrollBehavior::StickToBottom => TimelineScrollBehavior::StickToBottom,
        WorkspaceScrollBehavior::Bottom => TimelineScrollBehavior::Bottom,
    }
}

fn browser_session_input(
    xoxc_token: &str,
    xoxd_token: &str,
) -> std::result::Result<(String, String), &'static str> {
    let xoxc_token = xoxc_token.trim();
    let xoxd_token = xoxd_token.trim();

    if xoxc_token.is_empty() || xoxd_token.is_empty() {
        return Err("Enter XOXC and XOXD tokens");
    }

    Ok((xoxc_token.to_string(), xoxd_token.to_string()))
}

fn message_action_control_keys(
    message: &SlackMessage,
    browser_session_available: bool,
) -> Vec<crate::rich_message::MessageControlKey> {
    if !browser_session_available || message.author.bot_id().is_none() {
        return Vec::new();
    }
    message
        .document
        .control_keys()
        .into_iter()
        .filter(|key| {
            message
                .document
                .control(*key)
                .and_then(|control| control.action())
                .is_some_and(|action| {
                    !matches!(
                        action,
                        crate::rich_message::SlackControlAction::LegacyAttachment { .. }
                    ) || message
                        .user
                        .as_deref()
                        .is_some_and(|user| !user.trim().is_empty())
                })
        })
        .collect()
}

impl ConduitWindow {
    pub fn new<P: IsA<gtk::Application>>(application: &P) -> Self {
        glib::Object::builder()
            .property("application", application)
            .build()
    }

    pub(crate) fn realtime_status(&self) -> RealtimeStatus {
        self.imp().realtime_status.get()
    }

    fn browser_message_actions_available(&self) -> bool {
        self.realtime_status().transport == Some(RealtimeTransport::BrowserSession)
    }

    pub(crate) fn connect_realtime_status_changed(
        &self,
        callback: impl Fn(&Self) + 'static,
    ) -> glib::SignalHandlerId {
        self.connect_local("realtime-status-changed", false, move |values| {
            let window = values[0]
                .get::<Self>()
                .expect("realtime status signal emitted by ConduitWindow");
            callback(&window);
            None
        })
    }

    fn set_realtime_status(&self, status: RealtimeStatus) {
        let previous = self.imp().realtime_status.replace(status);
        if previous == status {
            return;
        }
        self.render_workspace_lifecycle();
        self.emit_by_name::<()>("realtime-status-changed", &[]);
        if (previous.transport == Some(RealtimeTransport::BrowserSession))
            != (status.transport == Some(RealtimeTransport::BrowserSession))
        {
            self.rerender_current_main_messages();
            self.rerender_current_thread();
        }
        if previous.phase == RealtimePhase::Reconnecting && status.phase == RealtimePhase::Online {
            self.reload_visible_messages();
        }
    }

    /// Fetches what is on screen again after a reconnect: Slack does not
    /// replay the posts, edits and deletes sent while the connection was
    /// down. Other conversations are fetched when they are selected.
    fn reload_visible_messages(&self) {
        let Some(channel_id) = self.visible_channel_id() else {
            return;
        };
        let (load_history, thread_ts) = {
            let mut view = self.imp().workspace.view.borrow_mut();
            // A linked message keeps its context view; a reload would end it.
            let load_history =
                !view.has_channel_context(&channel_id) && view.begin_history_request(&channel_id);
            let thread_ts = view
                .selected_thread_target()
                .map(|(_, thread_ts)| thread_ts.to_string())
                .filter(|thread_ts| {
                    !view.has_thread_context(&channel_id, thread_ts)
                        && view.begin_thread_history_request()
                });
            (load_history, thread_ts)
        };
        if load_history {
            self.send_command(RuntimeCommand::LoadHistory {
                channel_id: channel_id.clone(),
            });
        }
        if let Some(ts) = thread_ts {
            self.send_command(RuntimeCommand::LoadThread { channel_id, ts });
        }
    }

    fn setup_adaptive_layout(&self) {
        let imp = self.imp();

        imp.thread_resize_handle
            .set_cursor_from_name(Some("col-resize"));
        let initial_width = Rc::new(Cell::new(0.0));
        let initial_split_width = Rc::new(Cell::new(0.0));
        let drag = gtk::GestureDrag::new();
        let weak_window = self.downgrade();
        let drag_initial_width = initial_width.clone();
        let drag_initial_split_width = initial_split_width.clone();
        drag.connect_drag_begin(move |_, _, _| {
            if let Some(window) = weak_window.upgrade() {
                let imp = window.imp();
                let width = imp
                    .thread_resize_handle
                    .parent()
                    .map(|parent| parent.width())
                    .unwrap_or_else(|| {
                        (f64::from(imp.thread_split.width())
                            * imp.thread_split.sidebar_width_fraction())
                            as i32
                    });
                drag_initial_width.set(f64::from(width));
                drag_initial_split_width.set(f64::from(imp.thread_split.width()));
            }
        });
        let weak_window = self.downgrade();
        drag.connect_drag_update(move |_, offset_x, _| {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let split = &window.imp().thread_split;
            // Freeze split_width at drag start: re-reading split.width() live here
            // would feed the relayout triggered by set_sidebar_width_fraction below
            // straight back into this formula, causing the separator to jump/flicker
            // on every pointer-motion tick instead of tracking the cursor smoothly.
            if let Some(fraction) = resized_end_sidebar_fraction(
                initial_width.get(),
                offset_x,
                initial_split_width.get(),
            ) {
                split.set_sidebar_width_fraction(fraction);
            }
        });
        imp.thread_resize_handle.add_controller(drag);

        let keys = gtk::EventControllerKey::new();
        let weak_window = self.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            let offset = match key {
                gtk::gdk::Key::Left => -16.0,
                gtk::gdk::Key::Right => 16.0,
                _ => return glib::Propagation::Proceed,
            };
            let Some(window) = weak_window.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let imp = window.imp();
            let split_width = f64::from(imp.thread_split.width());
            let sidebar_width = imp
                .thread_resize_handle
                .parent()
                .map(|parent| f64::from(parent.width()))
                .unwrap_or(split_width * imp.thread_split.sidebar_width_fraction());
            if let Some(fraction) = resized_end_sidebar_fraction(sidebar_width, offset, split_width)
            {
                imp.thread_split.set_sidebar_width_fraction(fraction);
            }
            glib::Propagation::Stop
        });
        imp.thread_resize_handle.add_controller(keys);

        let workspace_breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            700.0,
            adw::LengthUnit::Sp,
        ));
        workspace_breakpoint.add_setter(
            &imp.workspace_split.get(),
            "collapsed",
            Some(&true.to_value()),
        );
        self.add_breakpoint(workspace_breakpoint);

        let thread_breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            900.0,
            adw::LengthUnit::Sp,
        ));
        thread_breakpoint.add_setter(&imp.thread_split.get(), "collapsed", Some(&true.to_value()));
        thread_breakpoint.add_setter(
            &imp.thread_split.get(),
            "pin-sidebar",
            Some(&false.to_value()),
        );
        thread_breakpoint.add_setter(
            &imp.thread_split.get(),
            "sidebar-width-fraction",
            Some(&1.0_f64.to_value()),
        );
        thread_breakpoint.add_setter(
            &imp.thread_split.get(),
            "max-sidebar-width",
            Some(&1000.0_f64.to_value()),
        );
        thread_breakpoint.add_setter(
            &imp.thread_resize_handle.get(),
            "visible",
            Some(&false.to_value()),
        );
        self.add_breakpoint(thread_breakpoint);
    }

    fn configure_accessibility(&self) {
        let imp = self.imp();
        imp.message_entry
            .update_property(&[gtk::accessible::Property::Label("Message")]);
        imp.thread_entry
            .update_property(&[gtk::accessible::Property::Label("Reply")]);
        imp.thread_resize_handle
            .update_property(&[gtk::accessible::Property::Label("Resize thread pane")]);
        imp.message_search_entry
            .update_property(&[gtk::accessible::Property::Label(
                "Search workspace messages",
            )]);
        imp.huddle_revealer
            .update_property(&[gtk::accessible::Property::Label("Slack huddle controls")]);

        for (button, label) in [
            (&imp.huddle_primary_button, "Huddle action"),
            (&imp.huddle_external_button, "Open huddle in Slack"),
            (&imp.huddle_mute_button, "Mute microphone"),
            (&imp.huddle_camera_button, "Turn camera on"),
            (&imp.huddle_share_button, "Share screen"),
            (&imp.huddle_leave_button, "Leave huddle"),
            (&imp.huddle_dismiss_button, "Dismiss huddle"),
        ] {
            button.update_property(&[gtk::accessible::Property::Label(label)]);
        }

        imp.navigation_toggle_group
            .update_property(&[gtk::accessible::Property::Label(&gettext(
                "Workspace views",
            ))]);
    }

    fn setup_runtime(&self) {
        let imp = self.imp();
        #[cfg(not(test))]
        {
            let (runtime, events) = AppRuntime::start();

            *imp.runtime.borrow_mut() = Some(runtime);
            self.spawn_runtime_event_loop(events, true);
        }
        #[cfg(test)]
        {
            let (runtime, test_runtime, event_rx) = AppRuntime::inert_for_test();
            *imp.runtime.borrow_mut() = Some(runtime);
            *imp.test_runtime.borrow_mut() = Some(test_runtime);
            self.spawn_runtime_event_loop(event_rx, false);
        }
    }

    fn spawn_runtime_event_loop(&self, mut events: RuntimeEventReceiver, report_stop_error: bool) {
        let weak_window = self.downgrade();
        glib::spawn_future_local(async move {
            let mut startup_failed = false;
            let mut events_since_yield = 0_usize;
            let mut patch_batch = Vec::new();
            while let Some(event) = events.recv().await {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                if window.in_destruction() {
                    return;
                }
                startup_failed |= runtime_event_is_start_failure(&event);
                window.handle_drained_runtime_event(event, &mut events, &mut patch_batch);
                events_since_yield += 1;
                if events_since_yield >= UI_EVENT_BATCH_LIMIT {
                    events_since_yield = 0;
                    // Leave a real scheduling gap so GTK can process input, frame
                    // callbacks, and pending redraws before draining more events.
                    glib::timeout_future(Duration::from_millis(1)).await;
                }
            }
            if report_stop_error && !startup_failed {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                if window.in_destruction() {
                    return;
                }
                window.show_session_error("Background runtime stopped");
            }
        });
    }

    fn handle_drained_runtime_event(
        &self,
        event: RuntimeEvent,
        events: &mut RuntimeEventReceiver,
        patch_batch: &mut Vec<WorkspacePatch>,
    ) {
        if !self.imp().request_coordinator.borrow().accepts(&event.meta) {
            crate::debug::log(
                "ui",
                &format!(
                    "RuntimeEventIgnored reason=stale session={:?} request={:?} operation={:?}",
                    event.meta.session, event.meta.request, event.meta.context.operation
                ),
            );
            return;
        }
        let base_revision = self.imp().workspace.workspace_patch_revision();
        match coalesce_runtime_event(event, true, base_revision, events, patch_batch) {
            DrainedRuntimeEvent::Single(event) => self.handle_runtime_event(event, 1),
            DrainedRuntimeEvent::CoalescedWorkspacePatch {
                meta,
                merged: Some(patch),
                patch_count,
            } => self.handle_runtime_event(
                RuntimeEvent {
                    meta,
                    kind: RuntimeEventKind::WorkspacePatch(patch),
                },
                patch_count,
            ),
            DrainedRuntimeEvent::CoalescedWorkspacePatch {
                meta,
                merged: None,
                patch_count,
            } => {
                let started = Instant::now();
                crate::debug::log(
                    "ui",
                    &format!(
                        "WorkspacePatchIgnored reason=stale revision={} coalesced={patch_count}",
                        base_revision.value()
                    ),
                );
                log_performance(started, |elapsed_ms| {
                    format!(
                        "runtime_event operation={:?} coalesced={patch_count} elapsed_ms={:.2}",
                        meta.context.operation, elapsed_ms
                    )
                });
            }
        }
    }

    fn handle_timeline_action(&self, action: crate::timeline_message_widget::TimelineAction) {
        use crate::timeline_message_widget::TimelineAction;
        match action {
            TimelineAction::OpenMedia(item) => self.open_media_viewer(item),
            TimelineAction::OpenThread(ts) => {
                if let Some(channel_id) = self.visible_channel_id() {
                    self.open_thread(&channel_id, &ts);
                }
            }
            TimelineAction::ToggleReaction { ts, name, add } => {
                if let Some(channel_id) = self.visible_channel_id() {
                    let canonical = {
                        let custom = self.imp().custom_emojis.borrow();
                        crate::emoji::EmojiCatalog::new(&custom).canonical_name(&name)
                    };
                    if self.send_command(RuntimeCommand::SetReaction {
                        channel_id,
                        ts,
                        name: canonical.clone(),
                        add,
                        thread_ts: None,
                    }) && add
                    {
                        self.remember_recent_reaction(&canonical);
                    }
                }
            }
            TimelineAction::ForwardMessage(ts) => {
                if let Some(channel_id) = self.visible_channel_id() {
                    self.forward_message(&channel_id, &ts);
                }
            }
            TimelineAction::EditMessage(ts) => {
                self.edit_message_from_menu(ComposerTarget::Message, &ts);
            }
            TimelineAction::DeleteMessage(ts) => {
                if let Some(channel_id) = self.visible_channel_id() {
                    self.confirm_delete_message(&channel_id, &ts);
                }
            }
            TimelineAction::DownloadFile { url, name } => {
                if self.send_command(RuntimeCommand::DownloadAttachment {
                    url,
                    name: name.clone(),
                }) {
                    self.set_status(&format!("Downloading {name}..."));
                }
            }
            TimelineAction::MarkUnread(ts) => {
                if let Some(channel_id) = self.visible_channel_id() {
                    self.mark_conversation_unread(&channel_id, &ts);
                }
            }
            TimelineAction::CopyMessageLink(ts) => {
                if let Some(channel_id) = self.visible_channel_id() {
                    self.copy_message_link(&channel_id, &ts);
                }
            }
            TimelineAction::CopyMessageText(ts) => {
                if let Some(channel_id) = self.visible_channel_id() {
                    self.copy_message_text(&channel_id, &ts);
                }
            }
            TimelineAction::CopyMessageWithMetadata(ts) => {
                if let Some(channel_id) = self.visible_channel_id() {
                    self.copy_message_with_metadata(&channel_id, &ts);
                }
            }
            TimelineAction::MessageUser(user_id) => {
                self.send_command(RuntimeCommand::OpenDirectMessage { user_id });
            }
            TimelineAction::OpenChannel(channel_id) => {
                match self.known_conversation_title(&channel_id) {
                    Some(title) => self.select_conversation(&channel_id, &title),
                    None => self.set_status(&gettext("Conversation is not available.")),
                }
            }
            TimelineAction::ShowChannelDetails(channel_id) => {
                self.show_channel_details_for(&channel_id)
            }
            TimelineAction::OpenLink(uri) => self.open_link(&uri),
            TimelineAction::ShowProfile(user_id) => self.show_profile_dialog(&user_id),
            TimelineAction::ShowUserGroup(group_id) => self.show_user_group_details(&group_id),
            TimelineAction::AutoMarkRead {
                channel_id,
                thread_ts,
                ts,
            } => match thread_ts {
                Some(thread_ts) => {
                    self.mark_thread_read(&channel_id, &thread_ts, &ts);
                }
                None => {
                    if self.imp().read_hold.borrow().holds(&channel_id) {
                        crate::debug::log(
                            "readstate",
                            &format!("auto mark held channel_id={channel_id} ts={ts}"),
                        );
                        return;
                    }
                    self.mark_conversation_read(&channel_id, &ts);
                }
            },
            TimelineAction::ExecuteControlAction { ts, key } => {
                let channel_id = self
                    .visible_channel_id()
                    .filter(|ch| self.find_message(ch, &ts).is_some())
                    .or_else(|| self.selected_thread_target().map(|(ch, _)| ch))
                    .or_else(|| self.visible_channel_id());
                if let Some(channel_id) = channel_id {
                    self.execute_control_action(&channel_id, &ts, key);
                } else {
                    self.refresh_message_rows(&ts);
                }
            }
            TimelineAction::LoadOlder {
                channel_id,
                thread_ts,
            } => self.load_older_messages(&channel_id, thread_ts.as_deref()),
        }
    }

    /// Fetches the page before the oldest loaded message of the shown
    /// conversation or thread, unless that surface moved on, has no older
    /// page, shows a message context window, or already has a load running.
    fn load_older_messages(&self, channel_id: &str, thread_ts: Option<&str>) {
        let cursor = {
            let mut view = self.imp().workspace.view.borrow_mut();
            let cursor = match thread_ts {
                Some(ts) => (view.selected_thread_target() == Some((channel_id, ts))
                    && !view.has_thread_context(channel_id, ts))
                .then(|| view.thread_cursor().map(str::to_owned))
                .flatten(),
                None => (view.visible_channel_id() == Some(channel_id)
                    && !view.has_channel_context(channel_id))
                .then(|| view.channel_cursor(channel_id).map(str::to_owned))
                .flatten(),
            };
            let Some(cursor) = cursor else {
                return;
            };
            let started = match thread_ts {
                Some(_) => view.begin_thread_history_request(),
                None => view.begin_history_request(channel_id),
            };
            if !started {
                return;
            }
            cursor
        };
        if let Some(timeline) = self.surface_timeline(thread_ts.is_some()) {
            timeline.set_loading_older(true);
        }
        let channel_id = channel_id.to_string();
        self.send_command(match thread_ts {
            Some(ts) => RuntimeCommand::LoadOlderThread {
                channel_id,
                ts: ts.to_string(),
                cursor,
            },
            None => RuntimeCommand::LoadOlderHistory { channel_id, cursor },
        });
    }

    /// Clears the older-page spinner once that load finished.
    fn finish_loading_older(&self, channel_id: &str, thread_ts: Option<&str>) {
        if let Some(timeline) = self.surface_timeline(thread_ts.is_some()) {
            timeline.finish_loading_older(channel_id, thread_ts);
        }
    }

    /// Clears the older-page spinner after a failed load and backs off
    /// before the next attempt.
    fn fail_loading_older(&self, channel_id: &str, thread_ts: Option<&str>) {
        if let Some(timeline) = self.surface_timeline(thread_ts.is_some()) {
            timeline.fail_loading_older(channel_id, thread_ts);
        }
    }

    fn surface_timeline(
        &self,
        thread: bool,
    ) -> Option<crate::timeline_message_widget::NativeTimelineView> {
        if thread {
            self.thread_pane().native_timeline_view.borrow().clone()
        } else {
            self.imp().native_timeline_view.borrow().clone()
        }
    }

    fn execute_control_action(
        &self,
        channel_id: &str,
        ts: &str,
        key: crate::rich_message::MessageControlKey,
    ) {
        let Some(message) = self.find_message(channel_id, ts) else {
            self.refresh_message_rows(ts);
            return;
        };
        let Some(control) = message.document.control(key) else {
            self.refresh_message_rows(ts);
            return;
        };
        let Some(action) = control.action().cloned() else {
            self.set_status(&gettext("This action is not available here"));
            self.refresh_message_rows(ts);
            return;
        };
        let service_id = message
            .author
            .bot_id()
            .or(message.bot_id.as_deref())
            .or(message.bot_profile.as_ref().and_then(|p| p.id.as_deref()))
            .unwrap_or_default()
            .to_string();
        let app_id = message
            .author
            .app_id()
            .or(message.app_id.as_deref())
            .or(message
                .bot_profile
                .as_ref()
                .and_then(|p| p.app_id.as_deref()))
            .map(str::to_string);
        let bot_user_id = message
            .bot_profile
            .as_ref()
            .and_then(|p| p.user_id.clone())
            .or(message.user.clone());
        let is_ephemeral = message.is_ephemeral.unwrap_or(false)
            || message.subtype.as_deref() == Some("ephemeral");
        let request = crate::slack::SlackMessageActionRequest {
            channel_id: channel_id.to_string(),
            message_ts: ts.to_string(),
            thread_ts: message.thread_ts.clone(),
            service_id,
            app_id,
            bot_user_id,
            is_ephemeral,
            action,
        };
        let target = MessageRef::new(channel_id, ts.to_string()).ok();
        let control_handle = target.and_then(|t| {
            if let Some(existing) = self
                .imp()
                .message_control_registry
                .borrow()
                .active_control_handle(TimelineSurfaceId::Main, &t, key)
            {
                return Some(existing);
            }
            let keys =
                message_action_control_keys(&message, self.browser_message_actions_available());
            let mut registry = self.imp().message_control_registry.borrow_mut();
            let _ =
                registry.replace_message_with_controls(TimelineSurfaceId::Main, t.clone(), keys);
            registry.active_control_handle(TimelineSurfaceId::Main, &t, key)
        });
        let Some(control_handle) = control_handle else {
            self.set_status(&gettext("This action is not available here"));
            self.refresh_message_rows(ts);
            return;
        };
        if !self
            .imp()
            .message_control_registry
            .borrow_mut()
            .claim(&control_handle)
        {
            self.set_status(&gettext("Action already in progress"));
            return;
        }
        self.set_status(&gettext("Sending action"));
        self.send_command(RuntimeCommand::ExecuteMessageAction {
            request,
            control_handle,
        });
    }

    /// Re-renders message `ts` wherever it is shown, re-enabling its controls.
    fn refresh_message_rows(&self, ts: &str) {
        if let Some(timeline) = self.imp().native_timeline_view.borrow().as_ref() {
            timeline.refresh_message(ts);
        }
        if let Some(timeline) = self.thread_pane().native_timeline_view.borrow().as_ref() {
            timeline.refresh_message(ts);
        }
    }

    /// Ends an action's pending state: frees its handle and re-enables the
    /// buttons of its message.
    fn finish_message_action(
        &self,
        control_handle: &crate::message_handoff::MessageControlHandle,
        completed: bool,
    ) {
        let message = {
            let mut registry = self.imp().message_control_registry.borrow_mut();
            let message = registry.message_for(control_handle);
            if completed {
                registry.complete(control_handle);
            } else {
                registry.release(control_handle);
            }
            message
        };
        if let Some(message) = message {
            self.refresh_message_rows(message.timestamp());
        }
    }

    fn setup_message_view(&self) {
        let native_timeline = crate::timeline_message_widget::NativeTimelineView::new();
        let window_weak = self.downgrade();
        native_timeline.set_on_action(move |action| {
            if let Some(window) = window_weak.upgrade() {
                window.handle_timeline_action(action);
            }
        });
        let viewer = self.create_media_viewer(&native_timeline);
        let secondary_view = crate::secondary_views::SecondaryView::new();
        let window_weak = self.downgrade();
        secondary_view.set_on_action(move |action| {
            if let Some(window) = window_weak.upgrade() {
                window.handle_secondary_action(action);
            }
        });
        viewer
            .surface_stack
            .add_named(secondary_view.widget(), Some("secondary"));
        *self.imp().secondary_view.borrow_mut() = Some(secondary_view);
        self.imp().message_view_box.append(&viewer.surface_stack);
        *self.imp().native_timeline_view.borrow_mut() = Some(native_timeline);
        *self.imp().media_viewer.borrow_mut() = Some(viewer);
        self.setup_media_viewer_callbacks();

        let thread_pane = ThreadPane::new(
            &self.imp().thread_split.get(),
            &self.imp().thread_title.get(),
            &self.imp().thread_view_box.get(),
        );
        *self.imp().thread_pane_controller.borrow_mut() = Some(thread_pane);
        self.connect_is_active_notify(|window| window.sync_timelines_window_active());
        self.sync_timelines_window_active();

        self.show_message_placeholder(&gettext("Select a conversation"));
        self.close_thread_pane();
    }

    /// Auto-read follows focus: timelines only mark while this window is
    /// active, and recheck what is on screen once it is active again.
    fn sync_timelines_window_active(&self) {
        let active = self.is_active();
        let main = self.imp().native_timeline_view.borrow().clone();
        let thread = self.thread_pane().native_timeline_view.borrow().clone();
        for timeline in main.iter().chain(thread.iter()) {
            timeline.set_window_active(active);
        }
    }

    /// Read state changed under the visible timelines (a mark from another
    /// client, a reconnect snapshot, a stale patch): rows already on screen
    /// would never dwell again, so evaluate them afresh.
    fn recheck_visible_reads(&self, main: bool, thread: bool) {
        if main {
            let timeline = self.imp().native_timeline_view.borrow().clone();
            if let Some(timeline) = timeline {
                timeline.recheck_read();
            }
        }
        if thread
            && self
                .imp()
                .workspace
                .view
                .borrow()
                .selected_thread_target()
                .is_some()
        {
            let timeline = self.thread_pane().native_timeline_view.borrow().clone();
            if let Some(timeline) = timeline {
                timeline.recheck_read();
            }
        }
    }

    fn create_media_viewer(
        &self,
        native_timeline: &crate::timeline_message_widget::NativeTimelineView,
    ) -> MediaViewer {
        let surface_stack = gtk::Stack::new();
        surface_stack.set_hexpand(true);
        surface_stack.set_vexpand(true);
        surface_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        surface_stack.add_named(native_timeline.widget(), Some("native_timeline"));

        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.add_css_class("view");
        let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        toolbar.set_margin_top(6);
        toolbar.set_margin_bottom(6);
        toolbar.set_margin_start(6);
        toolbar.set_margin_end(6);

        let close = gtk::Button::from_icon_name("window-close-symbolic");
        close.set_tooltip_text(Some("Close media viewer"));
        let previous_button = gtk::Button::from_icon_name("go-previous-symbolic");
        previous_button.set_tooltip_text(Some("Previous media"));
        let next_button = gtk::Button::from_icon_name("go-next-symbolic");
        next_button.set_tooltip_text(Some("Next media"));
        let title = gtk::Label::new(None);
        title.set_hexpand(true);
        title.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        title.set_xalign(0.0);

        let zoom_out = gtk::Button::from_icon_name("zoom-out-symbolic");
        zoom_out.set_tooltip_text(Some("Zoom out"));
        let zoom_label = gtk::Label::new(Some("100%"));
        zoom_label.set_width_chars(5);
        let zoom_in = gtk::Button::from_icon_name("zoom-in-symbolic");
        zoom_in.set_tooltip_text(Some("Zoom in"));
        let zoom_reset = gtk::Button::from_icon_name("zoom-original-symbolic");
        zoom_reset.set_tooltip_text(Some("Reset zoom"));
        let save = gtk::Button::from_icon_name("document-save-symbolic");
        save.set_tooltip_text(Some("Save media as"));
        let popout_button = gtk::Button::from_icon_name("window-new-symbolic");
        popout_button.set_tooltip_text(Some(&gettext("Open in new window")));

        for widget in [
            close.upcast_ref::<gtk::Widget>(),
            previous_button.upcast_ref(),
            next_button.upcast_ref(),
            title.upcast_ref(),
            zoom_out.upcast_ref(),
            zoom_label.upcast_ref(),
            zoom_in.upcast_ref(),
            zoom_reset.upcast_ref(),
            save.upcast_ref(),
            popout_button.upcast_ref(),
        ] {
            toolbar.append(widget);
        }
        root.append(&toolbar);

        let content_stack = gtk::Stack::new();
        content_stack.set_hexpand(true);
        content_stack.set_vexpand(true);
        content_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        let image_scroller = gtk::ScrolledWindow::new();
        image_scroller.set_hexpand(true);
        image_scroller.set_vexpand(true);
        let image = ViewerImage::new();
        let image_canvas = gtk::CenterBox::new();
        image_canvas.set_orientation(gtk::Orientation::Vertical);
        image_canvas.set_hexpand(true);
        image_canvas.set_vexpand(true);
        image_canvas.set_center_widget(Some(&image.picture));
        image_scroller.set_child(Some(&image_canvas));
        content_stack.add_named(&image_scroller, Some("image"));

        let loading = gtk::Spinner::new();
        loading.set_spinning(true);
        loading.set_halign(gtk::Align::Center);
        loading.set_valign(gtk::Align::Center);
        content_stack.add_named(&loading, Some("loading"));
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&content_stack));
        root.append(&toasts);
        surface_stack.add_named(&root, Some("media"));
        surface_stack.set_visible_child_name("native_timeline");

        self.connect_media_viewer_button(&close, |window| window.close_media_viewer());
        self.connect_media_viewer_button(&previous_button, |window| window.navigate_media(-1));
        self.connect_media_viewer_button(&next_button, |window| window.navigate_media(1));
        self.connect_media_viewer_button(&zoom_out, |window| window.adjust_media_zoom(0.8));
        self.connect_media_viewer_button(&zoom_in, |window| window.adjust_media_zoom(1.25));
        self.connect_media_viewer_button(&zoom_reset, |window| window.reset_media_zoom());
        self.connect_media_viewer_button(&save, |window| window.save_current_media());
        self.connect_media_viewer_button(&popout_button, |window| window.pop_out_media_viewer());

        MediaViewer {
            surface_stack,
            root,
            popout: None,
            close_button: close,
            popout_button,
            toasts,
            saved_files: HashMap::new(),
            content_stack,
            image_scroller,
            image,
            title,
            zoom_label,
            zoom_out_button: zoom_out,
            zoom_in_button: zoom_in,
            zoom_reset_button: zoom_reset,
            previous_button,
            next_button,
            gallery: Vec::new(),
            index: 0,
            zoom: 1.0,
            loaded_path: None,
        }
    }

    fn connect_media_viewer_button<F>(&self, button: &gtk::Button, callback: F)
    where
        F: Fn(&Self) + 'static,
    {
        let weak_window = self.downgrade();
        button.connect_clicked(move |_| {
            if let Some(window) = weak_window.upgrade() {
                callback(&window);
            }
        });
    }

    fn setup_media_viewer_callbacks(&self) {
        let viewer_ref = self.imp().media_viewer.borrow();
        let Some(viewer) = viewer_ref.as_ref() else {
            return;
        };

        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE,
        );
        let weak_window = self.downgrade();
        scroll.connect_scroll(move |_, _, dy| {
            if let Some(window) = weak_window.upgrade() {
                window.adjust_media_zoom(if dy < 0.0 { 1.1 } else { 1.0 / 1.1 });
            }
            glib::Propagation::Stop
        });
        // Before the scroller, which would scroll a zoomed image instead.
        scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
        viewer.image_scroller.add_controller(scroll);

        // The page size follows the viewport. It changes during layout, when
        // no new size may be requested, so refit right after.
        for adjustment in [
            viewer.image_scroller.hadjustment(),
            viewer.image_scroller.vadjustment(),
        ] {
            let weak_window = self.downgrade();
            adjustment.connect_page_size_notify(move |_| {
                let weak_window = weak_window.clone();
                glib::idle_add_local_once(move || {
                    if let Some(window) = weak_window.upgrade() {
                        window.reapply_media_zoom();
                    }
                });
            });
        }

        let drag = gtk::GestureDrag::new();
        let start_pos = Rc::new(Cell::new((0.0, 0.0)));
        let start_pos_begin = start_pos.clone();
        let scroller_begin = viewer.image_scroller.clone();
        drag.connect_drag_begin(move |_, _, _| {
            let h = scroller_begin.hadjustment().value();
            let v = scroller_begin.vadjustment().value();
            start_pos_begin.set((h, v));
        });
        let scroller_update = viewer.image_scroller.clone();
        drag.connect_drag_update(move |_, offset_x, offset_y| {
            let (start_h, start_v) = start_pos.get();
            scroller_update.hadjustment().set_value(start_h - offset_x);
            scroller_update.vadjustment().set_value(start_v - offset_y);
        });
        viewer.image_scroller.add_controller(drag);

        let context_click = gtk::GestureClick::new();
        context_click.set_button(gtk::gdk::BUTTON_SECONDARY);
        let weak_window = self.downgrade();
        context_click.connect_pressed(move |_, _, x, y| {
            if let Some(window) = weak_window.upgrade() {
                window.show_media_context_menu(x, y);
            }
        });
        viewer.content_stack.add_controller(context_click);

        let swipe = gtk::GestureSwipe::new();
        let weak_window = self.downgrade();
        swipe.connect_swipe(move |_, velocity_x, _| {
            if velocity_x.abs() >= 100.0 {
                if let Some(window) = weak_window
                    .upgrade()
                    .filter(|window| !window.media_image_overflows())
                {
                    window.navigate_media(if velocity_x < 0.0 { 1 } else { -1 });
                }
            }
        });
        viewer.content_stack.add_controller(swipe);

        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_window = self.downgrade();
        let surface_stack = viewer.surface_stack.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            // The timeline shares this stack, also while the viewer is
            // popped out, and keeps its own keys.
            let shows_media = surface_stack
                .upgrade()
                .is_some_and(|stack| stack.visible_child_name().as_deref() == Some("media"));
            match weak_window.upgrade() {
                Some(window) if shows_media => window.media_key_pressed(key),
                _ => glib::Propagation::Proceed,
            }
        });
        viewer.surface_stack.add_controller(keys);
    }

    pub(crate) fn open_media_viewer(&self, item: MediaGalleryItem) {
        let mut gallery = {
            let view = self.imp().workspace.view.borrow();
            if view.main_view() == MainMessageView::Files {
                file_media_gallery_items(view.files())
            } else {
                view.last_channel_id()
                    .map(|channel_id| media_gallery_items(view.channel_messages(channel_id)))
                    .unwrap_or_default()
            }
        };
        if !gallery.iter().any(|candidate| candidate.url == item.url) {
            gallery.push(item.clone());
        }
        let index = gallery
            .iter()
            .position(|candidate| candidate.url == item.url)
            .unwrap_or_default();
        let popout = {
            let mut viewer_ref = self.imp().media_viewer.borrow_mut();
            let Some(viewer) = viewer_ref.as_mut() else {
                return;
            };
            viewer.gallery = gallery;
            viewer.index = index;
            viewer.popout.clone()
        };
        if let Some(popout) = popout {
            popout.present();
        } else {
            if let Some(viewer) = self.imp().media_viewer.borrow().as_ref() {
                viewer.surface_stack.set_visible_child_name("media");
            }
            self.imp().message_composer.set_visible(false);
            self.imp().message_status_label.set_visible(false);
        }
        self.load_current_media();
    }

    fn load_current_media(&self) {
        let item = {
            let mut viewer_ref = self.imp().media_viewer.borrow_mut();
            let Some(viewer) = viewer_ref.as_mut() else {
                return;
            };
            let Some(item) = viewer.gallery.get(viewer.index).cloned() else {
                return;
            };
            viewer.title.set_label(&item.name);
            if let Some(popout) = viewer.popout.as_ref() {
                popout.set_title(Some(&item.name));
            }
            viewer.loaded_path = None;
            viewer.image.clear();
            viewer.content_stack.set_visible_child_name("loading");
            for button in [
                &viewer.zoom_out_button,
                &viewer.zoom_in_button,
                &viewer.zoom_reset_button,
            ] {
                button.set_sensitive(false);
            }
            viewer.previous_button.set_sensitive(viewer.index > 0);
            viewer
                .next_button
                .set_sensitive(viewer.index + 1 < viewer.gallery.len());
            item
        };
        self.reset_media_zoom();
        self.set_status("Loading media");
        self.send_command(RuntimeCommand::LoadMedia {
            url: item.url,
            name: item.name,
        });
    }

    fn navigate_media(&self, offset: i32) {
        let changed = {
            let mut viewer_ref = self.imp().media_viewer.borrow_mut();
            let Some(viewer) = viewer_ref.as_mut() else {
                return;
            };
            let next = viewer.index as i32 + offset;
            if next < 0 || next >= viewer.gallery.len() as i32 {
                false
            } else {
                viewer.index = next as usize;
                true
            }
        };
        if changed {
            self.load_current_media();
        }
    }

    fn adjust_media_zoom(&self, factor: f64) {
        if let Some(viewer) = self.imp().media_viewer.borrow_mut().as_mut() {
            if viewer.content_stack.visible_child_name().as_deref() != Some("image") {
                return;
            }
            viewer.zoom = (viewer.zoom * factor).clamp(0.1, 8.0);
            apply_media_zoom(viewer);
        }
    }

    fn reset_media_zoom(&self) {
        if let Some(viewer) = self.imp().media_viewer.borrow_mut().as_mut() {
            viewer.zoom = 1.0;
            apply_media_zoom(viewer);
        }
    }

    fn reapply_media_zoom(&self) {
        if let Some(viewer) = self.imp().media_viewer.borrow().as_ref() {
            if viewer.content_stack.visible_child_name().as_deref() == Some("image") {
                apply_media_zoom(viewer);
            }
        }
    }

    fn active_surface_name(&self) -> &'static str {
        if secondary_kind(self.current_main_view()).is_some() {
            "secondary"
        } else {
            "native_timeline"
        }
    }

    fn close_media_viewer(&self) {
        self.dock_media_viewer();
        self.forget_saved_media();
        if let Some(viewer) = self.imp().media_viewer.borrow().as_ref() {
            viewer.image.clear();
            if let Some(child) = viewer.content_stack.child_by_name("video") {
                if let Ok(video) = child.downcast::<gtk::Video>() {
                    if let Some(stream) = video.media_stream() {
                        stream.pause();
                    }
                    video.set_media_stream(None::<&gtk::MediaStream>);
                    viewer.content_stack.remove(&video);
                }
            }
            viewer
                .surface_stack
                .set_visible_child_name(self.active_surface_name());
        }
        self.imp().message_status_label.set_visible(true);
        self.sync_workspace_chrome();
    }

    fn present_loaded_media(&self, path: PathBuf, mime_type: &str) {
        let mut viewer_ref = self.imp().media_viewer.borrow_mut();
        let Some(viewer) = viewer_ref.as_mut() else {
            return;
        };
        viewer.loaded_path = Some(path.clone());
        if mime_type.starts_with("image/") {
            let image = viewer.image.clone();
            // Released first: an image already decoded shows at once.
            drop(viewer_ref);
            let weak_window = self.downgrade();
            image.load(&path, move |result| {
                if let Some(window) = weak_window.upgrade() {
                    window.viewer_image_ready(result);
                }
            });
            return;
        }

        if let Some(existing) = viewer.content_stack.child_by_name("video") {
            viewer.content_stack.remove(&existing);
        }
        let file = gio::File::for_path(&path);
        let video = gtk::Video::for_file(Some(&file));
        video.set_autoplay(true);
        video.set_loop(false);
        video.set_hexpand(true);
        video.set_vexpand(true);
        let close_click = gtk::GestureClick::new();
        close_click.set_button(gtk::gdk::BUTTON_PRIMARY);
        let weak_window = self.downgrade();
        close_click.connect_released(move |_, presses, _, _| {
            if presses >= 2 {
                if let Some(window) = weak_window.upgrade() {
                    window.close_media_viewer();
                }
            }
        });
        video.add_controller(close_click);
        viewer.content_stack.add_named(&video, Some("video"));
        viewer.content_stack.set_visible_child_name("video");
        viewer.zoom_label.set_label("--");
        self.set_status("Video loaded");
    }

    /// The viewer's image has been decoded, or could not be.
    fn viewer_image_ready(&self, result: Result<(), String>) {
        if let Err(message) = result {
            self.set_status(&format!("Could not display image: {message}"));
            return;
        }
        {
            let mut viewer_ref = self.imp().media_viewer.borrow_mut();
            let Some(viewer) = viewer_ref.as_mut() else {
                return;
            };
            viewer.content_stack.set_visible_child_name("image");
            for button in [
                &viewer.zoom_out_button,
                &viewer.zoom_in_button,
                &viewer.zoom_reset_button,
            ] {
                button.set_sensitive(true);
            }
            apply_media_zoom(viewer);
        }
        self.set_status("Image loaded");
    }

    /// Applies the mark to the window's ledger copy for zero-latency UI; the
    /// runtime routes the same mutation through the coordinator, which
    /// persists it, publishes it to every window and then tells Slack.
    fn mark_conversation_read(&self, channel_id: &str, ts: &str) {
        let mut read_states = self.imp().workspace.read_states.borrow_mut();
        let existing_last_read = read_states
            .get(channel_id)
            .and_then(|state| state.last_read.clone());
        let advanced = read_states
            .update(channel_id, |state| state.mark_read(ts))
            .is_some();
        drop(read_states);
        crate::debug::log(
            "readstate",
            &format!(
                "mark_conversation_read channel_id={channel_id} ts={ts} existing_last_read={existing_last_read:?} advanced={advanced}"
            ),
        );
        if !advanced {
            return;
        }
        self.send_command(RuntimeCommand::MarkConversationRead {
            channel_id: channel_id.to_string(),
            ts: ts.to_string(),
        });
        self.queue_ui_invalidations(UiInvalidations::SIDEBAR);
        self.queue_unread_separator_refresh();
    }

    /// `seen_ts` is the newest message on screen; the thread is only marked
    /// once that covers the catalog's latest reply.
    fn mark_thread_read(&self, channel_id: &str, thread_ts: &str, seen_ts: &str) {
        let (advanced, target_ts) = {
            let mut threads = self.imp().workspace.threads.borrow_mut();
            let advanced = threads.mark_read(channel_id, thread_ts, seen_ts);
            let target_ts = threads
                .get(channel_id, thread_ts)
                .and_then(|r| r.last_read.clone())
                .unwrap_or_else(|| thread_ts.to_string());
            (advanced, target_ts)
        };
        crate::debug::log(
            "readstate",
            &format!(
                "mark_thread_read channel_id={channel_id} thread_ts={thread_ts} seen_ts={seen_ts} advanced={advanced}"
            ),
        );
        if !advanced {
            return;
        }
        self.refresh_threads_badge();
        self.send_command(RuntimeCommand::MarkThreadRead {
            channel_id: channel_id.to_string(),
            thread_ts: thread_ts.to_string(),
            target_ts: Some(target_ts),
        });
        self.queue_ui_invalidations(UiInvalidations::SIDEBAR);
        self.queue_unread_separator_refresh();
    }

    /// Deferred so row rebuilds never run inside the timeline callback
    /// that marked the message read.
    fn queue_unread_separator_refresh(&self) {
        let weak_window = self.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(window) = weak_window.upgrade() {
                window.refresh_unread_separators();
            }
        });
    }

    /// Makes `message_ts` the first unread message and holds auto-read for
    /// this conversation until another one is selected. Bold immediately;
    /// the coordinator derives the badge from history.
    fn mark_conversation_unread(&self, channel_id: &str, message_ts: &str) {
        let Some(ts) = crate::models::slack_timestamp_just_before(message_ts) else {
            return;
        };
        self.imp().read_hold.borrow_mut().hold(channel_id);
        let ts = ts.as_str();
        let changed = self
            .imp()
            .workspace
            .read_states
            .borrow_mut()
            .update(channel_id, |state| state.mark_unread(ts, Vec::new()))
            .is_some();
        if !changed {
            return;
        }
        self.send_command(RuntimeCommand::MarkConversationUnread {
            channel_id: channel_id.to_string(),
            ts: ts.to_string(),
        });
        self.queue_ui_invalidations(UiInvalidations::SIDEBAR | UiInvalidations::MAIN);
        self.queue_unread_separator_refresh();
    }

    fn setup_sidebar_list(&self) {
        self.ensure_composer_format_control_css();
        let factory = {
            let weak_for_emojis = self.downgrade();
            let weak_for_menu = self.downgrade();
            crate::sidebar_widgets::build_sidebar_factory(
                move || {
                    weak_for_emojis
                        .upgrade()
                        .map(|window| std::sync::Arc::clone(&window.imp().custom_emojis.borrow()))
                        .unwrap_or_default()
                },
                move |row, channel_id, pointing_to| {
                    weak_for_menu.upgrade().and_then(|window| {
                        window.show_sidebar_context_menu(row, channel_id, pointing_to)
                    })
                },
            )
        };

        let store = sidebar_list_store();
        let selection = gtk::SingleSelection::new(Some(store));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);
        selection.set_selected(gtk::INVALID_LIST_POSITION);

        let imp = self.imp();
        imp.conversation_list.set_factory(Some(&factory));
        imp.conversation_list.set_model(Some(&selection));

        let weak_window = self.downgrade();
        imp.conversation_list.connect_activate(move |_, position| {
            if let Some(window) = weak_window.upgrade() {
                window.activate_sidebar_item(position);
            }
        });
    }

    fn setup_callbacks(&self) {
        let imp = self.imp();

        clear_stale_upload_staging(&self.imp().drafts.borrow());
        self.setup_window_actions();
        self.setup_canvas_tabs();
        self.connect_widget(&imp.message_title_button.get(), |window| {
            window.open_message_title_profile()
        });
        let edit_cancel_controller = gtk::EventControllerKey::new();
        edit_cancel_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_window = self.downgrade();
        edit_cancel_controller.connect_key_pressed(move |_, key, _, state| {
            let Some(window) = weak_window.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if message_edit_key_action(key, state, false, window.message_edit_is_active())
                == MessageEditKeyAction::Cancel
            {
                window.cancel_message_edit();
                glib::Propagation::Stop
            } else if key == gtk::gdk::Key::Escape
                && !state.intersects(
                    gtk::gdk::ModifierType::CONTROL_MASK
                        | gtk::gdk::ModifierType::ALT_MASK
                        | gtk::gdk::ModifierType::SUPER_MASK,
                )
            {
                let completion_open = window
                    .composer_completion(ComposerTarget::Message)
                    .borrow()
                    .as_ref()
                    .is_some_and(|c| c.popover.is_visible())
                    || window
                        .composer_completion(ComposerTarget::Thread)
                        .borrow()
                        .as_ref()
                        .is_some_and(|c| c.popover.is_visible());
                if completion_open {
                    return glib::Propagation::Proceed;
                }
                if window.imp().thread_split.shows_sidebar()
                    && is_focus_in_conversation_or_thread(&window)
                {
                    window.close_thread();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            } else {
                glib::Propagation::Proceed
            }
        });
        self.add_controller(edit_cancel_controller);
        self.connect_close_request(|window| {
            if window.message_edit_submission_pending() {
                window.set_status(&gettext("Wait for the edited message to finish saving."));
                return glib::Propagation::Stop;
            }
            window.flush_persistent_state();
            if window.media_popped_out() {
                window.close_media_viewer();
            }
            glib::Propagation::Proceed
        });
        self.connect_widget(&imp.connect_button.get(), |window| window.start_auth());
        let weak_window = self.downgrade();
        imp.navigation_toggle_group
            .connect_active_name_notify(move |group| {
                if let Some(window) = weak_window.upgrade() {
                    window.navigation_toggle_changed(group);
                }
            });
        for target in [ComposerTarget::Message, ComposerTarget::Thread] {
            self.connect_widget(&self.literal_send_button(target), move |window| {
                window.submit_composer_as(target, true);
            });
        }
        self.connect_widget(&imp.send_button.get(), |window| {
            window.post_current_message()
        });
        self.connect_widget(&imp.upload_button.get(), |window| {
            window.choose_file_for_upload(ComposerTarget::Message)
        });
        self.connect_widget(&imp.thread_upload_button.get(), |window| {
            window.choose_file_for_upload(ComposerTarget::Thread)
        });
        self.connect_widget(&imp.thread_send_button.get(), |window| {
            window.post_thread_reply()
        });
        self.connect_widget(&imp.close_thread_button.get(), |window| {
            window.close_thread()
        });
        self.connect_widget(&imp.huddle_primary_button.get(), |window| {
            window.activate_huddle_primary_action()
        });
        self.connect_widget(&imp.huddle_external_button.get(), |window| {
            window.open_active_huddle_externally()
        });
        self.connect_widget(&imp.huddle_mute_button.get(), |window| {
            window.toggle_huddle_mute()
        });
        self.connect_widget(&imp.huddle_camera_button.get(), |window| {
            window.toggle_huddle_camera()
        });
        self.connect_widget(&imp.huddle_share_button.get(), |window| {
            window.toggle_huddle_screen_share()
        });
        self.connect_widget(&imp.huddle_leave_button.get(), |window| {
            window.send_command(RuntimeCommand::Huddle(HuddleCommand::Leave));
        });
        self.connect_widget(&imp.huddle_dismiss_button.get(), |window| {
            window.dismiss_huddle()
        });

        for target in COMPOSER_TARGETS {
            self.ensure_composer_format_tags(target);
            self.setup_composer_toolbar(target);
            self.setup_composer_completion(target);
        }

        let weak_window = self.downgrade();
        imp.browser_session_check.connect_toggled(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.update_auth_mode_ui();
            }
        });

        let weak_window = self.downgrade();
        imp.browser_session_howto_link
            .connect_activate_link(move |button| {
                if let Some(window) = weak_window.upgrade() {
                    window.open_external_link(button.uri().as_str());
                }
                glib::Propagation::Stop
            });

        let weak_window = self.downgrade();
        imp.sidebar_filter_entry.connect_search_changed(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.schedule_sidebar_filter();
            }
        });

        let weak_window = self.downgrade();
        imp.sidebar_unread_filter_switch
            .connect_active_notify(move |_| {
                if let Some(window) = weak_window.upgrade() {
                    window.queue_ui_invalidations(UiInvalidations::SIDEBAR);
                }
            });

        self.connect_text_view_send_shortcut(&imp.message_entry.get(), |window| {
            window.post_current_message()
        });
        self.connect_text_view_send_shortcut(&imp.thread_entry.get(), |window| {
            window.post_thread_reply()
        });
        self.connect_image_paste(&imp.message_entry.get(), false);
        self.connect_image_paste(&imp.thread_entry.get(), true);
        self.connect_conversation_pane_image_paste();

        for buffer in [imp.message_entry.buffer(), imp.thread_entry.buffer()] {
            let weak_window = self.downgrade();
            buffer.connect_changed(move |_| {
                if let Some(window) = weak_window.upgrade() {
                    window.schedule_draft_save();
                }
            });
        }

        let weak_window = self.downgrade();
        imp.message_search_entry.connect_activate(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.search_messages();
            }
        });
        // Enter starts a search; once results are showing, edits refine them
        // after the entry's debounce delay.
        imp.message_search_entry
            .set_search_delay(SEARCH_REFINE_DELAY_MS);
        let weak_window = self.downgrade();
        imp.message_search_entry
            .connect_search_changed(move |entry| {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                let query = entry.text().trim().to_string();
                if window.current_main_view() == MainMessageView::Search
                    && !query.is_empty()
                    && *window.imp().search_query.borrow() != query
                {
                    window.search_messages();
                }
            });

        for dropdown in [
            &imp.search_type_dropdown,
            &imp.search_from_dropdown,
            &imp.search_in_dropdown,
            &imp.search_date_dropdown,
        ] {
            let weak_window = self.downgrade();
            dropdown.connect_selected_notify(move |_| {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                let imp = window.imp();
                if imp.updating_search_filters.get() {
                    return;
                }
                // Message filters mean nothing for a local name search.
                let local = crate::secondary_views::SearchScope::from_index(
                    imp.search_type_dropdown.selected(),
                )
                .is_local();
                for dropdown in [
                    &imp.search_from_dropdown,
                    &imp.search_in_dropdown,
                    &imp.search_date_dropdown,
                ] {
                    dropdown.set_sensitive(!local);
                }
                let searching = local
                    || !imp.message_search_entry.text().trim().is_empty()
                    || !window.current_search_filters().is_empty();
                if searching {
                    window.search_messages();
                }
            });
        }

        imp.message_search_bar
            .connect_entry(&imp.message_search_entry.get());
        let weak_window = self.downgrade();
        imp.message_search_button.connect_toggled(move |button| {
            if let Some(window) = weak_window.upgrade() {
                window.set_workspace_search_visible(button.is_active());
            }
        });

        let weak_window = self.downgrade();
        imp.message_search_bar
            .connect_search_mode_enabled_notify(move |search_bar| {
                if let Some(window) = weak_window.upgrade() {
                    let button = window.imp().message_search_button.get();
                    if button.is_active() != search_bar.is_search_mode() {
                        button.set_active(search_bar.is_search_mode());
                    }
                }
            });

        let weak_window = self.downgrade();
        imp.thread_split.connect_show_sidebar_notify(move |split| {
            if !split.shows_sidebar() {
                if let Some(window) = weak_window.upgrade() {
                    if window.selected_thread_ts().is_some() {
                        window.close_thread();
                    }
                }
            }
        });
    }

    fn setup_settings(&self) {
        let settings = load_application_settings();
        self.restore_window_state(&settings);
        *self.imp().drafts.borrow_mut() = DraftSettings::new(settings.clone()).load();
        let (workspace_id, channel_id) = settings
            .value(config::LAST_CONVERSATION_KEY)
            .get::<(String, String)>()
            .unwrap_or_default();
        *self.imp().pending_last_conversation.borrow_mut() =
            LastConversation::new(&workspace_id, &channel_id);
        let weak_window = self.downgrade();
        settings.connect_changed(None, move |_, key| {
            if attention_settings::is_attention_setting(key) {
                if let Some(window) = weak_window.upgrade() {
                    window.sync_attention_preferences();
                }
            }
        });
        *self.imp().settings.borrow_mut() = Some(settings);
        self.sync_attention_preferences();
    }

    fn restore_window_state(&self, settings: &gio::Settings) {
        self.set_default_size(
            settings.int(config::WINDOW_WIDTH_KEY),
            settings.int(config::WINDOW_HEIGHT_KEY),
        );
        if settings.boolean(config::WINDOW_MAXIMIZED_KEY) {
            self.maximize();
        }
    }

    fn save_window_state(&self) {
        let Some(settings) = self.imp().settings.borrow().as_ref().cloned() else {
            return;
        };
        let (width, height) = self.default_size();
        for result in [
            settings.set_int(config::WINDOW_WIDTH_KEY, width),
            settings.set_int(config::WINDOW_HEIGHT_KEY, height),
            settings.set_boolean(config::WINDOW_MAXIMIZED_KEY, self.is_maximized()),
        ] {
            if let Err(error) = result {
                crate::debug::log("settings", &format!("WindowStateSaveFailed error={error}"));
            }
        }
    }

    fn persist_last_conversation(&self, conversation: Option<&LastConversation>) {
        let Some(settings) = self.imp().settings.borrow().as_ref().cloned() else {
            return;
        };
        let value = conversation
            .map(LastConversation::to_settings_value)
            .unwrap_or_default();
        if let Err(error) = settings.set_value(config::LAST_CONVERSATION_KEY, &value.to_variant()) {
            crate::debug::log(
                "settings",
                &format!("LastConversationSaveFailed error={error}"),
            );
        }
    }

    fn save_selected_conversation(&self) {
        let workspace_id = self.imp().workspace_id.borrow().clone();
        let channel_id = self.selected_channel_id();
        let Some(conversation) = workspace_id
            .as_deref()
            .zip(channel_id.as_deref())
            .and_then(|(workspace_id, channel_id)| LastConversation::new(workspace_id, channel_id))
        else {
            return;
        };
        self.persist_last_conversation(Some(&conversation));
    }

    fn clear_last_conversation(&self) {
        self.imp().pending_last_conversation.borrow_mut().take();
        self.persist_last_conversation(None);
    }

    fn validate_last_conversation_workspace(&self) {
        let pending = self.imp().pending_last_conversation.borrow().clone();
        let workspace_id = self.imp().workspace_id.borrow().clone();
        if pending
            .as_ref()
            .zip(workspace_id.as_deref())
            .is_some_and(|(pending, workspace_id)| pending.workspace_id != workspace_id)
        {
            self.clear_last_conversation();
        }
    }

    fn restore_last_conversation(&self, authoritative: bool, explicit_intent_opened: bool) {
        let Some(pending) = self.imp().pending_last_conversation.borrow().clone() else {
            return;
        };
        let workspace_id = self.imp().workspace_id.borrow().clone();
        let selected_channel_id = self.selected_channel_id();
        let decision = {
            let conversations = self.imp().workspace.conversations.borrow();
            last_conversation_restore_decision(
                &pending,
                workspace_id.as_deref(),
                selected_channel_id.as_deref(),
                authoritative,
                explicit_intent_opened,
                conversations.iter(),
            )
        };
        match decision {
            LastConversationRestoreDecision::Wait => {}
            LastConversationRestoreDecision::Select(channel_id) => {
                self.imp().pending_last_conversation.borrow_mut().take();
                let title = self.conversation_title(&channel_id);
                self.select_conversation(&channel_id, &title);
            }
            LastConversationRestoreDecision::Discard => self.clear_last_conversation(),
            LastConversationRestoreDecision::Superseded => {
                self.imp().pending_last_conversation.borrow_mut().take();
                if selected_channel_id.is_some() {
                    self.save_selected_conversation();
                } else {
                    self.persist_last_conversation(None);
                }
            }
        }
    }

    fn activate_pending_navigation_intents(&self) -> bool {
        let notification_opened = self.activate_pending_notification_target();
        let slack_uri_opened = self.activate_pending_slack_uris();
        notification_opened || slack_uri_opened
    }

    fn draft_channel_ids(&self) -> HashSet<String> {
        self.imp()
            .workspace_id
            .borrow()
            .as_deref()
            .map(|workspace_id| self.imp().drafts.borrow().channel_ids(workspace_id))
            .unwrap_or_default()
    }

    fn draft_key(&self, channel_id: &str, thread_ts: Option<&str>) -> Option<DraftKey> {
        let workspace_id = self.imp().workspace_id.borrow().clone()?;
        Some(DraftKey::new(&workspace_id, channel_id, thread_ts))
    }

    fn schedule_draft_save(&self) {
        if self.visible_channel_id().is_none() {
            return;
        }
        let generation = self.imp().draft_save_generation.get().saturating_add(1);
        self.imp().draft_save_generation.set(generation);
        let weak_window = self.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            if window.imp().draft_save_generation.get() == generation {
                window.save_current_drafts();
            }
        });
    }

    fn schedule_sidebar_filter(&self) {
        let generation = self.imp().sidebar_filter_generation.get().saturating_add(1);
        self.imp().sidebar_filter_generation.set(generation);
        let weak_window = self.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(90), move || {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            if window.imp().sidebar_filter_generation.get() == generation {
                window.queue_ui_invalidations(UiInvalidations::SIDEBAR);
            }
        });
    }

    fn schedule_picker_filter(&self) {
        let generation = self.imp().picker_filter_generation.get().saturating_add(1);
        self.imp().picker_filter_generation.set(generation);
        let weak_window = self.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(90), move || {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            if window.imp().picker_filter_generation.get() == generation {
                window.queue_ui_invalidations(UiInvalidations::PICKER);
            }
        });
    }

    fn message_edit_submission_pending(&self) -> bool {
        self.imp()
            .message_edit
            .borrow()
            .as_ref()
            .is_some_and(|edit| edit.submitted)
    }

    fn flush_current_drafts(&self) -> bool {
        if self.message_edit_submission_pending() {
            self.set_status(&gettext("Wait for the edited message to finish saving."));
            record_test_message_edit_state(self, "navigation-blocked");
            return false;
        }
        self.exit_message_edit(None, "abandoned");
        let generation = self.imp().draft_save_generation.get().saturating_add(1);
        self.imp().draft_save_generation.set(generation);
        self.save_current_drafts();
        true
    }

    pub(crate) fn flush_persistent_state(&self) {
        let _ = self.flush_current_drafts();
        self.save_selected_conversation();
        self.save_window_state();
    }

    fn save_current_drafts(&self) {
        let changed = self.update_current_drafts();
        if draft_persist_required(changed, self.imp().draft_persist_pending.get()) {
            self.persist_drafts();
        }
    }

    fn update_current_drafts(&self) -> bool {
        let Some(channel_id) = self.visible_channel_id() else {
            return false;
        };
        let Some(channel_key) = self.draft_key(&channel_id, None) else {
            return false;
        };
        let thread_key = self
            .selected_thread_ts()
            .and_then(|thread_ts| self.draft_key(&channel_id, Some(&thread_ts)));
        let message_text = if self.message_edit_target() == Some(ComposerTarget::Message) {
            String::new()
        } else {
            self.composer_draft_storage(ComposerTarget::Message)
        };
        let thread_text = if self.message_edit_target() == Some(ComposerTarget::Thread) {
            String::new()
        } else {
            self.composer_draft_storage(ComposerTarget::Thread)
        };
        {
            let mut drafts = self.imp().drafts.borrow_mut();
            let mut changed = drafts.upsert(channel_key, &message_text);
            if let Some(thread_key) = thread_key {
                changed |= drafts.upsert(thread_key, &thread_text);
            }
            changed
        }
    }

    fn persist_drafts(&self) {
        let Some(settings) = self.imp().settings.borrow().clone() else {
            return;
        };
        if let Err(error) = DraftSettings::new(settings).save(&self.imp().drafts.borrow()) {
            self.imp().draft_persist_pending.set(true);
            crate::debug::log("drafts", &format!("failed to persist drafts: {error}"));
            return;
        }
        self.imp().draft_persist_pending.set(false);
    }

    fn schedule_draft_persist(&self) {
        self.imp().draft_persist_pending.set(true);
        let weak_window = self.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(window) = weak_window.upgrade() {
                if window.imp().draft_persist_pending.get() {
                    window.persist_drafts();
                }
            }
        });
    }

    fn restore_channel_draft(&self, channel_id: &str) {
        let text = self
            .draft_key(channel_id, None)
            .and_then(|key| {
                self.imp()
                    .drafts
                    .borrow()
                    .get(&key)
                    .map(ToString::to_string)
            })
            .unwrap_or_default();
        if let Some(draft) = decode_rich_composer_draft(&text) {
            self.set_composer_rich_draft(ComposerTarget::Message, &draft);
        } else {
            self.set_composer_canonical_text(ComposerTarget::Message, &text);
        }
        self.sync_composer_submission_state(ComposerTarget::Message, channel_id, None);
    }

    fn restore_thread_draft(&self, channel_id: &str, thread_ts: &str) {
        let text = self
            .draft_key(channel_id, Some(thread_ts))
            .and_then(|key| {
                self.imp()
                    .drafts
                    .borrow()
                    .get(&key)
                    .map(ToString::to_string)
            })
            .unwrap_or_default();
        if let Some(draft) = decode_rich_composer_draft(&text) {
            self.set_composer_rich_draft(ComposerTarget::Thread, &draft);
        } else {
            self.set_composer_canonical_text(ComposerTarget::Thread, &text);
        }
        self.sync_composer_submission_state(ComposerTarget::Thread, channel_id, Some(thread_ts));
    }

    fn sync_composer_submission_state(
        &self,
        target: ComposerTarget,
        channel_id: &str,
        thread_ts: Option<&str>,
    ) {
        let Some(key) = self.draft_key(channel_id, thread_ts) else {
            self.set_composer_submission_sensitive(target, true);
            self.reset_composer_upload_progress(target);
            return;
        };
        let post_pending = self.imp().pending_sent_drafts.borrow().contains_key(&key);
        let upload_pending = self.imp().pending_upload_drafts.borrow().contains_key(&key);
        self.set_composer_submission_sensitive(target, !post_pending && !upload_pending);
        if upload_pending {
            let progress = self.composer_upload_progress(target);
            progress.set_visible(true);
            progress.set_text(Some("Uploading"));
        } else {
            self.reset_composer_upload_progress(target);
        }
    }

    fn remember_submitted_draft(
        &self,
        channel_id: &str,
        thread_ts: Option<&str>,
        text: &str,
    ) -> bool {
        let Some(key) = self.draft_key(channel_id, thread_ts) else {
            return false;
        };
        record_draft_submission(&mut self.imp().pending_sent_drafts.borrow_mut(), key, text)
    }

    fn discard_submitted_draft(&self, channel_id: &str, thread_ts: Option<&str>) {
        if let Some(key) = self.draft_key(channel_id, thread_ts) {
            self.imp().pending_sent_drafts.borrow_mut().remove(&key);
        }
    }

    fn complete_submitted_draft(&self, channel_id: &str, thread_ts: Option<&str>) {
        let Some(key) = self.draft_key(channel_id, thread_ts) else {
            return;
        };
        let Some(submitted) = self.imp().pending_sent_drafts.borrow_mut().remove(&key) else {
            return;
        };

        let current_key = self.visible_channel_id().and_then(|visible_channel_id| {
            let visible_thread_ts = thread_ts.and_then(|_| self.selected_thread_ts());
            self.draft_key(&visible_channel_id, visible_thread_ts.as_deref())
        });
        let current_text = (current_key.as_ref() == Some(&key)).then(|| {
            if thread_ts.is_some() {
                self.composer_draft_storage(ComposerTarget::Thread)
            } else {
                self.composer_draft_storage(ComposerTarget::Message)
            }
        });
        let stored_text = self
            .imp()
            .drafts
            .borrow()
            .get(&key)
            .map(ToString::to_string);
        if !submitted_draft_matches(current_text.as_deref(), stored_text.as_deref(), &submitted) {
            return;
        }

        let stored_matches = stored_text.is_some_and(|text| text.trim() == submitted);
        if stored_matches && self.imp().drafts.borrow_mut().remove(&key) {
            self.schedule_draft_persist();
        }
        if current_key.as_ref() == Some(&key) {
            if thread_ts.is_some() {
                self.set_composer_canonical_text(ComposerTarget::Thread, "");
            } else {
                self.set_composer_canonical_text(ComposerTarget::Message, "");
            }
        }
    }

    fn complete_upload_draft(
        &self,
        channel_id: &str,
        thread_ts: Option<&str>,
        submitted: Option<&str>,
    ) {
        let Some(submitted) = submitted else {
            return;
        };
        let Some(submitted_draft) = decode_rich_composer_draft(submitted) else {
            return;
        };
        let Some(key) = self.draft_key(channel_id, thread_ts) else {
            return;
        };
        let current_target_matches = self.visible_channel_id().as_deref() == Some(channel_id)
            && thread_ts
                .is_none_or(|thread_ts| self.selected_thread_ts().as_deref() == Some(thread_ts));
        let target = if thread_ts.is_some() {
            ComposerTarget::Thread
        } else {
            ComposerTarget::Message
        };
        let current_draft = current_target_matches.then(|| self.composer_rich_draft(target));
        let current_text = current_draft.as_ref().map(encode_rich_composer_draft);
        let stored_text = self
            .imp()
            .drafts
            .borrow()
            .get(&key)
            .map(ToString::to_string);

        if current_text
            .as_deref()
            .is_some_and(|text| text.trim() == submitted)
        {
            if stored_text.is_some_and(|text| text.trim() == submitted)
                && self.imp().drafts.borrow_mut().remove(&key)
            {
                self.schedule_draft_persist();
            }
            self.set_composer_canonical_text(target, "");
            return;
        }

        if let Some(mut current_draft) = current_draft {
            if remove_submitted_attachments(&mut current_draft, &submitted_draft) {
                self.set_composer_attachments(target, current_draft.attachments);
                self.save_current_drafts();
            }
            return;
        }

        let Some(mut stored_draft) = stored_text.as_deref().and_then(decode_rich_composer_draft)
        else {
            return;
        };
        if remove_submitted_attachments(&mut stored_draft, &submitted_draft) {
            let updated =
                if stored_draft.text.trim().is_empty() && stored_draft.attachments.is_empty() {
                    String::new()
                } else {
                    encode_rich_composer_draft(&stored_draft)
                };
            if self.imp().drafts.borrow_mut().upsert(key, &updated) {
                self.schedule_draft_persist();
            }
        }
    }

    fn setup_window_actions(&self) {
        self.add_window_action("sign-out", |window| {
            window.send_session_command(RuntimeCommand::SignOut);
        });
        self.add_window_action("switch-conversation", |window| {
            window.show_conversation_switcher()
        });
        self.add_window_action("change-status", |window| window.show_change_status_dialog());
        self.add_window_action("new-message", |window| window.show_new_message_picker());
        self.add_window_action("new-channel", |window| window.show_new_channel_dialog());
        self.add_window_action("go-back", |window| window.go_back());
        self.add_window_action("go-forward", |window| window.go_forward());
        self.setup_back_history_menu();
        self.add_window_action("search-workspace", |window| window.focus_workspace_search());
        self.add_window_action("show-messages", |window| window.show_messages());
        self.add_window_action("show-files", |window| window.show_files());
        self.add_window_action("show-later", |window| window.show_later());
        self.add_window_action("refresh-conversations", |window| {
            window.refresh_conversations()
        });
        self.add_window_action("focus-composer", |window| window.focus_composer());
        self.add_window_action("upload-file", |window| {
            let target = if window.thread_pane().is_open() {
                ComposerTarget::Thread
            } else {
                ComposerTarget::Message
            };
            window.choose_file_for_upload(target);
        });
        self.add_window_action("close-thread", |window| window.close_thread());

        let shortcut_controller = gtk::ShortcutController::new();
        shortcut_controller.set_scope(gtk::ShortcutScope::Global);
        for shortcut in WINDOW_SHORTCUTS {
            for accelerator in shortcut.accelerators {
                let trigger = gtk::ShortcutTrigger::parse_string(accelerator)
                    .expect("window shortcut accelerator should be valid");
                let action = gtk::NamedAction::new(shortcut.action);
                shortcut_controller.add_shortcut(gtk::Shortcut::new(Some(trigger), Some(action)));
            }
        }
        self.add_controller(shortcut_controller);

        if let Some(application) = self.application() {
            for shortcut in WINDOW_SHORTCUTS {
                application.set_accels_for_action(shortcut.action, shortcut.accelerators);
            }
        }
    }

    fn add_window_action<F>(&self, name: &str, callback: F)
    where
        F: Fn(&Self) + 'static,
    {
        let action = gio::SimpleAction::new(name, None);
        let weak_window = self.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(window) = weak_window.upgrade() {
                callback(&window);
            }
        });
        self.add_action(&action);
    }

    fn connect_widget<W, F>(&self, widget: &W, callback: F)
    where
        W: IsA<gtk::Button>,
        F: Fn(&Self) + 'static,
    {
        let weak_window = self.downgrade();
        widget.connect_clicked(move |_| {
            if let Some(window) = weak_window.upgrade() {
                callback(&window);
            }
        });
    }

    fn connect_text_view_send_shortcut<F>(&self, text_view: &gtk::TextView, callback: F)
    where
        F: Fn(&Self) + 'static,
    {
        let controller = gtk::EventControllerKey::new();
        let weak_window = self.downgrade();
        controller.connect_key_pressed(move |_, key, _, state| {
            if text_view_enter_action(key, state) == TextViewEnterAction::Send {
                if let Some(window) = weak_window.upgrade() {
                    callback(&window);
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        text_view.add_controller(controller);
    }

    fn composer_text_view(&self, target: ComposerTarget) -> gtk::TextView {
        match target {
            ComposerTarget::Message => self.imp().message_entry.get(),
            ComposerTarget::Thread => self.imp().thread_entry.get(),
        }
    }

    fn composer_scrolled_window(&self, target: ComposerTarget) -> gtk::ScrolledWindow {
        match target {
            ComposerTarget::Message => self.imp().message_scrolled_window.get(),
            ComposerTarget::Thread => self.imp().thread_scrolled_window.get(),
        }
    }

    fn composer_pane(&self, target: ComposerTarget) -> gtk::Box {
        match target {
            ComposerTarget::Message => self.imp().message_pane.get(),
            ComposerTarget::Thread => self.imp().thread_pane.get(),
        }
    }

    fn composer_placeholder(&self, target: ComposerTarget) -> gtk::Label {
        match target {
            ComposerTarget::Message => self.imp().message_placeholder.get(),
            ComposerTarget::Thread => self.imp().thread_placeholder.get(),
        }
    }

    fn setup_composer_cards(&self) {
        self.setup_composer_card(ComposerTarget::Message);
        self.setup_composer_card(ComposerTarget::Thread);
        self.setup_composer_height_cap();
        let weak_window = self.downgrade();
        self.imp().message_title.connect_title_notify(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.refresh_composer_placeholders();
            }
        });
        self.refresh_composer_placeholders();
    }

    fn setup_composer_card(&self, target: ComposerTarget) {
        let imp = self.imp();
        let (toggle, revealer, emoji, mention) = match target {
            ComposerTarget::Message => (
                imp.message_format_toggle.get(),
                imp.message_format_revealer.get(),
                imp.message_emoji_button.get(),
                imp.message_mention_button.get(),
            ),
            ComposerTarget::Thread => (
                imp.thread_format_toggle.get(),
                imp.thread_format_revealer.get(),
                imp.thread_emoji_button.get(),
                imp.thread_mention_button.get(),
            ),
        };
        toggle
            .bind_property("active", &revealer, "reveal-child")
            .sync_create()
            .build();
        toggle.update_property(&[gtk::accessible::Property::Label(&gettext("Formatting"))]);
        emoji.update_property(&[gtk::accessible::Property::Label(&gettext("Emoji"))]);
        mention.update_property(&[gtk::accessible::Property::Label(&gettext("Mention"))]);

        let weak_window = self.downgrade();
        emoji.connect_clicked(move |button| {
            if let Some(window) = weak_window.upgrade() {
                window.popup_composer_emoji(target, button);
            }
        });
        let weak_window = self.downgrade();
        mention.connect_clicked(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.insert_composer_trigger(target, '@');
            }
        });

        let weak_window = self.downgrade();
        self.composer_text_view(target)
            .buffer()
            .connect_changed(move |_| {
                if let Some(window) = weak_window.upgrade() {
                    window.refresh_composer_card(target);
                }
            });
        let weak_window = self.downgrade();
        self.composer_text_view(target)
            .connect_preedit_changed(move |_, preedit| {
                if let Some(window) = weak_window.upgrade() {
                    let flags = &window.imp().composer_preedit_active;
                    let mut active = flags.get();
                    active[target as usize] = !preedit.is_empty();
                    flags.set(active);
                    window.refresh_composer_card(target);
                }
            });
        self.refresh_composer_card(target);
    }

    /// Inserts a completion trigger (`@`) at the caret and refocuses the
    /// composer so the existing completion popover takes over.
    fn insert_composer_trigger(&self, target: ComposerTarget, trigger: char) {
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        let mut previous = buffer.iter_at_offset(buffer.cursor_position());
        let needs_space = previous.backward_char() && !previous.char().is_whitespace();
        if needs_space {
            buffer.insert_at_cursor(" ");
        }
        buffer.insert_at_cursor(&trigger.to_string());
        text_view.grab_focus();
    }

    /// Syncs the placeholder visibility and the send button's "ready" look with
    /// the draft contents.
    fn refresh_composer_card(&self, target: ComposerTarget) {
        let has_text = self.composer_text_view(target).buffer().char_count() > 0;
        let preedit = self.imp().composer_preedit_active.get()[target as usize];
        self.composer_placeholder(target)
            .set_visible(!has_text && !preedit);
        self.refresh_composer_tool_sensitivity(target);
        let has_attachments = !self.composer_attachments(target).borrow().is_empty();
        let send_button = self.composer_send_button(target);
        if has_text || has_attachments {
            send_button.add_css_class("composer-send-ready");
        } else {
            send_button.remove_css_class("composer-send-ready");
        }
    }

    /// Emoji, mention and Aa buttons follow the draft state: all are off while
    /// an edit is being submitted. The thread's "Also send to channel" check
    /// is off in edit mode: it only applies to a new reply.
    fn refresh_composer_tool_sensitivity(&self, target: ComposerTarget) {
        let imp = self.imp();
        let (toggle, emoji, mention) = match target {
            ComposerTarget::Message => (
                imp.message_format_toggle.get(),
                imp.message_emoji_button.get(),
                imp.message_mention_button.get(),
            ),
            ComposerTarget::Thread => (
                imp.thread_format_toggle.get(),
                imp.thread_emoji_button.get(),
                imp.thread_mention_button.get(),
            ),
        };
        let text_view = self.composer_text_view(target);
        let idle = text_view.is_editable();
        let editing = self.message_edit_target() == Some(target);
        toggle.set_sensitive(idle);
        emoji.set_sensitive(idle);
        mention.set_sensitive(idle);
        if target == ComposerTarget::Thread {
            imp.thread_broadcast_check.set_sensitive(idle && !editing);
        }
    }

    fn refresh_composer_placeholders(&self) {
        let message = if self.message_edit_target() == Some(ComposerTarget::Message) {
            gettext("Edit message")
        } else if self.current_main_view() == MainMessageView::Conversation {
            match self.visible_channel_id() {
                Some(channel_id) => gettext("Message {name}")
                    .replace("{name}", &self.conversation_title(&channel_id)),
                None => gettext("Message"),
            }
        } else {
            gettext("Message")
        };
        self.composer_placeholder(ComposerTarget::Message)
            .set_text(&message);
        let reply = if self.message_edit_target() == Some(ComposerTarget::Thread) {
            gettext("Edit reply")
        } else {
            gettext("Reply...")
        };
        self.composer_placeholder(ComposerTarget::Thread)
            .set_text(&reply);
    }

    /// Caps each composer at two thirds of its hosting pane. The cap is
    /// applied from an idle, after layout, so it never changes during the
    /// composer's own allocation. Window state changes and surface relayouts
    /// (tiling, snapping, interactive resize) all queue a pass.
    fn setup_composer_height_cap(&self) {
        let weak_window = self.downgrade();
        let schedule = move || {
            if let Some(window) = weak_window.upgrade() {
                window.schedule_composer_cap_update();
            }
        };
        let notify = schedule.clone();
        self.connect_default_height_notify(move |_| notify());
        let notify = schedule.clone();
        self.connect_maximized_notify(move |_| notify());
        let notify = schedule.clone();
        self.connect_fullscreened_notify(move |_| notify());
        let notify = schedule.clone();
        self.connect_realize(move |window| {
            if let Some(surface) = window.native().and_then(|native| native.surface()) {
                let notify = notify.clone();
                surface.connect_layout(move |_, _, _| notify());
            }
            notify();
        });
        for target in [ComposerTarget::Message, ComposerTarget::Thread] {
            let notify = schedule.clone();
            self.composer_pane(target).connect_map(move |_| notify());
        }
    }

    /// Queues one cap pass from an idle; repeated requests coalesce. When a
    /// pane has no height yet the pass retries on the next frame.
    fn schedule_composer_cap_update(&self) {
        let imp = self.imp();
        if imp.composer_cap_pending.replace(true) {
            return;
        }
        let weak_window = self.downgrade();
        glib::idle_add_local_full(glib::Priority::DEFAULT_IDLE, move || {
            if let Some(window) = weak_window.upgrade() {
                window.imp().composer_cap_pending.set(false);
                if !window.update_composer_max_heights() {
                    window.retry_composer_cap_next_frame();
                }
            }
            glib::ControlFlow::Break
        });
    }

    fn retry_composer_cap_next_frame(&self) {
        let imp = self.imp();
        if imp.composer_cap_pending.replace(true) {
            return;
        }
        self.add_tick_callback(|window, _| {
            window.imp().composer_cap_pending.set(false);
            if !window.update_composer_max_heights() && window.is_mapped() {
                window.schedule_composer_cap_update();
            }
            glib::ControlFlow::Break
        });
    }

    /// Applies the cap to both composers. Returns false when a pane was not
    /// laid out yet (the fallback cap was used), so the caller should retry.
    fn update_composer_max_heights(&self) -> bool {
        let mut measured = true;
        for target in [ComposerTarget::Message, ComposerTarget::Thread] {
            let pane_height = self.composer_pane(target).height();
            let cap = if pane_height > 0 {
                (pane_height * 2 / 3).max(COMPOSER_MIN_CONTENT_HEIGHT)
            } else {
                // A hidden pane legitimately has no height; only a mapped one
                // that is still unmeasured warrants a retry.
                measured &= !self.composer_pane(target).is_mapped();
                COMPOSER_FALLBACK_MAX_HEIGHT
            };
            let scrolled = self.composer_scrolled_window(target);
            if scrolled.max_content_height() != cap {
                scrolled.set_max_content_height(cap);
            }
        }
        measured
    }

    fn composer_attachments(
        &self,
        target: ComposerTarget,
    ) -> &RefCell<Vec<ComposerAttachmentDraft>> {
        match target {
            ComposerTarget::Message => &self.imp().message_attachments,
            ComposerTarget::Thread => &self.imp().thread_attachments,
        }
    }

    fn composer_attachment_host(&self, target: ComposerTarget) -> gtk::FlowBox {
        match target {
            ComposerTarget::Message => self.imp().message_attachment_previews.get(),
            ComposerTarget::Thread => self.imp().thread_attachment_previews.get(),
        }
    }

    fn composer_upload_button(&self, target: ComposerTarget) -> gtk::Button {
        match target {
            ComposerTarget::Message => self.imp().upload_button.get(),
            ComposerTarget::Thread => self.imp().thread_upload_button.get(),
        }
    }

    fn literal_send_button(&self, target: ComposerTarget) -> gtk::Button {
        match target {
            ComposerTarget::Message => self.imp().literal_send_button.get(),
            ComposerTarget::Thread => self.imp().thread_literal_send_button.get(),
        }
    }

    fn composer_send_button(&self, target: ComposerTarget) -> gtk::Button {
        match target {
            ComposerTarget::Message => self.imp().send_button.get(),
            ComposerTarget::Thread => self.imp().thread_send_button.get(),
        }
    }

    fn composer_upload_progress(&self, target: ComposerTarget) -> gtk::ProgressBar {
        match target {
            ComposerTarget::Message => self.imp().upload_progress.get(),
            ComposerTarget::Thread => self.imp().thread_upload_progress.get(),
        }
    }

    fn set_composer_submission_sensitive(&self, target: ComposerTarget, sensitive: bool) {
        self.composer_send_button(target).set_sensitive(sensitive);
        self.literal_send_button(target).set_sensitive(sensitive);
        self.composer_upload_button(target).set_sensitive(sensitive);
        self.composer_attachment_host(target)
            .set_sensitive(sensitive);
    }

    fn message_edit_is_active(&self) -> bool {
        self.imp().message_edit.borrow().is_some()
    }

    fn message_edit_target(&self) -> Option<ComposerTarget> {
        self.imp()
            .message_edit
            .borrow()
            .as_ref()
            .map(|edit| edit.target)
    }

    fn set_message_edit_submission_state(&self, target: ComposerTarget, submitted: bool) {
        let send_button = self.composer_send_button(target);
        let upload_button = self.composer_upload_button(target);
        let attachment_host = self.composer_attachment_host(target);
        let text_view = self.composer_text_view(target);
        let format_toolbar = self.composer_format_host(target);
        let format_overflow = self.composer_format_overflow(target);

        send_button.set_sensitive(!submitted);
        upload_button.set_sensitive(false);
        attachment_host.set_sensitive(false);
        text_view.set_editable(!submitted);
        let formatting_supported = self
            .imp()
            .message_edit
            .borrow()
            .as_ref()
            .is_some_and(|edit| edit.uses_rich_blocks);
        format_toolbar.set_sensitive(!submitted && formatting_supported);
        format_overflow.set_sensitive(!submitted && formatting_supported);
        self.refresh_composer_tool_sensitivity(target);
    }

    fn sync_message_edit_presentation(&self, target: ComposerTarget, editing: bool) {
        self.refresh_composer_placeholders();
        self.literal_send_button(target).set_visible(
            !editing
                && text_view_text(&self.composer_text_view(target))
                    .trim_start()
                    .starts_with('/'),
        );
        self.refresh_composer_tool_sensitivity(target);
        let imp = self.imp();
        match target {
            ComposerTarget::Message => {
                if editing {
                    imp.message_title.set_title(&gettext("Edit message"));
                    imp.message_title
                        .set_subtitle(&gettext("Press Escape to cancel"));
                    imp.message_title.set_tooltip_text(None);
                    imp.message_title
                        .update_property(&[gtk::accessible::Property::Description(&gettext(
                            "Editing message. Press Escape to cancel.",
                        ))]);
                    imp.send_button.remove_css_class("suggested-action");
                    imp.send_button.add_css_class("message-edit-action");
                    imp.send_button.set_icon_name("document-save-symbolic");
                    imp.send_button
                        .set_tooltip_text(Some(&gettext("Save Edited Message")));
                    imp.send_button
                        .update_property(&[gtk::accessible::Property::Label(&gettext(
                            "Save Edited Message",
                        ))]);
                } else {
                    imp.send_button.remove_css_class("message-edit-action");
                    imp.send_button.add_css_class("suggested-action");
                    imp.send_button.set_icon_name("mail-send-symbolic");
                    imp.send_button
                        .set_tooltip_text(Some(&gettext("Send Message")));
                    imp.send_button
                        .update_property(&[gtk::accessible::Property::Label(&gettext(
                            "Send Message",
                        ))]);
                    self.refresh_current_conversation_title();
                }
                self.sync_message_title_profile_action();
            }
            ComposerTarget::Thread => {
                if editing {
                    imp.thread_title.set_title(&gettext("Edit reply"));
                    imp.thread_title
                        .set_subtitle(&gettext("Press Escape to cancel"));
                    imp.thread_title.set_tooltip_text(None);
                    imp.thread_title
                        .update_property(&[gtk::accessible::Property::Description(&gettext(
                            "Editing reply. Press Escape to cancel.",
                        ))]);
                    imp.thread_send_button.remove_css_class("suggested-action");
                    imp.thread_send_button.add_css_class("message-edit-action");
                    imp.thread_send_button
                        .set_icon_name("document-save-symbolic");
                    imp.thread_send_button
                        .set_tooltip_text(Some(&gettext("Save Edited Reply")));
                    imp.thread_send_button
                        .update_property(&[gtk::accessible::Property::Label(&gettext(
                            "Save Edited Reply",
                        ))]);
                } else {
                    imp.thread_send_button
                        .remove_css_class("message-edit-action");
                    imp.thread_send_button.add_css_class("suggested-action");
                    imp.thread_send_button.set_icon_name("mail-send-symbolic");
                    imp.thread_send_button
                        .set_tooltip_text(Some(&gettext("Send Reply")));
                    imp.thread_send_button
                        .update_property(&[gtk::accessible::Property::Label(&gettext(
                            "Send Reply",
                        ))]);
                    imp.thread_title.set_title(&gettext("Thread"));
                    imp.thread_title.set_subtitle("");
                    imp.thread_title.set_tooltip_text(None);
                    imp.thread_title
                        .update_property(&[gtk::accessible::Property::Description(&gettext(
                            "Thread",
                        ))]);
                }
            }
        }
    }

    fn composer_holds_draft(&self, target: ComposerTarget) -> bool {
        let draft = self.composer_rich_draft(target);
        !draft.text.is_empty() || !draft.attachments.is_empty()
    }

    /// Edits the message `ts` in `target`'s composer, or says what is in the
    /// way. A draft is never replaced.
    fn edit_message_from_menu(&self, target: ComposerTarget, ts: &str) {
        let Some(channel_id) = self.visible_channel_id() else {
            return;
        };
        if self.message_edit_is_active() {
            self.set_status(&gettext("Finish or cancel the current edit first."));
            return;
        }
        if self.composer_holds_draft(target) {
            self.set_status(&gettext("Send or clear your draft before editing."));
            return;
        }
        if !self.composer_send_button(target).is_sensitive() {
            self.set_status(&gettext("Wait for the current message to finish sending."));
            return;
        }
        let Some(original) = self.find_message(&channel_id, ts) else {
            self.set_status(&gettext("Message is no longer loaded"));
            return;
        };
        if original.editable_by(self.imp().current_user_id.borrow().as_deref()) {
            self.begin_message_edit(target, channel_id, original);
        }
    }

    /// Edits the latest own message, from the composer's Ctrl+Up.
    fn start_message_edit(&self, target: ComposerTarget) -> bool {
        if self.message_edit_is_active()
            || !self.composer_send_button(target).is_sensitive()
            || self.composer_holds_draft(target)
        {
            return false;
        }
        let Some(channel_id) = self.visible_channel_id() else {
            return false;
        };
        let current_user_id = self.imp().current_user_id.borrow().clone();
        let original = {
            let state = self.imp().workspace.view.borrow();
            match target {
                ComposerTarget::Message => {
                    if self.current_main_view() != MainMessageView::Conversation {
                        return false;
                    }
                    latest_editable_message(
                        ComposerTarget::Message,
                        state.channel_tail_messages(&channel_id),
                        current_user_id.as_deref(),
                    )
                }
                ComposerTarget::Thread => {
                    if self.selected_thread_ts().is_none() {
                        return false;
                    }
                    latest_editable_message(
                        ComposerTarget::Thread,
                        state.current_thread_messages(),
                        current_user_id.as_deref(),
                    )
                }
            }
        };
        let Some(original) = original else {
            let error_msg = match target {
                ComposerTarget::Message => gettext("No sent message is available to edit."),
                ComposerTarget::Thread => gettext("No sent reply is available to edit."),
            };
            self.set_status(&error_msg);
            return false;
        };
        self.begin_message_edit(target, channel_id, original)
    }

    fn begin_message_edit(
        &self,
        target: ComposerTarget,
        channel_id: String,
        original: Arc<SlackMessage>,
    ) -> bool {
        // Mentions of users and user groups both resolve to `@label`.
        let directory = &self.imp().workspace.user_directory;
        let mut mention_names = directory.user_names.borrow().as_ref().clone();
        mention_names.extend(
            directory
                .user_group_names
                .borrow()
                .iter()
                .map(|(id, name)| (id.clone(), name.trim_start_matches('@').to_string())),
        );
        let Some((draft, uses_rich_blocks)) =
            composer_draft_from_message(&original, &mention_names)
        else {
            self.set_status(&gettext("This message layout cannot be safely edited."));
            return false;
        };
        if draft.text.trim().is_empty() {
            return false;
        }

        *self.imp().message_edit.borrow_mut() = Some(MessageEditState {
            target,
            channel_id,
            original,
            original_draft: draft.clone(),
            uses_rich_blocks,
            submitted: false,
        });
        self.set_composer_rich_draft(target, &draft);
        self.sync_message_edit_presentation(target, true);
        self.set_message_edit_submission_state(target, false);
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        buffer.place_cursor(&buffer.end_iter());
        text_view.grab_focus();
        let status_msg = match target {
            ComposerTarget::Message => gettext("Editing message. Press Escape to cancel."),
            ComposerTarget::Thread => gettext("Editing reply. Press Escape to cancel."),
        };
        self.set_status(&status_msg);
        record_test_message_edit_state(self, "editing");
        true
    }

    fn exit_message_edit(&self, status: Option<&str>, test_state: &str) -> bool {
        let Some(edit) = self.imp().message_edit.borrow_mut().take() else {
            return false;
        };
        let target = edit.target;
        self.set_composer_rich_draft(target, &RichComposerDraft::default());
        self.sync_message_edit_presentation(target, false);
        self.composer_text_view(target).set_editable(true);
        self.composer_format_host(target).set_sensitive(true);
        self.composer_format_overflow(target).set_sensitive(true);
        self.set_composer_submission_sensitive(target, true);
        if let Some(status) = status {
            self.set_status(status);
        }
        record_test_message_edit_state(self, test_state);
        true
    }

    fn cancel_message_edit(&self) -> bool {
        let edit = self.imp().message_edit.borrow().clone();
        let Some(edit) = edit else {
            return false;
        };
        if edit.submitted {
            let msg = match edit.target {
                ComposerTarget::Message => gettext("The edited message is being saved."),
                ComposerTarget::Thread => gettext("The edited reply is being saved."),
            };
            self.set_status(&msg);
            return true;
        }
        let cancel_msg = match edit.target {
            ComposerTarget::Message => gettext("Message edit canceled."),
            ComposerTarget::Thread => gettext("Reply edit canceled."),
        };
        self.exit_message_edit(Some(&cancel_msg), "canceled")
    }

    fn finish_message_edit(&self, channel_id: &str, message_ts: &str) -> bool {
        let matches = self
            .imp()
            .message_edit
            .borrow()
            .as_ref()
            .is_some_and(|edit| edit.channel_id == channel_id && edit.original.ts == message_ts);
        matches && self.exit_message_edit(None, "completed")
    }

    fn reset_composer_upload_progress(&self, target: ComposerTarget) {
        let progress = self.composer_upload_progress(target);
        progress.set_visible(false);
        progress.set_fraction(0.0);
        progress.set_text(None);
    }

    fn set_composer_attachments(
        &self,
        target: ComposerTarget,
        attachments: Vec<ComposerAttachmentDraft>,
    ) {
        *self.composer_attachments(target).borrow_mut() = attachments;
        self.render_composer_attachments(target);
    }

    fn stage_composer_attachment(
        &self,
        target: ComposerTarget,
        path: PathBuf,
        remove_after_upload: bool,
    ) {
        if self.message_edit_target() == Some(target) {
            if remove_after_upload {
                let _ = std::fs::remove_file(path);
            }
            let err_msg = match target {
                ComposerTarget::Message => {
                    gettext("Attachments cannot be added while editing a message.")
                }
                ComposerTarget::Thread => {
                    gettext("Attachments cannot be added while editing a reply.")
                }
            };
            self.set_status(&err_msg);
            return;
        }
        if !path.is_file() {
            self.set_status(&gettext("The selected attachment is no longer available."));
            if remove_after_upload {
                let _ = std::fs::remove_file(path);
            }
            return;
        }
        let mut attachments = self.composer_attachments(target).borrow_mut();
        if attachments.len() >= MAX_COMPOSER_ATTACHMENTS {
            self.set_status(&gettext("A message can contain up to 10 attachments."));
            if remove_after_upload {
                let _ = std::fs::remove_file(path);
            }
            return;
        }
        if attachments.iter().any(|attachment| attachment.path == path) {
            self.set_status(&gettext("That attachment is already in this message."));
            return;
        }
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("attachment")
            .to_string();
        attachments.push(ComposerAttachmentDraft {
            path,
            remove_after_upload,
        });
        drop(attachments);
        self.render_composer_attachments(target);
        self.schedule_draft_save();
        self.composer_text_view(target).grab_focus();
        self.set_status(&format!("Added {name}"));
    }

    fn remove_composer_attachment(&self, target: ComposerTarget, path: &Path) {
        let removed = {
            let mut attachments = self.composer_attachments(target).borrow_mut();
            attachments
                .iter()
                .position(|attachment| attachment.path == path)
                .map(|position| attachments.remove(position))
        };
        let Some(removed) = removed else {
            return;
        };
        if removed.remove_after_upload {
            let _ = std::fs::remove_file(&removed.path);
        }
        self.render_composer_attachments(target);
        self.schedule_draft_save();
        self.composer_text_view(target).grab_focus();
    }

    fn render_composer_attachments(&self, target: ComposerTarget) {
        let host = self.composer_attachment_host(target);
        while let Some(child) = host.first_child() {
            host.remove(&child);
        }
        let attachments = self.composer_attachments(target).borrow().clone();
        host.set_visible(!attachments.is_empty());
        self.refresh_composer_card(target);
        for attachment in attachments {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.add_css_class("card");
            row.set_margin_top(6);
            row.set_margin_bottom(6);
            row.set_margin_start(6);
            row.set_margin_end(6);
            row.set_size_request(180, -1);

            let preview_kind = composer_attachment_preview(
                &attachment.path,
                crate::animated_image::within_decode_budget,
            );
            let preview: gtk::Widget = match preview_kind {
                ComposerAttachmentPreviewKind::Image => {
                    composer_image_preview(&attachment.path).upcast()
                }
                ComposerAttachmentPreviewKind::Video => {
                    let image = gtk::Image::from_icon_name("video-x-generic-symbolic");
                    image.set_pixel_size(32);
                    image.upcast()
                }
                ComposerAttachmentPreviewKind::File => {
                    let image = gtk::Image::from_icon_name("mail-attachment-symbolic");
                    image.set_pixel_size(32);
                    image.upcast()
                }
            };
            row.append(&preview);

            let name = attachment
                .path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("attachment");
            let label = gtk::Label::new(Some(name));
            label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            label.set_max_width_chars(18);
            label.set_tooltip_text(Some(name));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            row.append(&label);

            let remove = gtk::Button::from_icon_name("window-close-symbolic");
            remove.add_css_class("flat");
            remove.set_tooltip_text(Some(&gettext("Remove attachment")));
            remove.update_property(&[gtk::accessible::Property::Label(&format!(
                "{}: {name}",
                gettext("Remove attachment")
            ))]);
            let path = attachment.path.clone();
            let weak_window = self.downgrade();
            remove.connect_clicked(move |_| {
                if let Some(window) = weak_window.upgrade() {
                    window.remove_composer_attachment(target, &path);
                }
            });
            row.append(&remove);
            host.insert(&row, -1);
        }
    }

    fn composer_format_host(&self, target: ComposerTarget) -> gtk::Box {
        match target {
            ComposerTarget::Message => self.imp().message_format_toolbar.get(),
            ComposerTarget::Thread => self.imp().thread_format_toolbar.get(),
        }
    }

    fn composer_format_breakpoint(&self, target: ComposerTarget) -> adw::BreakpointBin {
        match target {
            ComposerTarget::Message => self.imp().message_format_breakpoint.get(),
            ComposerTarget::Thread => self.imp().thread_format_breakpoint.get(),
        }
    }

    fn composer_format_overflow(&self, target: ComposerTarget) -> gtk::MenuButton {
        match target {
            ComposerTarget::Message => self.imp().message_format_overflow.get(),
            ComposerTarget::Thread => self.imp().thread_format_overflow.get(),
        }
    }

    fn composer_toolbar(&self, target: ComposerTarget) -> &RefCell<Option<ComposerToolbar>> {
        match target {
            ComposerTarget::Message => &self.imp().message_composer_toolbar,
            ComposerTarget::Thread => &self.imp().thread_composer_toolbar,
        }
    }

    fn composer_format_tag(action: ComposerFormatAction) -> Option<&'static str> {
        match action {
            ComposerFormatAction::Bold => Some(COMPOSER_BOLD_TAG),
            ComposerFormatAction::Italic => Some(COMPOSER_ITALIC_TAG),
            ComposerFormatAction::Underline => Some(COMPOSER_UNDERLINE_TAG),
            ComposerFormatAction::Strike => Some(COMPOSER_STRIKE_TAG),
            ComposerFormatAction::InlineCode => Some(COMPOSER_CODE_TAG),
            ComposerFormatAction::BulletedList => Some(COMPOSER_BULLETED_LIST_TAG),
            ComposerFormatAction::NumberedList => Some(COMPOSER_NUMBERED_LIST_TAG),
            ComposerFormatAction::Quote => Some(COMPOSER_QUOTE_TAG),
            ComposerFormatAction::CodeBlock => Some(COMPOSER_PREFORMATTED_TAG),
        }
    }

    fn composer_block_action(action: ComposerFormatAction) -> bool {
        matches!(
            action,
            ComposerFormatAction::BulletedList
                | ComposerFormatAction::NumberedList
                | ComposerFormatAction::Quote
                | ComposerFormatAction::CodeBlock
        )
    }

    fn composer_overflow_action(action: ComposerFormatAction) -> bool {
        matches!(
            action,
            ComposerFormatAction::BulletedList
                | ComposerFormatAction::NumberedList
                | ComposerFormatAction::Quote
                | ComposerFormatAction::CodeBlock
        )
    }

    fn setup_cached_theme(&self) {
        if let Some(theme) = load_cached_theme_file() {
            self.apply_workspace_theme_internal(&theme, false);
        }
    }

    fn apply_workspace_theme(&self, theme: &crate::slack::SidebarTheme) {
        self.apply_workspace_theme_internal(theme, true);
    }

    fn apply_workspace_theme_internal(&self, theme: &crate::slack::SidebarTheme, persist: bool) {
        fn is_valid_hex_color(value: &str) -> bool {
            let bytes = value.as_bytes();
            bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(u8::is_ascii_hexdigit)
        }

        let required = [
            &theme.column_bg,
            &theme.menu_bg_hover,
            &theme.active_item,
            &theme.active_item_text,
            &theme.hover_item,
            &theme.text_color,
            &theme.active_presence,
        ];
        let optional = [
            theme.mention_badge.as_ref(),
            theme.top_nav_bg.as_ref(),
            theme.top_nav_text.as_ref(),
        ];
        if !required.iter().all(|value| is_valid_hex_color(value))
            || !optional
                .iter()
                .flatten()
                .all(|value| is_valid_hex_color(value))
        {
            crate::debug::log(
                "window",
                "WorkspaceThemeRejected reason=invalid_color_value",
            );
            return;
        }

        if persist {
            save_cached_theme_file(theme);
        }

        let css = workspace_theme_css(theme);

        if let Some(provider) = self.imp().workspace_theme_css_provider.borrow_mut().take() {
            gtk::style_context_remove_provider_for_display(&self.display(), &provider);
        }
        let provider = gtk::CssProvider::new();
        provider.load_from_string(&css);
        gtk::style_context_add_provider_for_display(
            &self.display(),
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        *self.imp().workspace_theme_css_provider.borrow_mut() = Some(provider);
    }

    fn ensure_composer_format_control_css(&self) {
        if self.imp().composer_format_css_provider.borrow().is_some() {
            return;
        }
        let provider = gtk::CssProvider::new();
        provider.load_from_string(COMPOSER_FORMAT_CONTROL_CSS);
        gtk::style_context_add_provider_for_display(
            &self.display(),
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        *self.imp().composer_format_css_provider.borrow_mut() = Some(provider);
    }

    fn setup_composer_toolbar(&self, target: ComposerTarget) {
        self.ensure_composer_format_control_css();
        let host = self.composer_format_host(target);
        host.set_spacing(COMPOSER_FORMAT_CONTROL_SPACING);
        host.update_property(&[gtk::accessible::Property::Label(&gettext(match target {
            ComposerTarget::Message => "Message formatting",
            ComposerTarget::Thread => "Reply formatting",
        }))]);
        let updating = Rc::new(Cell::new(false));
        let mut buttons = HashMap::new();
        let mut collapsed_widgets = Vec::new();
        let overflow = self.composer_format_overflow(target);
        configure_composer_format_menu_control(&overflow);
        host.remove(&overflow);

        for control in composer_format_controls() {
            let button = gtk::ToggleButton::with_label(control.label);
            configure_composer_format_control(&button);
            button.add_css_class("flat");
            button.set_tooltip_text(Some(&gettext(control.accessible_name)));
            button.update_property(&[gtk::accessible::Property::Label(&gettext(
                control.accessible_name,
            ))]);
            let weak_window = self.downgrade();
            let updating_for_toggle = updating.clone();
            let action = control.action;
            button.connect_toggled(move |button| {
                if updating_for_toggle.get() {
                    return;
                }
                if let Some(window) = weak_window.upgrade() {
                    window.apply_composer_format(target, action, button.is_active());
                }
            });
            host.append(&button);
            if Self::composer_overflow_action(control.action) {
                collapsed_widgets.push(button.clone().upcast::<gtk::Widget>());
            }
            buttons.insert(control.action, button);
        }

        host.append(&overflow);

        let overflow_content = gtk::Box::new(gtk::Orientation::Vertical, 2);
        overflow_content.set_margin_top(6);
        overflow_content.set_margin_bottom(6);
        overflow_content.set_margin_start(6);
        overflow_content.set_margin_end(6);
        let overflow_popover = gtk::Popover::new();
        overflow_popover.set_child(Some(&overflow_content));
        overflow.set_popover(Some(&overflow_popover));
        for control in composer_format_controls()
            .iter()
            .filter(|control| Self::composer_overflow_action(control.action))
        {
            let button = gtk::Button::with_label(&gettext(control.accessible_name));
            button.add_css_class("flat");
            button.update_property(&[gtk::accessible::Property::Label(&gettext(
                control.accessible_name,
            ))]);
            {
                let weak_window = self.downgrade();
                let popover = overflow_popover.clone();
                let action = control.action;
                button.connect_clicked(move |_| {
                    let Some(window) = weak_window.upgrade() else {
                        return;
                    };
                    let primary = window
                        .composer_toolbar(target)
                        .borrow()
                        .as_ref()
                        .and_then(|toolbar| toolbar.buttons.get(&action).cloned());
                    if let Some(primary) = primary {
                        primary.set_active(!primary.is_active());
                    }
                    popover.popdown();
                });
            }
            overflow_content.append(&button);
        }

        let full_control_count = composer_format_controls().len();
        let compact_control_count = full_control_count - collapsed_widgets.len() + 1;
        let breakpoint_bin = self.composer_format_breakpoint(target);
        breakpoint_bin.set_width_request(composer_format_toolbar_width(compact_control_count));
        breakpoint_bin.set_height_request(COMPOSER_FORMAT_CONTROL_SIZE);
        let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            f64::from(composer_format_toolbar_width(full_control_count) - 1),
            adw::LengthUnit::Px,
        ));
        for widget in collapsed_widgets {
            breakpoint.add_setter(&widget, "visible", Some(&false.to_value()));
        }
        breakpoint.add_setter(&overflow, "visible", Some(&true.to_value()));
        breakpoint_bin.add_breakpoint(breakpoint);

        *self.composer_toolbar(target).borrow_mut() = Some(ComposerToolbar { buttons, updating });

        let buffer = self.composer_text_view(target).buffer();
        let pending_format = Rc::new(RefCell::new(None::<(i32, i32, Vec<ComposerFormatAction>)>));
        let weak_window = self.downgrade();
        let pending_format_for_insert = pending_format.clone();
        buffer.connect_insert_text(move |_, location, text| {
            pending_format_for_insert.borrow_mut().take();
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let (updating, actions) = {
                let toolbar = window.composer_toolbar(target).borrow();
                let Some(toolbar) = toolbar.as_ref() else {
                    return;
                };
                (
                    toolbar.updating.get(),
                    toolbar
                        .buttons
                        .iter()
                        .filter_map(|(action, button)| button.is_active().then_some(*action))
                        .collect::<Vec<_>>(),
                )
            };
            if updating || actions.is_empty() || text.is_empty() {
                return;
            }
            let start = location.offset().max(0);
            let end = start.saturating_add(text.chars().count() as i32);
            pending_format_for_insert
                .borrow_mut()
                .replace((start, end, actions));
        });

        let weak_window = self.downgrade();
        buffer.connect_changed(move |_| {
            let Some((start, end, actions)) = pending_format.borrow_mut().take() else {
                return;
            };
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let buffer = window.composer_text_view(target).buffer();
            if end > buffer.char_count() {
                return;
            }
            let start = buffer.iter_at_offset(start);
            let end = buffer.iter_at_offset(end);
            for action in actions {
                if let Some(tag) = Self::composer_format_tag(action) {
                    buffer.apply_tag_by_name(tag, &start, &end);
                }
            }
            window.schedule_draft_save();
        });

        let weak_window = self.downgrade();
        buffer.connect_mark_set(move |_, _, mark| {
            if mark.name().as_deref() == Some("insert") {
                if let Some(window) = weak_window.upgrade() {
                    window.refresh_composer_toolbar(target);
                }
            }
        });
        self.refresh_composer_toolbar(target);
    }

    fn popup_composer_emoji(&self, target: ComposerTarget, anchor: &impl IsA<gtk::Widget>) {
        let weak_window = self.downgrade();
        let custom_emojis = self.imp().custom_emojis.borrow().clone();
        let picker = crate::emoji_picker_window::EmojiPickerWindow::new(
            anchor,
            &custom_emojis,
            move |name| {
                if let Some(window) = weak_window.upgrade() {
                    window.insert_composer_emoji(target, name);
                }
            },
        );
        picker.present();
    }

    fn insert_composer_emoji(&self, target: ComposerTarget, name: &str) {
        let name = name.trim().trim_matches(':');
        if name.is_empty() {
            return;
        }
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        buffer.insert_at_cursor(&format!(":{name}:"));
        text_view.grab_focus();
    }

    fn apply_composer_format(
        &self,
        target: ComposerTarget,
        action: ComposerFormatAction,
        active: bool,
    ) {
        let Some(tag) = Self::composer_format_tag(action) else {
            return;
        };
        let buffer = self.composer_text_view(target).buffer();
        let selection = buffer.selection_bounds();
        if Self::composer_block_action(action) {
            if active {
                if let Some(toolbar) = self.composer_toolbar(target).borrow().as_ref() {
                    toolbar.updating.set(true);
                    for (other_action, button) in &toolbar.buttons {
                        if *other_action != action && Self::composer_block_action(*other_action) {
                            button.set_active(false);
                        }
                    }
                    toolbar.updating.set(false);
                }
            }
            let (mut start, mut end) = selection.unwrap_or_else(|| {
                let insert = buffer.iter_at_offset(buffer.cursor_position());
                (insert, insert)
            });
            start.set_line_offset(0);
            if !end.ends_line() {
                let _ = end.forward_to_line_end();
            }
            for block_tag in [
                COMPOSER_BULLETED_LIST_TAG,
                COMPOSER_NUMBERED_LIST_TAG,
                COMPOSER_QUOTE_TAG,
                COMPOSER_PREFORMATTED_TAG,
            ] {
                buffer.remove_tag_by_name(block_tag, &start, &end);
            }
            if active && start.offset() < end.offset() {
                buffer.apply_tag_by_name(tag, &start, &end);
            }
        } else if let Some((start, end)) = selection {
            let (start_offset, end_offset) = expand_composer_semantic_selection(
                start.offset().max(0) as usize,
                end.offset().max(0) as usize,
                &self.composer_mention_spans(target),
                &self.composer_entity_spans(target),
            );
            let start = buffer.iter_at_offset(start_offset as i32);
            let end = buffer.iter_at_offset(end_offset as i32);
            if active {
                buffer.apply_tag_by_name(tag, &start, &end);
            } else {
                buffer.remove_tag_by_name(tag, &start, &end);
            }
        }
        self.schedule_draft_save();
        self.composer_text_view(target).grab_focus();
    }

    fn refresh_composer_toolbar(&self, target: ComposerTarget) {
        let buffer = self.composer_text_view(target).buffer();
        let offset = buffer.cursor_position().max(0);
        let probe = buffer.iter_at_offset(if offset > 0 { offset - 1 } else { offset });
        let style = Self::composer_style_at(&probe);
        let block = Self::composer_block_at(&probe);
        let toolbar = self.composer_toolbar(target).borrow();
        let Some(toolbar) = toolbar.as_ref() else {
            return;
        };
        toolbar.updating.set(true);
        for (action, button) in &toolbar.buttons {
            let active = match action {
                ComposerFormatAction::Bold => style.bold,
                ComposerFormatAction::Italic => style.italic,
                ComposerFormatAction::Underline => style.underline,
                ComposerFormatAction::Strike => style.strike,
                ComposerFormatAction::InlineCode => style.code,
                ComposerFormatAction::BulletedList => {
                    block == Some(ComposerBlockKind::BulletedList)
                }
                ComposerFormatAction::NumberedList => {
                    block == Some(ComposerBlockKind::NumberedList)
                }
                ComposerFormatAction::Quote => block == Some(ComposerBlockKind::Quote),
                ComposerFormatAction::CodeBlock => block == Some(ComposerBlockKind::Preformatted),
            };
            button.set_active(active);
        }
        toolbar.updating.set(false);
    }

    fn composer_completion(&self, target: ComposerTarget) -> &RefCell<Option<ComposerCompletion>> {
        match target {
            ComposerTarget::Message => &self.imp().message_composer_completion,
            ComposerTarget::Thread => &self.imp().thread_composer_completion,
        }
    }

    fn composer_mentions(&self, target: ComposerTarget) -> &RefCell<Vec<ComposerMentionMark>> {
        match target {
            ComposerTarget::Message => &self.imp().message_mentions,
            ComposerTarget::Thread => &self.imp().thread_mentions,
        }
    }

    fn composer_entities(&self, target: ComposerTarget) -> &RefCell<Vec<ComposerEntityMark>> {
        match target {
            ComposerTarget::Message => &self.imp().message_entities,
            ComposerTarget::Thread => &self.imp().thread_entities,
        }
    }

    fn ensure_composer_mention_tag(&self, target: ComposerTarget) {
        const TAG_NAME: &str = "composer-mention";
        let buffer = self.composer_text_view(target).buffer();
        let table = buffer.tag_table();
        if table.lookup(TAG_NAME).is_none() {
            let tag = gtk::TextTag::builder().name(TAG_NAME).weight(600).build();
            table.add(&tag);
        }
    }

    fn clear_composer_mentions(&self, target: ComposerTarget) {
        let buffer = self.composer_text_view(target).buffer();
        for mention in self.composer_mentions(target).borrow_mut().drain(..) {
            if !mention.start.is_deleted() {
                buffer.delete_mark(&mention.start);
            }
            if !mention.end.is_deleted() {
                buffer.delete_mark(&mention.end);
            }
        }
    }

    fn clear_composer_entities(&self, target: ComposerTarget) {
        let buffer = self.composer_text_view(target).buffer();
        for entity in self.composer_entities(target).borrow_mut().drain(..) {
            if !entity.start.is_deleted() {
                buffer.delete_mark(&entity.start);
            }
            if !entity.end.is_deleted() {
                buffer.delete_mark(&entity.end);
            }
        }
    }

    fn add_composer_mention(&self, target: ComposerTarget, span: MentionSpan) {
        const TAG_NAME: &str = "composer-mention";
        self.ensure_composer_mention_tag(target);
        let buffer = self.composer_text_view(target).buffer();
        let start = buffer.iter_at_offset(span.start as i32);
        let end = buffer.iter_at_offset(span.end as i32);
        buffer.apply_tag_by_name(TAG_NAME, &start, &end);
        self.composer_mentions(target)
            .borrow_mut()
            .push(ComposerMentionMark {
                // Right gravity keeps text inserted immediately before the
                // mention outside its semantic span.
                start: buffer.create_mark(None, &start, false),
                // Left gravity keeps text inserted immediately after the
                // mention outside its semantic span.
                end: buffer.create_mark(None, &end, true),
                user_id: span.user_id,
                label: span.label,
            });
    }

    fn add_composer_entity(&self, target: ComposerTarget, span: ComposerEntitySpan) {
        const LINK_TAG_NAME: &str = "composer-link";
        const CHANNEL_TAG_NAME: &str = "composer-channel";
        let buffer = self.composer_text_view(target).buffer();
        let table = buffer.tag_table();
        for tag in [
            gtk::TextTag::builder()
                .name(LINK_TAG_NAME)
                .underline(gtk::pango::Underline::Single)
                .build(),
            gtk::TextTag::builder()
                .name(CHANNEL_TAG_NAME)
                .weight(600)
                .build(),
        ] {
            let Some(name) = tag.name() else {
                continue;
            };
            if table.lookup(name.as_str()).is_none() {
                table.add(&tag);
            }
        }
        let start = buffer.iter_at_offset(span.start as i32);
        let end = buffer.iter_at_offset(span.end as i32);
        let tag_name = match &span.kind {
            ComposerEntityKind::Link { .. } => LINK_TAG_NAME,
            ComposerEntityKind::Channel { .. } => CHANNEL_TAG_NAME,
        };
        buffer.apply_tag_by_name(tag_name, &start, &end);
        self.composer_entities(target)
            .borrow_mut()
            .push(ComposerEntityMark {
                start: buffer.create_mark(None, &start, false),
                end: buffer.create_mark(None, &end, true),
                label: span.label,
                kind: span.kind,
            });
    }

    fn composer_mention_spans(&self, target: ComposerTarget) -> Vec<MentionSpan> {
        const TAG_NAME: &str = "composer-mention";
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        let text = text_view_text(&text_view);
        let characters = text.chars().collect::<Vec<_>>();
        let mut spans = Vec::new();
        self.composer_mentions(target)
            .borrow_mut()
            .retain(|mention| {
                if mention.start.is_deleted() || mention.end.is_deleted() {
                    return false;
                }
                let start = buffer.iter_at_mark(&mention.start).offset().max(0) as usize;
                let end = buffer.iter_at_mark(&mention.end).offset().max(0) as usize;
                let valid = start < end
                    && end <= characters.len()
                    && characters[start..end].iter().collect::<String>() == mention.label;
                if valid {
                    spans.push(MentionSpan {
                        start,
                        end,
                        user_id: mention.user_id.clone(),
                        label: mention.label.clone(),
                    });
                    true
                } else {
                    let tag_start = start.min(end).min(characters.len());
                    let tag_end = start.max(end).min(characters.len());
                    let start_iter = buffer.iter_at_offset(tag_start as i32);
                    let end_iter = buffer.iter_at_offset(tag_end as i32);
                    buffer.remove_tag_by_name(TAG_NAME, &start_iter, &end_iter);
                    buffer.delete_mark(&mention.start);
                    buffer.delete_mark(&mention.end);
                    false
                }
            });
        spans
    }

    fn composer_entity_spans(&self, target: ComposerTarget) -> Vec<ComposerEntitySpan> {
        const LINK_TAG_NAME: &str = "composer-link";
        const CHANNEL_TAG_NAME: &str = "composer-channel";
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        let text = text_view_text(&text_view);
        let characters = text.chars().collect::<Vec<_>>();
        let mut spans = Vec::new();
        self.composer_entities(target)
            .borrow_mut()
            .retain_mut(|entity| {
                if entity.start.is_deleted() || entity.end.is_deleted() {
                    return false;
                }
                let start = buffer.iter_at_mark(&entity.start).offset().max(0) as usize;
                let end = buffer.iter_at_mark(&entity.end).offset().max(0) as usize;
                let current_label = (start < end && end <= characters.len())
                    .then(|| characters[start..end].iter().collect::<String>());
                let valid = match (&entity.kind, current_label.as_deref()) {
                    (ComposerEntityKind::Link { .. }, Some(label)) => {
                        entity.label = label.to_string();
                        true
                    }
                    (ComposerEntityKind::Channel { .. }, Some(label)) => label == entity.label,
                    (_, None) => false,
                };
                if valid {
                    spans.push(ComposerEntitySpan {
                        start,
                        end,
                        label: entity.label.clone(),
                        kind: entity.kind.clone(),
                    });
                    true
                } else {
                    let tag_start = start.min(end).min(characters.len());
                    let tag_end = start.max(end).min(characters.len());
                    let start_iter = buffer.iter_at_offset(tag_start as i32);
                    let end_iter = buffer.iter_at_offset(tag_end as i32);
                    for tag_name in [LINK_TAG_NAME, CHANNEL_TAG_NAME] {
                        buffer.remove_tag_by_name(tag_name, &start_iter, &end_iter);
                    }
                    buffer.delete_mark(&entity.start);
                    buffer.delete_mark(&entity.end);
                    false
                }
            });
        spans
    }

    fn refresh_composer_mention_names(&self, target: ComposerTarget) {
        const TAG_NAME: &str = "composer-mention";
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        let mut changed = false;

        loop {
            let update = {
                let names = self.imp().workspace.user_directory.user_names.borrow();
                let mentions = self.composer_mentions(target).borrow();
                let text = text_view_text(&text_view);
                let characters = text.chars().collect::<Vec<_>>();

                mentions.iter().enumerate().find_map(|(index, mention)| {
                    if mention.start.is_deleted() || mention.end.is_deleted() {
                        return None;
                    }
                    let display_name = names
                        .get(&mention.user_id)
                        .map(String::as_str)
                        .map(str::trim)
                        .filter(|name| !name.is_empty())?;
                    let label = format!("@{display_name}");
                    if label == mention.label {
                        return None;
                    }
                    let start = buffer.iter_at_mark(&mention.start).offset().max(0) as usize;
                    let end = buffer.iter_at_mark(&mention.end).offset().max(0) as usize;
                    (start < end
                        && end <= characters.len()
                        && characters[start..end].iter().collect::<String>() == mention.label)
                        .then(|| (index, start, end, mention.user_id.clone(), label))
                })
            };
            let Some((index, start, end, user_id, label)) = update else {
                break;
            };

            let mention = self.composer_mentions(target).borrow_mut().remove(index);
            let mut start_iter = buffer.iter_at_offset(start as i32);
            let mut end_iter = buffer.iter_at_offset(end as i32);
            buffer.remove_tag_by_name(TAG_NAME, &start_iter, &end_iter);
            buffer.delete_mark(&mention.start);
            buffer.delete_mark(&mention.end);
            buffer.begin_user_action();
            buffer.delete(&mut start_iter, &mut end_iter);
            buffer.insert(&mut start_iter, &label);
            buffer.end_user_action();
            changed = true;
            self.add_composer_mention(
                target,
                MentionSpan {
                    start,
                    end: start + label.chars().count(),
                    user_id,
                    label,
                },
            );
        }
        if changed {
            self.refresh_composer_completion(target);
        }
    }

    fn composer_range_intersects_semantic(
        &self,
        target: ComposerTarget,
        start: usize,
        end: usize,
    ) -> bool {
        self.composer_mention_spans(target)
            .iter()
            .any(|span| start < span.end && span.start < end)
            || self
                .composer_entity_spans(target)
                .iter()
                .any(|span| start < span.end && span.start < end)
    }

    fn composer_canonical_text(&self, target: ComposerTarget) -> String {
        let text = text_view_text(&self.composer_text_view(target));
        serialize_composer_semantics(
            &text,
            &self.composer_mention_spans(target),
            &self.composer_entity_spans(target),
        )
    }

    fn ensure_composer_format_tags(&self, target: ComposerTarget) {
        let table = self.composer_text_view(target).buffer().tag_table();
        for tag in [
            gtk::TextTag::builder()
                .name(COMPOSER_BOLD_TAG)
                .weight(700)
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_ITALIC_TAG)
                .style(gtk::pango::Style::Italic)
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_UNDERLINE_TAG)
                .underline(gtk::pango::Underline::Single)
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_STRIKE_TAG)
                .strikethrough(true)
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_CODE_TAG)
                .family(system_monospace_family())
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_BULLETED_LIST_TAG)
                .left_margin(24)
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_NUMBERED_LIST_TAG)
                .left_margin(24)
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_QUOTE_TAG)
                .left_margin(24)
                .style(gtk::pango::Style::Italic)
                .build(),
            gtk::TextTag::builder()
                .name(COMPOSER_PREFORMATTED_TAG)
                .family(system_monospace_family())
                .left_margin(18)
                .right_margin(18)
                .build(),
        ] {
            let Some(name) = tag.name() else {
                continue;
            };
            if table.lookup(name.as_str()).is_none() {
                table.add(&tag);
            }
        }
        let weak_table = table.downgrade();
        adw::StyleManager::default().connect_monospace_font_name_notify(move |_| {
            let Some(table) = weak_table.upgrade() else {
                return;
            };
            for name in [COMPOSER_CODE_TAG, COMPOSER_PREFORMATTED_TAG] {
                if let Some(tag) = table.lookup(name) {
                    tag.set_family(Some(&system_monospace_family()));
                }
            }
        });
    }

    fn composer_style_at(iter: &gtk::TextIter) -> ComposerTextStyle {
        let tags = iter
            .tags()
            .into_iter()
            .filter_map(|tag| tag.name())
            .collect::<HashSet<_>>();
        ComposerTextStyle {
            bold: tags.contains(COMPOSER_BOLD_TAG),
            italic: tags.contains(COMPOSER_ITALIC_TAG),
            underline: tags.contains(COMPOSER_UNDERLINE_TAG),
            strike: tags.contains(COMPOSER_STRIKE_TAG),
            code: tags.contains(COMPOSER_CODE_TAG),
        }
    }

    fn composer_block_at(iter: &gtk::TextIter) -> Option<ComposerBlockKind> {
        let tags = iter
            .tags()
            .into_iter()
            .filter_map(|tag| tag.name())
            .collect::<HashSet<_>>();
        [
            (COMPOSER_BULLETED_LIST_TAG, ComposerBlockKind::BulletedList),
            (COMPOSER_NUMBERED_LIST_TAG, ComposerBlockKind::NumberedList),
            (COMPOSER_QUOTE_TAG, ComposerBlockKind::Quote),
            (COMPOSER_PREFORMATTED_TAG, ComposerBlockKind::Preformatted),
        ]
        .into_iter()
        .find_map(|(name, kind)| tags.contains(name).then_some(kind))
    }

    fn composer_style_spans(&self, target: ComposerTarget) -> Vec<ComposerStyleSpan> {
        let buffer = self.composer_text_view(target).buffer();
        let length = buffer.char_count().max(0) as usize;
        let mut spans = Vec::new();
        let mut start = 0;
        let mut current = ComposerTextStyle::default();
        for offset in 0..length {
            let style = Self::composer_style_at(&buffer.iter_at_offset(offset as i32));
            if style != current {
                if current != ComposerTextStyle::default() {
                    spans.push(ComposerStyleSpan {
                        start,
                        end: offset,
                        style: current,
                    });
                }
                start = offset;
                current = style;
            }
        }
        if current != ComposerTextStyle::default() {
            spans.push(ComposerStyleSpan {
                start,
                end: length,
                style: current,
            });
        }
        spans
    }

    fn composer_block_spans(&self, target: ComposerTarget) -> Vec<ComposerBlockSpan> {
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        let text = text_view_text(&text_view);
        let characters = text.chars().collect::<Vec<_>>();
        let mut spans = Vec::new();
        let mut line_start = 0;
        for line_end in characters
            .iter()
            .enumerate()
            .filter_map(|(index, character)| (*character == '\n').then_some(index))
            .chain(std::iter::once(characters.len()))
        {
            if line_start < line_end {
                let iter = buffer.iter_at_offset(line_start as i32);
                if let Some(kind) = Self::composer_block_at(&iter) {
                    spans.push(ComposerBlockSpan {
                        start: line_start,
                        end: line_end,
                        kind,
                    });
                }
            }
            line_start = line_end.saturating_add(1);
        }
        spans
    }

    fn composer_rich_draft(&self, target: ComposerTarget) -> RichComposerDraft {
        RichComposerDraft {
            text: text_view_text(&self.composer_text_view(target)),
            mentions: self.composer_mention_spans(target),
            entities: self.composer_entity_spans(target),
            styles: self.composer_style_spans(target),
            blocks: self.composer_block_spans(target),
            attachments: self.composer_attachments(target).borrow().clone(),
        }
    }

    fn composer_draft_storage(&self, target: ComposerTarget) -> String {
        let draft = self.composer_rich_draft(target);
        if draft.text.trim().is_empty() && draft.attachments.is_empty() {
            String::new()
        } else {
            encode_rich_composer_draft(&draft)
        }
    }

    fn set_composer_rich_draft(&self, target: ComposerTarget, draft: &RichComposerDraft) {
        self.ensure_composer_format_tags(target);
        if let Some(toolbar) = self.composer_toolbar(target).borrow().as_ref() {
            toolbar.updating.set(true);
        }
        self.clear_composer_mentions(target);
        self.clear_composer_entities(target);
        let buffer = self.composer_text_view(target).buffer();
        buffer.set_text(&draft.text);
        let length = buffer.char_count().max(0) as usize;
        for span in &draft.styles {
            if span.start >= span.end || span.end > length {
                continue;
            }
            let start = buffer.iter_at_offset(span.start as i32);
            let end = buffer.iter_at_offset(span.end as i32);
            for (enabled, name) in [
                (span.style.bold, COMPOSER_BOLD_TAG),
                (span.style.italic, COMPOSER_ITALIC_TAG),
                (span.style.underline, COMPOSER_UNDERLINE_TAG),
                (span.style.strike, COMPOSER_STRIKE_TAG),
                (span.style.code, COMPOSER_CODE_TAG),
            ] {
                if enabled {
                    buffer.apply_tag_by_name(name, &start, &end);
                }
            }
        }
        for span in &draft.blocks {
            if span.start >= span.end || span.end > length {
                continue;
            }
            let tag = match span.kind {
                ComposerBlockKind::BulletedList => COMPOSER_BULLETED_LIST_TAG,
                ComposerBlockKind::NumberedList => COMPOSER_NUMBERED_LIST_TAG,
                ComposerBlockKind::Quote => COMPOSER_QUOTE_TAG,
                ComposerBlockKind::Preformatted => COMPOSER_PREFORMATTED_TAG,
            };
            buffer.apply_tag_by_name(
                tag,
                &buffer.iter_at_offset(span.start as i32),
                &buffer.iter_at_offset(span.end as i32),
            );
        }
        for mention in &draft.mentions {
            self.add_composer_mention(target, mention.clone());
        }
        for entity in &draft.entities {
            self.add_composer_entity(target, entity.clone());
        }
        if let Some(toolbar) = self.composer_toolbar(target).borrow().as_ref() {
            toolbar.updating.set(false);
        }
        self.set_composer_attachments(
            target,
            draft
                .attachments
                .iter()
                .filter(|attachment| attachment.path.is_file())
                .cloned()
                .collect(),
        );
        self.refresh_composer_toolbar(target);
    }

    fn set_composer_canonical_text(&self, target: ComposerTarget, text: &str) {
        let names = self.imp().workspace.user_directory.user_names.borrow();
        let hydrated = hydrate_composer_mentions(text, &names);
        drop(names);
        if let Some(toolbar) = self.composer_toolbar(target).borrow().as_ref() {
            toolbar.updating.set(true);
        }
        self.clear_composer_mentions(target);
        self.clear_composer_entities(target);
        self.composer_text_view(target)
            .buffer()
            .set_text(&hydrated.text);
        for mention in hydrated.mentions {
            self.add_composer_mention(target, mention);
        }
        if let Some(toolbar) = self.composer_toolbar(target).borrow().as_ref() {
            toolbar.updating.set(false);
        }
        self.set_composer_attachments(target, Vec::new());
        self.refresh_composer_toolbar(target);
    }

    fn setup_composer_completion(&self, target: ComposerTarget) {
        let text_view = self.composer_text_view(target);
        let popover = gtk::Popover::new();
        popover.set_parent(&text_view);
        // Autohide popovers take focus when they open, which immediately trips
        // the composer's focus-loss dismissal and prevents keyboard completion.
        // We already dismiss explicitly when focus leaves the composer.
        popover.set_autohide(false);
        popover.set_has_arrow(true);
        popover.set_position(gtk::PositionType::Bottom);

        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.set_activate_on_single_click(true);
        list.update_property(&[gtk::accessible::Property::Label("Composer suggestions")]);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroller.set_min_content_width(280);
        scroller.set_max_content_height(320);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&list));
        popover.set_child(Some(&scroller));

        let completion = ComposerCompletion {
            popover: popover.clone(),
            list: list.clone(),
            entries: Vec::new(),
            token: None,
            matches: None,
        };
        *self.composer_completion(target).borrow_mut() = Some(completion);

        let weak_window = self.downgrade();
        list.connect_row_activated(move |_, _| {
            if let Some(window) = weak_window.upgrade() {
                window.accept_composer_completion(target);
            }
        });

        let weak_window = self.downgrade();
        text_view.buffer().connect_changed(move |buffer| {
            if let Some(window) = weak_window.upgrade() {
                let mut first = buffer.start_iter();
                while !first.is_end() && first.char().is_whitespace() {
                    first.forward_char();
                }
                window.literal_send_button(target).set_visible(
                    window.message_edit_target() != Some(target) && first.char() == '/',
                );
                window.refresh_composer_completion(target);
            }
        });

        let weak_window = self.downgrade();
        text_view.buffer().connect_mark_set(move |_, _, mark| {
            if mark.name().as_deref() == Some("insert") {
                if let Some(window) = weak_window.upgrade() {
                    window.refresh_composer_completion(target);
                }
            }
        });

        let weak_window = self.downgrade();
        text_view.connect_has_focus_notify(move |text_view| {
            if text_view.has_focus() {
                return;
            }
            let weak_window = weak_window.clone();
            glib::idle_add_local_once(move || {
                if let Some(window) = weak_window.upgrade() {
                    if !window.composer_text_view(target).has_focus() {
                        window.dismiss_composer_completion(target);
                    }
                }
            });
        });

        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_window = self.downgrade();
        controller.connect_key_pressed(move |_, key, _, state| {
            weak_window
                .upgrade()
                .map_or(glib::Propagation::Proceed, |window| {
                    window.handle_composer_completion_key(target, key, state)
                })
        });
        text_view.add_controller(controller);
    }

    fn composer_mention_candidates(&self) -> Vec<MentionCandidate> {
        let workspace = &self.imp().workspace;
        let discovered_users = workspace.user_directory.discovered_users.borrow();
        let known_users = workspace.users.borrow();
        all_mention_candidates(
            discovered_users.iter().chain(known_users.values()),
            &workspace.user_directory.user_groups.borrow(),
        )
    }

    fn cached_mention_index(&self) -> Rc<MentionCompletionIndex> {
        let key = mention_index_key(&self.imp().workspace);
        self.imp()
            .completion_indexes
            .borrow_mut()
            .mentions
            .get_or_build(&key, || {
                mention_completion_index(&self.composer_mention_candidates())
            })
    }

    fn cached_channel_index(&self) -> Rc<ChannelCompletionIndex> {
        let imp = self.imp();
        let key = channel_index_key(&imp.discovered_channels, &imp.workspace);
        imp.completion_indexes
            .borrow_mut()
            .channels
            .get_or_build(&key, || {
                channel_completion_index(&channel_candidates(
                    imp.discovered_channels
                        .borrow()
                        .iter()
                        .chain(imp.workspace.conversations.borrow().iter()),
                ))
            })
    }

    fn cached_emoji_index(&self) -> Rc<EmojiCompletionIndex> {
        let imp = self.imp();
        imp.completion_indexes
            .borrow_mut()
            .emoji
            .get_or_build(&[imp.custom_emojis.stamp()], || {
                let custom_emojis = imp.custom_emojis.borrow();
                emoji_completion_index(EmojiCatalog::new(&custom_emojis).entries())
            })
    }

    /// Whether the caret sits in an `@`, `#` or `:` token, so new data can
    /// change the suggestions. Without one there is nothing to refresh.
    fn composer_completion_is_active(&self, target: ComposerTarget) -> bool {
        self.composer_completion(target)
            .borrow()
            .as_ref()
            .is_some_and(|completion| completion.token.is_some())
    }

    /// Coalesces suggestion refreshes after data changes into the next frame
    /// flush, and skips them while no completion is active.
    fn invalidate_composer_completions(&self) {
        if COMPOSER_TARGETS
            .into_iter()
            .any(|target| self.composer_completion_is_active(target))
        {
            self.queue_ui_invalidations(UiInvalidations::COMPLETION);
        }
    }

    fn refresh_composer_completion(&self, target: ComposerTarget) {
        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        let text = text_view_text(&text_view);
        let caret = buffer.cursor_position().max(0) as usize;
        let mention_token = mention_token_at_caret(&text, caret).filter(|token| {
            !self.composer_range_intersects_semantic(target, token.start, token.end)
        });
        let channel_token = channel_token_at_caret(&text, caret).filter(|token| {
            !self.composer_range_intersects_semantic(target, token.start, token.end)
        });
        if mention_token.is_some() || channel_token.is_some() {
            self.request_discovery();
        }
        let mut matches = self
            .composer_completion(target)
            .borrow_mut()
            .as_mut()
            .and_then(|completion| completion.matches.take());
        let query = crate::composer::slash_command_query(&text, caret)
            .filter(|_| self.message_edit_target() != Some(target));
        let (token, entries) = if let Some(query) = query {
            let imp = self.imp();
            if !imp.slash_catalog_denied.get()
                && imp
                    .command_refresh
                    .get()
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
                && self.send_command(RuntimeCommand::DiscoverSlashCommands)
            {
                imp.command_refresh.set(Some(Instant::now()));
            }
            matches = None;
            let known = imp.slash_commands.borrow();
            let learned = imp.learned_commands.borrow();
            let entries = if learned.contains(&query) || known.contains(&query) {
                vec![]
            } else {
                learned
                    .iter()
                    .chain(known.iter().filter(|name| !learned.contains(*name)))
                    .filter(|name| name.starts_with(&query))
                    .take(COMPOSER_COMPLETION_LIMIT)
                    .cloned()
                    .map(ComposerCompletionEntry::Command)
                    .collect()
            };
            (Some(ComposerCompletionToken::Command), entries)
        } else if let Some(token) = mention_token {
            let index = self.cached_mention_index();
            let entries = search_mention_index(
                &index,
                &token.query,
                &mut matches,
                COMPOSER_COMPLETION_LIMIT,
            )
            .into_iter()
            .map(ComposerCompletionEntry::Mention)
            .collect();
            (Some(ComposerCompletionToken::Mention(token)), entries)
        } else if let Some(token) = channel_token {
            let index = self.cached_channel_index();
            let entries = search_channel_index(
                &index,
                &token.query,
                &mut matches,
                COMPOSER_COMPLETION_LIMIT,
            )
            .into_iter()
            .map(ComposerCompletionEntry::Channel)
            .collect();
            (Some(ComposerCompletionToken::Channel(token)), entries)
        } else {
            let token = emoji_token_at_caret(&text, caret);
            let entries = token.as_ref().map_or_else(Vec::new, |token| {
                let index = self.cached_emoji_index();
                search_emoji_index(
                    &index,
                    &token.query,
                    &mut matches,
                    COMPOSER_COMPLETION_LIMIT,
                )
                .into_iter()
                .map(ComposerCompletionEntry::Emoji)
                .collect::<Vec<_>>()
            });
            if token.is_none() {
                matches = None;
            }
            (token.map(ComposerCompletionToken::Emoji), entries)
        };
        let completion_list_label = match token {
            Some(ComposerCompletionToken::Command) => "Slash commands",
            Some(ComposerCompletionToken::Mention(_)) => "Mention suggestions",
            Some(ComposerCompletionToken::Channel(_)) => "Channel suggestions",
            _ => "Emoji suggestions",
        };

        let mut completion_ref = self.composer_completion(target).borrow_mut();
        let Some(completion) = completion_ref.as_mut() else {
            return;
        };
        completion.token = token;
        completion.matches = matches;
        let previous = std::mem::replace(&mut completion.entries, entries);

        // Rows whose entry is unchanged keep their widgets; only the rest is
        // rebuilt, so a keystroke that leaves the top suggestions alone
        // creates no widgets.
        let kept = common_prefix_len(&previous, &completion.entries);
        while let Some(row) = completion.list.row_at_index(kept as i32) {
            completion.list.remove(&row);
        }
        if completion.entries.is_empty() {
            text_view.update_property(&[gtk::accessible::Property::Description("")]);
            completion.popover.popdown();
            return;
        }

        completion
            .list
            .update_property(&[gtk::accessible::Property::Label(completion_list_label)]);
        for entry in &completion.entries[kept..] {
            completion.list.append(&composer_completion_row(entry));
        }
        completion
            .list
            .select_row(completion.list.row_at_index(0).as_ref());
        text_view.update_property(&[gtk::accessible::Property::Description(
            &composer_completion_description(&completion.entries[0], 0, completion.entries.len()),
        )]);
        let insert = buffer.iter_at_offset(buffer.cursor_position());
        completion
            .popover
            .set_pointing_to(Some(&text_view.iter_location(&insert)));
        completion.popover.popup();
        record_test_composer_completion_ready(target, completion);
    }

    fn dismiss_composer_completion(&self, target: ComposerTarget) {
        let mut completion_ref = self.composer_completion(target).borrow_mut();
        if let Some(completion) = completion_ref.as_mut() {
            completion.token = None;
            completion.matches = None;
            completion.entries.clear();
            completion.popover.popdown();
        }
        self.composer_text_view(target)
            .update_property(&[gtk::accessible::Property::Description("")]);
    }

    fn move_composer_completion_selection(
        &self,
        target: ComposerTarget,
        movement: EmojiPickerMove,
    ) {
        let completion_ref = self.composer_completion(target).borrow();
        let Some(completion) = completion_ref.as_ref() else {
            return;
        };
        let current = completion
            .list
            .selected_row()
            .map(|row| row.index().max(0) as usize);
        if let Some(next) = move_emoji_picker_selection(current, completion.entries.len(), movement)
        {
            completion
                .list
                .select_row(completion.list.row_at_index(next as i32).as_ref());
            if let Some(entry) = completion.entries.get(next) {
                self.composer_text_view(target).update_property(&[
                    gtk::accessible::Property::Description(&composer_completion_description(
                        entry,
                        next,
                        completion.entries.len(),
                    )),
                ]);
            }
            record_test_composer_completion_ready(target, completion);
        }
    }

    fn accept_composer_completion(&self, target: ComposerTarget) {
        let selection = {
            let completion_ref = self.composer_completion(target).borrow();
            let Some(completion) = completion_ref.as_ref() else {
                return;
            };
            let Some(token) = completion.token.clone() else {
                return;
            };
            let index = completion
                .list
                .selected_row()
                .map_or(0, |row| row.index().max(0) as usize);
            let Some(entry) = completion.entries.get(index) else {
                return;
            };
            (token, entry.clone())
        };

        let text_view = self.composer_text_view(target);
        let buffer = text_view.buffer();
        let text = text_view_text(&text_view);
        match selection {
            (ComposerCompletionToken::Command, ComposerCompletionEntry::Command(name)) => {
                let Some(query) = crate::composer::slash_command_query(
                    &text,
                    buffer.cursor_position().max(0) as usize,
                ) else {
                    return;
                };
                if !name.starts_with(&query) {
                    return;
                }
                buffer.begin_user_action();
                buffer.delete(&mut buffer.start_iter(), &mut buffer.end_iter());
                buffer.insert_at_cursor(&format!("{name} "));
                buffer.end_user_action();
            }
            (ComposerCompletionToken::Emoji(token), ComposerCompletionEntry::Emoji(entry)) => {
                let (updated, caret) = replace_emoji_token(&text, &token, &entry.name);
                let replacement = updated
                    .chars()
                    .skip(token.start)
                    .take(caret.saturating_sub(token.start))
                    .collect::<String>();
                let mut start = buffer.iter_at_offset(token.start as i32);
                let mut end = buffer.iter_at_offset(token.end as i32);
                buffer.begin_user_action();
                buffer.delete(&mut start, &mut end);
                buffer.insert(&mut start, &replacement);
                buffer.place_cursor(&buffer.iter_at_offset(caret as i32));
                buffer.end_user_action();
                record_test_composer_completion(
                    self.imp(),
                    target,
                    TestComposerCompletion::Emoji(&entry.name),
                );
            }
            (
                ComposerCompletionToken::Mention(token),
                ComposerCompletionEntry::Mention(candidate),
            ) => {
                let insertion = replace_mention_token(&text, &token, &candidate);
                let old_length = text.chars().count();
                let new_length = insertion.text.chars().count();
                let replacement_length =
                    new_length.saturating_sub(old_length.saturating_sub(token.end - token.start));
                let replacement = insertion
                    .text
                    .chars()
                    .skip(token.start)
                    .take(replacement_length)
                    .collect::<String>();
                let mut start = buffer.iter_at_offset(token.start as i32);
                let mut end = buffer.iter_at_offset(token.end as i32);
                buffer.begin_user_action();
                buffer.delete(&mut start, &mut end);
                buffer.insert(&mut start, &replacement);
                buffer.place_cursor(&buffer.iter_at_offset(insertion.caret as i32));
                buffer.end_user_action();
                self.add_composer_mention(target, insertion.span);
                let serialized = self.composer_canonical_text(target);
                record_test_composer_completion(
                    self.imp(),
                    target,
                    TestComposerCompletion::Mention {
                        user_id: &candidate.user_id,
                        serialized: &serialized,
                    },
                );
            }
            (
                ComposerCompletionToken::Channel(token),
                ComposerCompletionEntry::Channel(candidate),
            ) => {
                let insertion = replace_channel_token(&text, &token, &candidate);
                let old_length = text.chars().count();
                let new_length = insertion.text.chars().count();
                let replacement_length =
                    new_length.saturating_sub(old_length.saturating_sub(token.end - token.start));
                let replacement = insertion
                    .text
                    .chars()
                    .skip(token.start)
                    .take(replacement_length)
                    .collect::<String>();
                let mut start = buffer.iter_at_offset(token.start as i32);
                let mut end = buffer.iter_at_offset(token.end as i32);
                buffer.begin_user_action();
                buffer.delete(&mut start, &mut end);
                buffer.insert(&mut start, &replacement);
                buffer.place_cursor(&buffer.iter_at_offset(insertion.caret as i32));
                buffer.end_user_action();
                self.add_composer_entity(target, insertion.span);
                let serialized = self.composer_canonical_text(target);
                record_test_composer_completion(
                    self.imp(),
                    target,
                    TestComposerCompletion::Channel {
                        channel_id: &candidate.channel_id,
                        serialized: &serialized,
                    },
                );
            }
            _ => return,
        }
        self.dismiss_composer_completion(target);
        text_view.grab_focus();
    }

    fn handle_composer_completion_key(
        &self,
        target: ComposerTarget,
        key: gtk::gdk::Key,
        state: gtk::gdk::ModifierType,
    ) -> glib::Propagation {
        let draft = self.composer_rich_draft(target);
        let empty = draft.text.is_empty() && draft.attachments.is_empty();
        let is_editing_this_target = self.message_edit_target() == Some(target);
        if !is_editing_this_target
            && draft.text.trim_start().starts_with('/')
            && matches!(key, gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter)
            && state & gtk::accelerator_get_default_mod_mask() == gtk::gdk::ModifierType::ALT_MASK
        {
            self.submit_composer_as(target, true);
            return glib::Propagation::Stop;
        }
        match message_edit_key_action(key, state, empty, is_editing_this_target) {
            MessageEditKeyAction::Start if self.start_message_edit(target) => {
                return glib::Propagation::Stop;
            }
            MessageEditKeyAction::Cancel if is_editing_this_target => {
                self.cancel_message_edit();
                return glib::Propagation::Stop;
            }
            MessageEditKeyAction::Start
            | MessageEditKeyAction::Cancel
            | MessageEditKeyAction::Ignore => {}
        }
        let is_open = {
            let completion_ref = self.composer_completion(target).borrow();
            completion_ref
                .as_ref()
                .is_some_and(|completion| completion.popover.is_visible())
        };
        if !is_open {
            return glib::Propagation::Proceed;
        }

        match completion_key_action(key, state) {
            CompletionKeyAction::Previous => {
                self.move_composer_completion_selection(target, EmojiPickerMove::Previous)
            }
            CompletionKeyAction::Next => {
                self.move_composer_completion_selection(target, EmojiPickerMove::Next)
            }
            CompletionKeyAction::Accept => self.accept_composer_completion(target),
            CompletionKeyAction::Dismiss => self.dismiss_composer_completion(target),
            CompletionKeyAction::Ignore => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    fn handle_runtime_event(&self, event: RuntimeEvent, coalesced_patches: usize) {
        let started = Instant::now();
        let RuntimeEvent { meta, kind } = event;

        match kind {
            RuntimeEventKind::WorkspaceLifecycle(event) => {
                self.apply_workspace_lifecycle(event);
            }
            RuntimeEventKind::Status(status) => {
                if !self.imp().connect_requested.get() {
                    self.set_status(&status);
                }
            }
            RuntimeEventKind::Error(error) => {
                self.handle_runtime_error(&meta.context, &error);
            }
            RuntimeEventKind::RuntimeStartFailed(error) => self.show_session_error(&error.message),
            RuntimeEventKind::SignedOut => {
                self.imp().connect_requested.set(false);
                self.clear_last_conversation();
                self.show_login("Choose a workspace to continue");
            }
            RuntimeEventKind::Authenticated(auth) => {
                if !self.imp().connect_requested.get() {
                    self.show_workspace(auth);
                    self.schedule_startup_discovery();
                    // Feeds the Threads rail pill before the view is opened.
                    self.load_followed_threads(None);
                }
            }
            RuntimeEventKind::WorkspacePatch(patch) => {
                self.apply_workspace_patch(&patch, coalesced_patches);
            }
            RuntimeEventKind::ConversationsSynchronized => {
                if !self.imp().connect_requested.get() {
                    self.imp()
                        .pending_opened_conversation_ids
                        .borrow_mut()
                        .clear();
                    if conversation_sync_completion_needs_catalog_sync(
                        self.imp().workspace_ready.get(),
                    ) {
                        self.sync_conversations_from_catalog();
                    }
                    let explicit_intent_opened = self.activate_pending_navigation_intents();
                    self.restore_last_conversation(true, explicit_intent_opened);
                    self.restore_workspace_status();
                }
            }
            RuntimeEventKind::ConversationsLoadFailed(error) => {
                if !self.imp().connect_requested.get() {
                    self.show_conversation_load_error(&error.message);
                }
            }
            RuntimeEventKind::ConversationChannelsDiscovered(channels) => {
                self.imp()
                    .workspace
                    .user_directory
                    .discovery
                    .complete(std::time::Instant::now());
                *self.imp().discovered_channels.borrow_mut() = Arc::new(channels);
                self.invalidate_composer_completions();
                self.invalidate_conversation_picker();
                self.queue_ui_invalidations(UiInvalidations::MAIN | UiInvalidations::THREAD);
            }
            RuntimeEventKind::DiscoveredChannelsHydrated(channels) => {
                {
                    let mut discovered = self.imp().discovered_channels.borrow_mut();
                    let discovered = Arc::make_mut(&mut discovered);
                    for channel in channels {
                        upsert_discovered_channel(discovered, channel);
                    }
                }
                self.invalidate_composer_completions();
                self.invalidate_conversation_picker();
                self.queue_ui_invalidations(UiInvalidations::MAIN | UiInvalidations::THREAD);
            }
            RuntimeEventKind::ChannelInfoLoaded { channel_id, result } => {
                let outcome = match &result {
                    // Readable, but direct messages stay out of the
                    // discovered channels, so remember not to ask again.
                    ChannelInfoResult::Found(_) if result.is_direct_message() => {
                        ChannelLookupOutcome::Permanent
                    }
                    ChannelInfoResult::Found(_) => ChannelLookupOutcome::Resolved,
                    ChannelInfoResult::NoAccess => ChannelLookupOutcome::NoAccess,
                    ChannelInfoResult::Unavailable => ChannelLookupOutcome::Permanent,
                    ChannelInfoResult::Failed => ChannelLookupOutcome::Transient,
                };
                let finish = self
                    .imp()
                    .workspace
                    .user_directory
                    .channel_lookups
                    .borrow_mut()
                    .finish(&channel_id, outcome);
                if let Some(next) = finish.next {
                    self.send_command(RuntimeCommand::LoadChannelInfo { channel_id: next });
                }
                if let Some(delay) = finish.retry_after {
                    self.schedule_channel_lookup_retry(channel_id, delay);
                }
                if outcome == ChannelLookupOutcome::NoAccess {
                    self.queue_ui_invalidations(UiInvalidations::MAIN | UiInvalidations::THREAD);
                }
                let is_channel = !result.is_direct_message();
                if let (ChannelInfoResult::Found(conversation), true) = (result, is_channel) {
                    upsert_discovered_channel(
                        Arc::make_mut(&mut self.imp().discovered_channels.borrow_mut()),
                        *conversation,
                    );
                    self.invalidate_composer_completions();
                    self.invalidate_conversation_picker();
                    self.queue_ui_invalidations(UiInvalidations::MAIN | UiInvalidations::THREAD);
                }
            }
            RuntimeEventKind::ConversationPeopleDiscovered(users) => {
                *self
                    .imp()
                    .workspace
                    .user_directory
                    .discovered_users
                    .borrow_mut() = users;
                self.invalidate_conversation_picker();
                self.invalidate_people_picker();
                self.invalidate_composer_completions();
            }
            RuntimeEventKind::UserGroupsDiscovered(groups) => {
                self.imp()
                    .workspace
                    .user_directory
                    .apply_user_groups(groups);
                self.invalidate_composer_completions();
            }
            RuntimeEventKind::ActivityHydrated(items) => {
                if self.imp().workspace.activity.borrow_mut().merge(items) {
                    self.activity_changed(false);
                }
            }
            RuntimeEventKind::ActivityBackfilled(items) => {
                if self.imp().workspace.activity.borrow_mut().merge(items) {
                    self.activity_changed(true);
                }
            }
            RuntimeEventKind::ActivityObserved(observation) => {
                self.observe_activity(observation);
            }
            RuntimeEventKind::ConversationOpenCompleted { channel_id } => {
                let title = self.conversation_title(&channel_id);
                self.select_conversation(&channel_id, &title);
            }
            RuntimeEventKind::ConversationUpdateCompleted { channel_id } => {
                if self.visible_channel_id().as_deref() == Some(channel_id.as_str()) {
                    self.refresh_current_conversation_title();
                }
                self.set_status(&gettext("People added"));
            }
            RuntimeEventKind::ConversationDetailsLoaded {
                channel_id,
                conversation,
            } => self.apply_channel_details(&channel_id, &conversation),
            RuntimeEventKind::ConversationDetailsUpdated {
                channel_id,
                conversation,
            } => {
                self.apply_channel_details(&channel_id, &conversation);
                self.set_status(&gettext("Conversation updated"));
            }
            RuntimeEventKind::ConversationMembersLoaded {
                channel_id,
                user_ids,
                complete,
            } => crate::channel_details_dialog::append_members(&channel_id, &user_ids, complete),
            RuntimeEventKind::ConversationStarUpdateCompleted {
                channel_id,
                starred,
            } => {
                self.refresh_channel_details(&channel_id, true);
                self.set_status(&gettext(if starred {
                    "Conversation starred"
                } else {
                    "Conversation unstarred"
                }));
            }
            RuntimeEventKind::CurrentUserStatusUpdateCompleted {
                user_id: _,
                cleared,
            } => {
                self.imp().pending_status_update.borrow_mut().take();
                self.set_status(&gettext(if cleared {
                    "Status cleared"
                } else {
                    "Status updated"
                }));
            }
            RuntimeEventKind::ConversationLeft { channel_id } => {
                crate::channel_details_dialog::close(&channel_id);
                self.set_status(&gettext("Left channel"));
            }
            RuntimeEventKind::AttentionNotificationCandidate {
                channel_id,
                message,
                decision,
            } => self.handle_attention_notification_candidate(&channel_id, &message, &decision),
            RuntimeEventKind::HistoryLoadCompleted {
                channel_id,
                has_more,
                next_cursor,
                append_older,
                cached,
            } => {
                let outcome = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .complete_history_load(
                        &channel_id,
                        has_more,
                        next_cursor,
                        append_older,
                        cached,
                    );
                if append_older {
                    self.finish_loading_older(&channel_id, None);
                }
                if outcome.visible {
                    if outcome.render {
                        let rendered_messages = self
                            .imp()
                            .workspace
                            .view
                            .borrow()
                            .channel_messages_shared(&channel_id);
                        self.populate_history_with_scroll(
                            &channel_id,
                            rendered_messages,
                            timeline_scroll_behavior(
                                outcome
                                    .scroll
                                    .unwrap_or(WorkspaceScrollBehavior::StickToBottom),
                            ),
                        );
                    }
                    if !cached {
                        self.restore_workspace_status();
                    }
                }
            }
            RuntimeEventKind::ThreadLoadCompleted {
                channel_id,
                thread_ts,
                has_more,
                next_cursor,
                append_older,
            } => {
                let outcome = self.imp().workspace.view.borrow_mut().complete_thread_load(
                    &channel_id,
                    &thread_ts,
                    has_more,
                    next_cursor,
                    append_older,
                );
                if append_older {
                    self.finish_loading_older(&channel_id, Some(&thread_ts));
                }
                if let ThreadApplyOutcome::Applied { scroll, render } = outcome {
                    if render {
                        let rendered_messages = self
                            .imp()
                            .workspace
                            .view
                            .borrow()
                            .current_thread_messages_shared();
                        self.request_user_names(&rendered_messages);
                        self.populate_thread(
                            &channel_id,
                            &thread_ts,
                            rendered_messages,
                            timeline_scroll_behavior(scroll),
                        );
                    }
                    self.restore_workspace_status();
                }
            }
            RuntimeEventKind::MessageContextLoadCompleted {
                location,
                message_timestamps,
            } => {
                let message_timestamps = message_timestamps.into_iter().collect::<HashSet<_>>();
                let messages = {
                    let view = self.imp().workspace.view.borrow();
                    let canonical = if location.thread_ts().is_some() {
                        view.current_thread_messages()
                    } else {
                        view.channel_tail_messages(location.channel_id())
                    };
                    canonical
                        .iter()
                        .filter(|message| message_timestamps.contains(&message.ts))
                        .cloned()
                        .collect()
                };
                let visible = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .apply_message_context(&location, messages);
                if visible {
                    if let Some(thread_ts) = location.thread_ts() {
                        let messages = self
                            .imp()
                            .workspace
                            .view
                            .borrow()
                            .current_thread_messages_shared();
                        self.populate_thread(
                            location.channel_id(),
                            thread_ts,
                            messages,
                            TimelineScrollBehavior::Preserve,
                        );
                    } else {
                        let messages = self
                            .imp()
                            .workspace
                            .view
                            .borrow()
                            .channel_messages_shared(location.channel_id());
                        self.populate_history_with_scroll(
                            location.channel_id(),
                            messages,
                            TimelineScrollBehavior::Preserve,
                        );
                    }
                    self.restore_workspace_status();
                } else {
                    self.recover_missing_message_context(&location);
                }
            }
            // A reply that lands after switching to a local name search.
            RuntimeEventKind::SearchLoaded(_)
                if crate::secondary_views::SearchScope::from_index(
                    self.imp().search_type_dropdown.selected(),
                )
                .is_local() => {}
            RuntimeEventKind::SearchLoaded(results) => {
                let visible = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .apply_search_results(results);
                if visible {
                    let results = self.imp().workspace.view.borrow().search_results().to_vec();
                    self.populate_search_results(results);
                }
            }
            RuntimeEventKind::FilesLoaded(files) => {
                let visible = self.imp().workspace.view.borrow_mut().apply_files(files);
                if visible {
                    let files = self.imp().workspace.view.borrow().files().to_vec();
                    self.populate_files(files);
                }
            }
            RuntimeEventKind::FileLoaded {
                file,
                share_requested,
            } => {
                let visible = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .apply_files(vec![*file]);
                if visible {
                    let files = self.imp().workspace.view.borrow().files().to_vec();
                    self.populate_files(files);
                    if share_requested {
                        self.set_status(&gettext("Sharing existing files is not supported yet."));
                    }
                }
            }
            RuntimeEventKind::FollowedThreadsLoaded {
                keys,
                next_cursor,
                append,
            } => {
                let visible = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .apply_followed_threads(keys, next_cursor, append);
                self.refresh_threads_badge();
                if visible {
                    self.populate_threads();
                }
            }
            RuntimeEventKind::SavedItemsLoaded(items) => {
                let visible = self.imp().workspace.view.borrow_mut().apply_saved(items);
                if visible {
                    let items = self.imp().workspace.view.borrow().saved_items().to_vec();
                    self.populate_saved_items(items);
                }
            }
            RuntimeEventKind::RealtimeStatusChanged(status) => self.set_realtime_status(status),
            RuntimeEventKind::WorkspaceRefreshRequested => self.refresh_conversations(),
            RuntimeEventKind::Huddle(event) => self.handle_huddle_event(event),
            RuntimeEventKind::UserProfileLoadCompleted { user_id } => {
                self.refresh_profile_dialog(&user_id);
                let imp = self.imp();
                let expected = imp.pending_profile_user_id.borrow().clone();
                if accepts_user_profile_completion(
                    imp.profile_visible.get(),
                    expected.as_deref(),
                    &user_id,
                ) {
                    imp.pending_profile_user_id.borrow_mut().take();
                }
            }
            RuntimeEventKind::SlashCatalogDenied => {
                // Discovery is optional. Only an explicit submission should
                // report a command failure or offer the Slack handoff.
                self.imp().slash_catalog_denied.set(true);
            }
            RuntimeEventKind::SlashCommandsLoaded(names) => {
                self.imp().slash_catalog_denied.set(false);
                self.imp().slash_commands.replace(names);
                self.invalidate_composer_completions();
            }
            RuntimeEventKind::EmojiCatalogLoaded(emojis) => self.replace_custom_emojis(emojis),
            RuntimeEventKind::WorkspaceThemeLoaded(theme) => self.apply_workspace_theme(&theme),
            RuntimeEventKind::WorkspaceIconLoaded(url) => {
                // Skips a late result from a workspace that was reset meanwhile.
                if self.imp().workspace_name.borrow().is_some() {
                    *self.imp().workspace_icon_url.borrow_mut() = Some(url.clone());
                    self.send_image_asset_requests(vec![(url.clone(), url.clone())]);
                    self.patch_image_asset(&url);
                }
            }
            RuntimeEventKind::ImageAssetLoaded { key, asset } => {
                crate::debug::log(
                    "ui",
                    &format!("ImageAssetLoaded key={}", crate::debug::url_for_log(&key)),
                );
                let imp = self.imp();
                imp.pending_image_assets.borrow_mut().remove(&key);
                imp.failed_image_assets.borrow_mut().remove(&key);
                if key.is_empty()
                    || key.len() > IMAGE_ASSET_SOURCE_MAX_BYTES
                    || !asset.matches_source(&key)
                {
                    self.mark_image_asset_failed(&key);
                    return;
                }
                let Some(evicted) = imp.image_assets.borrow_mut().insert(key.clone(), asset) else {
                    self.mark_image_asset_failed(&key);
                    return;
                };
                crate::timeline::cache::forget_asset_miss(&key);
                for evicted_key in evicted {
                    self.patch_image_asset(&evicted_key);
                }
                self.patch_image_asset(&key);
            }
            RuntimeEventKind::ImageAssetFailed { key } => {
                crate::debug::log(
                    "ui",
                    &format!("ImageAssetFailed key={}", crate::debug::url_for_log(&key)),
                );
                self.mark_image_asset_failed(&key);
            }
            RuntimeEventKind::MediaLoaded {
                url,
                name: _,
                path,
                mime_type,
            } => {
                let is_current = self
                    .imp()
                    .media_viewer
                    .borrow()
                    .as_ref()
                    .and_then(|viewer| viewer.gallery.get(viewer.index))
                    .is_some_and(|item| item.url == url);
                if is_current {
                    self.present_loaded_media(path, &mime_type);
                }
            }
            RuntimeEventKind::AttachmentDownloadProgress { fraction, label } => {
                self.set_status(&format!("{label} ({:.0}%)", fraction * 100.0));
            }
            RuntimeEventKind::AttachmentDownloaded { url: _, name, path } => {
                self.launch_external_file(&path, move |window, outcome| match outcome {
                    ExternalLaunch::Opened => window.set_status(&format!("Opened {name}")),
                    ExternalLaunch::Dismissed => {}
                    ExternalLaunch::Failed(error) => {
                        window.set_status(&format!("Could not open {name}: {error}"))
                    }
                });
            }
            RuntimeEventKind::MessagePermalinkResolved { handoff } => {
                let weak_window = self.downgrade();
                let fallback = matches!(
                    handoff.provenance,
                    HandoffProvenance::ConstructedFallback(_)
                );
                let done: ExternalOpenCompletion =
                    Box::new(move |result| {
                        let Some(window) = weak_window.upgrade() else {
                            return;
                        };
                        match result {
                            Ok(()) if fallback => window
                                .set_status("Opened a fallback Slack link to complete the action"),
                            Ok(()) => window.set_status("Opened in Slack to complete the action"),
                            Err(error) => window
                                .set_status(&format!("Failed to open message in Slack: {error}")),
                        }
                    });
                open_resolved_handoff(&SystemExternalOpener(self), &handoff, done);
            }
            RuntimeEventKind::MessageActionCompleted { control_handle } => {
                self.finish_message_action(&control_handle, true);
                self.set_status("Action sent");
            }
            RuntimeEventKind::MessageActionFailed {
                control_handle,
                failure,
            } => {
                self.finish_message_action(&control_handle, false);
                self.set_status(&format!("Action failed: {}", failure.message));
            }
            RuntimeEventKind::MessagePostCompleted {
                channel_id,
                message_ts,
                thread_ts,
            } => {
                self.complete_submitted_draft(&channel_id, thread_ts.as_deref());
                if self.mutation_target_is_active(&channel_id, thread_ts.as_deref()) {
                    let target = if thread_ts.is_some() {
                        ComposerTarget::Thread
                    } else {
                        ComposerTarget::Message
                    };
                    self.set_composer_submission_sensitive(target, true);
                    if target == ComposerTarget::Thread {
                        self.imp().thread_broadcast_check.set_active(false);
                    }
                    self.set_status("Message sent");
                }
                self.animate_sent_message_completion(
                    &channel_id,
                    &message_ts,
                    thread_ts.as_deref(),
                );
            }
            RuntimeEventKind::SlashCommandExecuted {
                channel_id,
                command,
                thread_ts,
                response,
            } => {
                self.imp()
                    .learned_commands
                    .borrow_mut()
                    .insert(command.clone());
                self.complete_submitted_draft(&channel_id, thread_ts.as_deref());
                if self.mutation_target_is_active(&channel_id, thread_ts.as_deref()) {
                    let target = if thread_ts.is_some() {
                        ComposerTarget::Thread
                    } else {
                        ComposerTarget::Message
                    };
                    self.set_composer_submission_sensitive(target, true);
                    if self.realtime_status().phase != RealtimePhase::Online {
                        self.reload_visible_messages();
                    }
                    self.set_status(&format!("Slack accepted {command}"));
                }
                // A private reply cannot be recovered by refreshing channel history.
                // Keep it out of the timeline, notifications and persistent storage.
                if let Some(text) = response.reply_text() {
                    let context = self.message_html_context(thread_ts.as_deref());
                    let dialog = command_reply_dialog(&command, &text, &context);
                    dialog.present(Some(self));
                }
            }
            RuntimeEventKind::MessageUpdateCompleted {
                channel_id,
                message_ts,
            } => {
                let edit_finished = self.finish_message_edit(&channel_id, &message_ts);
                if edit_finished
                    || self.visible_channel_id().as_deref() == Some(channel_id.as_str())
                {
                    self.set_status(&gettext("Message updated"));
                }
                if edit_finished {
                    self.activate_pending_navigation_intents();
                }
            }
            RuntimeEventKind::ReactionUpdateCompleted { projected, .. } => {
                self.set_status("Reaction updated");
                if !projected {
                    crate::debug::log(
                        "ui",
                        "ReactionProjectionSkipped reason=current_user_unavailable",
                    );
                }
            }
            RuntimeEventKind::SavedUpdated {
                channel_id,
                message_ts,
                saved,
                thread_ts: _,
            } => {
                self.set_status(if saved {
                    "Saved for later"
                } else {
                    "Removed from saved items"
                });
                let message = self.find_message(&channel_id, &message_ts);
                if self.imp().workspace.view.borrow_mut().apply_saved_update(
                    &channel_id,
                    &message_ts,
                    saved,
                    message,
                ) {
                    let items = self.imp().workspace.view.borrow().saved_items().to_vec();
                    self.populate_saved_items(items);
                }
            }
            RuntimeEventKind::FileUploadProgress { fraction, label } => {
                if let RuntimeTarget::Upload {
                    channel_id,
                    thread_ts,
                } = &meta.context.target
                {
                    if self.mutation_target_is_active(channel_id, thread_ts.as_deref()) {
                        let target = if thread_ts.is_some() {
                            ComposerTarget::Thread
                        } else {
                            ComposerTarget::Message
                        };
                        let upload_progress = self.composer_upload_progress(target);
                        upload_progress.set_visible(true);
                        upload_progress.set_fraction(fraction);
                        upload_progress.set_text(Some(&label));
                        self.set_status(&label);
                    }
                }
            }
            RuntimeEventKind::CanvasLoaded {
                file_id,
                title,
                permalink,
                edited,
                document,
            } => self.apply_canvas_loaded(
                &file_id,
                crate::canvas::CanvasHeader {
                    title,
                    permalink,
                    edited,
                },
                &document,
            ),
            RuntimeEventKind::CanvasFailed { file_id, error } => {
                self.apply_canvas_failed(&file_id, &error);
            }
            RuntimeEventKind::CanvasStale { file_id } => self.apply_canvas_stale(&file_id),
            RuntimeEventKind::CanvasTitles { titles } => self.apply_canvas_titles(&titles),
            RuntimeEventKind::FileUploaded(name) => {
                let upload_target = match &meta.context.target {
                    RuntimeTarget::Upload {
                        channel_id,
                        thread_ts,
                    } => Some((channel_id.as_str(), thread_ts.as_deref())),
                    _ => None,
                };
                if let Some((channel_id, thread_ts)) = upload_target {
                    if self.mutation_target_is_active(channel_id, thread_ts) {
                        let target = if thread_ts.is_some() {
                            ComposerTarget::Thread
                        } else {
                            ComposerTarget::Message
                        };
                        self.set_composer_submission_sensitive(target, true);
                        if target == ComposerTarget::Thread {
                            self.imp().thread_broadcast_check.set_active(false);
                        }
                        let upload_progress = self.composer_upload_progress(target);
                        upload_progress.set_visible(false);
                        upload_progress.set_fraction(0.0);
                        upload_progress.set_text(None);
                        self.set_status(&format!("Uploaded {name}"));
                    }
                    let submitted = self.draft_key(channel_id, thread_ts).and_then(|key| {
                        self.imp()
                            .pending_upload_drafts
                            .borrow_mut()
                            .remove(&key)
                            .flatten()
                    });
                    self.complete_upload_draft(channel_id, thread_ts, submitted.as_deref());
                }
            }
        }
        log_performance(started, |elapsed_ms| {
            if coalesced_patches > 1 {
                format!(
                    "runtime_event operation={:?} coalesced={coalesced_patches} elapsed_ms={:.2}",
                    meta.context.operation, elapsed_ms
                )
            } else {
                format!(
                    "runtime_event operation={:?} elapsed_ms={:.2}",
                    meta.context.operation, elapsed_ms
                )
            }
        });
    }

    fn queue_ui_invalidations(&self, invalidations: UiInvalidations) {
        if self
            .imp()
            .pending_ui_invalidations
            .borrow_mut()
            .queue(invalidations)
        {
            self.schedule_ui_invalidation_flush();
        }
    }

    fn schedule_ui_invalidation_flush(&self) {
        if self.imp().ui_flush_scheduled.replace(true) {
            return;
        }
        let weak_window = self.downgrade();
        self.add_tick_callback(move |_, _| {
            if let Some(window) = weak_window.upgrade() {
                window.flush_ui_invalidations();
            }
            glib::ControlFlow::Break
        });
    }

    /// Coalesces a full sidebar rebuild into the next frame flush. The
    /// rebuild reads current workspace state when it runs, and nothing in the
    /// callers depends on the list store being up to date before then.
    fn queue_sidebar_render(&self) {
        self.queue_ui_invalidations(UiInvalidations::SIDEBAR);
    }

    /// Coalesces incremental sidebar row updates into the next frame flush.
    fn queue_changed_conversations(&self, channel_ids: &[String]) {
        if self
            .imp()
            .pending_ui_invalidations
            .borrow_mut()
            .queue_sidebar_rows(channel_ids)
        {
            self.schedule_ui_invalidation_flush();
        }
    }

    /// Queues the sidebar render after a main-view switch. The navigation
    /// toggle group, composer visibility and back button are cheap and give
    /// immediate feedback, so they stay synchronous; only the expensive
    /// sidebar rebuild (which clears the stale row selection) is deferred.
    fn queue_sidebar_render_after_view_change(&self) {
        self.sync_workspace_chrome();
        self.queue_ui_invalidations(UiInvalidations::SIDEBAR | UiInvalidations::CANVAS);
    }

    fn flush_ui_invalidations(&self) {
        self.imp().ui_flush_scheduled.set(false);
        let (mut invalidations, dirty_sidebar_ids) =
            self.imp().pending_ui_invalidations.borrow_mut().take();
        if invalidations.is_empty() {
            return;
        }
        #[cfg(test)]
        self.imp()
            .ui_invalidation_flushes
            .set(self.imp().ui_invalidation_flushes.get() + 1);
        let started = Instant::now();

        if invalidations.contains(UiInvalidations::IMAGES) {
            let keys = std::mem::take(&mut *self.imp().arrived_image_keys.borrow_mut());
            invalidations.insert(self.apply_arrived_images(&keys));
        }

        let mut full_sidebar = invalidations.contains(UiInvalidations::SIDEBAR);
        if !full_sidebar && invalidations.contains(UiInvalidations::SIDEBAR_ROWS) {
            full_sidebar = !self.render_changed_conversations(&dirty_sidebar_ids);
        }
        if full_sidebar {
            self.render_conversations();
        }
        if invalidations.contains(UiInvalidations::ACTIVITY_BADGE) {
            self.refresh_activity_badge();
        }
        if invalidations.contains(UiInvalidations::THREADS_BADGE) {
            self.refresh_threads_badge();
        }
        if invalidations.contains(UiInvalidations::PICKER) {
            self.refresh_open_conversation_picker();
        }
        if invalidations.contains(UiInvalidations::PEOPLE_PICKER) {
            self.refresh_open_people_picker();
        }
        if invalidations.contains(UiInvalidations::COMPLETION) {
            for target in COMPOSER_TARGETS {
                if self.composer_completion_is_active(target) {
                    self.refresh_composer_completion(target);
                }
            }
        }
        if invalidations.contains(UiInvalidations::ACTIVITY) {
            self.rebuild_activity();
        }
        if invalidations.contains(UiInvalidations::TITLE) {
            self.refresh_workspace_title_status();
            self.refresh_current_conversation_title();
        }
        if invalidations.contains(UiInvalidations::CANVAS) {
            self.sync_canvas_tabs();
        }
        let main_rendered = invalidations.contains(UiInvalidations::MAIN)
            && self.current_main_view() == MainMessageView::Conversation;
        if invalidations.contains(UiInvalidations::MAIN) {
            self.rerender_current_main_messages();
        }
        if invalidations.contains(UiInvalidations::THREAD) {
            self.rerender_current_thread();
        }
        let main_marks = invalidations.contains(UiInvalidations::MAIN_READ_MARKS);
        let thread_marks = invalidations.contains(UiInvalidations::THREAD_READ_MARKS);
        if main_marks || thread_marks {
            // A timeline rendered in this flush already placed its separator.
            self.refresh_unread_separator_surfaces(
                main_marks && !main_rendered,
                thread_marks && !invalidations.contains(UiInvalidations::THREAD),
            );
            self.recheck_visible_reads(main_marks, thread_marks);
        }

        log_performance(started, |elapsed_ms| {
            format!(
                "ui_invalidation_flush flags={:#04x} elapsed_ms={:.2}",
                invalidations.0, elapsed_ms
            )
        });
    }

    fn configure_auth_ui(&self) {
        let imp = self.imp();
        if let Some(client_id) = config::slack_client_id() {
            imp.client_id_entry.set_text(&client_id);
        } else {
            imp.setup_hint_label.set_label(&format!(
                "Use redirect URL {} in the Slack app settings.",
                auth::OAuthConfig::new("").redirect_uri()
            ));
        }
        self.update_auth_mode_ui();
    }

    fn update_auth_mode_ui(&self) {
        let imp = self.imp();
        let browser_session = imp.browser_session_check.is_active();
        let has_packaged_client_id = config::slack_client_id().is_some();

        imp.client_id_entry
            .set_visible(!browser_session && !has_packaged_client_id);
        imp.xoxc_token_entry.set_visible(browser_session);
        imp.xoxd_token_entry.set_visible(browser_session);
        imp.user_agent_entry.set_visible(browser_session);
        imp.browser_session_howto_link.set_visible(browser_session);

        if browser_session {
            imp.auth_intro_label.set_label(
                "Paste browser-session credentials. They will be stored in the system keyring.",
            );
            imp.setup_hint_label.set_visible(true);
            imp.setup_hint_label.set_label(
                "Paste xoxc and xoxd from the same browser. Enterprise Slack may require its exact navigator.userAgent; if that still fails, use OAuth because Conduit cannot imitate browser TLS.",
            );
            imp.connect_button.set_label("Import Browser Session");
        } else {
            imp.auth_intro_label.set_label(
                "Approve Conduit in your browser. Your Slack token will be stored in the system keyring.",
            );
            imp.setup_hint_label.set_visible(!has_packaged_client_id);
            imp.setup_hint_label.set_label(&format!(
                "Use redirect URL {} in the Slack app settings.",
                auth::OAuthConfig::new("").redirect_uri()
            ));
            imp.connect_button.set_label("Connect Workspace");
        }
    }

    fn start_auth(&self) {
        if self.imp().browser_session_check.is_active() {
            self.start_browser_session();
        } else {
            self.start_oauth();
        }
    }

    fn start_oauth(&self) {
        let client_id = self.imp().client_id_entry.text().trim().to_string();
        if client_id.is_empty() {
            self.show_login("Enter a Slack app client ID");
            return;
        }

        self.imp().connect_requested.set(false);
        self.imp().connect_button.set_sensitive(false);
        self.show_loading("Opening Slack authorization");
        self.send_session_command(RuntimeCommand::StartOAuth {
            client_id,
            debug_auth: self.imp().auth_debug.get(),
        });
    }

    fn start_browser_session(&self) {
        let imp = self.imp();
        let (xoxc_token, xoxd_token) =
            match browser_session_input(&imp.xoxc_token_entry.text(), &imp.xoxd_token_entry.text())
            {
                Ok(tokens) => tokens,
                Err(status) => {
                    self.show_login(status);
                    return;
                }
            };
        let user_agent = imp.user_agent_entry.text().trim().to_string();
        let user_agent = (!user_agent.is_empty()).then_some(user_agent);

        self.imp().connect_requested.set(false);
        imp.connect_button.set_sensitive(false);
        self.show_loading("Validating Slack browser session");
        self.send_session_command(RuntimeCommand::StartBrowserSession {
            xoxc_token,
            xoxd_token,
            user_agent,
        });
    }

    fn refresh_conversations(&self) {
        self.send_command(RuntimeCommand::RefreshConversations);
    }

    fn current_navigation_target(&self) -> Option<MainNavigationTarget> {
        let view = self.imp().workspace.view.borrow();
        match view.main_view() {
            MainMessageView::Conversation => view
                .visible_channel_id()
                .map(|channel_id| MainNavigationTarget::Conversation(channel_id.to_string())),
            MainMessageView::Threads => Some(MainNavigationTarget::Threads),
            MainMessageView::Search => Some(MainNavigationTarget::Search),
            MainMessageView::Files => Some(MainNavigationTarget::Files),
            MainMessageView::Saved => Some(MainNavigationTarget::Saved),
            MainMessageView::Placeholder => None,
        }
    }

    fn record_navigation(&self, target: &MainNavigationTarget) {
        let imp = self.imp();
        if imp.profile_visible.replace(false) {
            imp.pending_profile_user_id.borrow_mut().take();
        }
        if imp.restoring_navigation.get() {
            return;
        }
        let Some(current) = self.current_navigation_target() else {
            return;
        };
        imp.navigation_history.borrow_mut().visit(current, target);
        self.sync_back_button();
    }

    fn sync_back_button(&self) {
        let imp = self.imp();
        imp.navigation_back_button.set_sensitive(
            imp.profile_visible.get() || imp.navigation_history.borrow().can_go_back(),
        );
    }

    fn go_back(&self) {
        self.go_back_steps(1);
    }

    fn go_back_steps(&self, steps: usize) {
        if self.message_edit_submission_pending() {
            self.set_status(&gettext("Wait for the edited message to finish saving."));
            return;
        }
        self.close_thread();
        let imp = self.imp();
        if imp.profile_visible.replace(false) {
            imp.pending_profile_user_id.borrow_mut().take();
            self.refresh_current_conversation_title();
            self.queue_ui_invalidations(UiInvalidations::MAIN);
            self.sync_back_button();
            // A profile covers the view, so one step only uncovers it.
            if steps <= 1 {
                return;
            }
            return self.go_back_steps(steps - 1);
        }
        let current = self.current_navigation_target();
        let target = imp.navigation_history.borrow_mut().go_back(current, steps);
        self.restore_navigation(target);
    }

    fn go_forward(&self) {
        if self.message_edit_submission_pending() {
            self.set_status(&gettext("Wait for the edited message to finish saving."));
            return;
        }
        self.close_thread();
        let current = self.current_navigation_target();
        let target = self
            .imp()
            .navigation_history
            .borrow_mut()
            .go_forward(current, 1);
        self.restore_navigation(target);
    }

    fn restore_navigation(&self, target: Option<MainNavigationTarget>) {
        let imp = self.imp();
        let Some(target) = target else {
            self.sync_back_button();
            return;
        };
        imp.restoring_navigation.set(true);
        match target {
            MainNavigationTarget::Conversation(channel_id) => {
                let title = self.conversation_title(&channel_id);
                self.select_conversation(&channel_id, &title);
            }
            MainNavigationTarget::Threads => self.show_threads(),
            MainNavigationTarget::Search => {
                if !self.flush_current_drafts() {
                    imp.restoring_navigation.set(false);
                    return;
                }
                imp.workspace.view.borrow_mut().show_search();
                self.render_closed_thread();
                self.queue_sidebar_render_after_view_change();
                self.rerender_current_main_messages();
                imp.workspace_split.set_show_content(true);
            }
            MainNavigationTarget::Files => self.show_files(),
            MainNavigationTarget::Saved => self.show_later(),
        }
        imp.restoring_navigation.set(false);
        self.sync_back_button();
    }

    fn navigation_target_title(&self, target: &MainNavigationTarget) -> String {
        match target {
            MainNavigationTarget::Conversation(channel_id) => self.conversation_title(channel_id),
            MainNavigationTarget::Threads => gettext("Threads"),
            MainNavigationTarget::Search => gettext("Search"),
            MainNavigationTarget::Files => gettext("Files"),
            MainNavigationTarget::Saved => gettext("Saved"),
        }
    }

    /// Long press on the back button: lists the back history, newest first.
    /// Picking an entry jumps there as if Back had been pressed that often.
    fn show_back_history_menu(&self) {
        let imp = self.imp();
        let titles: Vec<String> = imp
            .navigation_history
            .borrow()
            .back_entries()
            .map(|target| self.navigation_target_title(target))
            .collect();
        if titles.is_empty() {
            return;
        }
        let popover = gtk::Popover::new();
        popover.set_has_arrow(false);
        popover.set_position(gtk::PositionType::Bottom);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for (index, title) in titles.iter().enumerate() {
            let button = gtk::Button::with_label(title);
            button.add_css_class("flat");
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                label.set_width_chars(24);
                label.set_max_width_chars(40);
            }
            let weak_window = self.downgrade();
            let popover = popover.clone();
            button.connect_clicked(move |_| {
                popover.popdown();
                if let Some(window) = weak_window.upgrade() {
                    window.go_back_steps(index + 1);
                }
            });
            list.append(&button);
        }
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .child(&list)
            .build();
        popover.set_child(Some(&scroller));
        popover.set_parent(&*imp.navigation_back_button);
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
    }

    fn setup_back_history_menu(&self) {
        let long_press = gtk::GestureLongPress::new();
        long_press.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_window = self.downgrade();
        long_press.connect_pressed(move |gesture, _, _| {
            // Claiming cancels the button's own click on release.
            gesture.set_state(gtk::EventSequenceState::Claimed);
            if let Some(window) = weak_window.upgrade() {
                window.show_back_history_menu();
            }
        });
        self.imp().navigation_back_button.add_controller(long_press);
    }

    fn show_messages(&self) {
        let target = {
            let view = self.imp().workspace.view.borrow();
            messages_return(view.main_view(), view.last_channel_id())
        };
        if target == MessagesReturn::Keep {
            // Activity only covered the sidebar: keep the conversation and its
            // thread pane, and re-derive the row highlight from workspace state.
            self.leave_activity_sidebar();
            self.imp().reveal_sidebar_selection.set(true);
            self.queue_sidebar_render_after_view_change();
            self.imp().workspace_split.set_show_content(true);
            return;
        }
        if !self.flush_current_drafts() {
            return;
        }
        self.leave_activity_sidebar();
        if let MessagesReturn::Reopen(channel_id) = target {
            let title = self.conversation_title(&channel_id);
            self.select_conversation(&channel_id, &title);
        } else {
            let title = gettext("Select a conversation");
            self.imp().workspace.view.borrow_mut().show_placeholder();
            self.imp().message_title.set_title(&title);
            self.show_message_placeholder(&title);
            self.render_closed_thread();
            self.queue_sidebar_render_after_view_change();
        }
        self.imp().workspace_split.set_show_content(true);
    }

    fn show_threads(&self) {
        if !self.flush_current_drafts() {
            return;
        }
        self.leave_activity_sidebar();
        self.record_navigation(&MainNavigationTarget::Threads);
        self.imp().workspace.view.borrow_mut().show_threads();
        self.render_closed_thread();
        self.load_followed_threads(None);
        self.populate_threads();
        self.imp().workspace_split.set_show_content(true);
    }

    /// Fetches a followed-threads page unless one is already in flight.
    fn load_followed_threads(&self, cursor: Option<String>) {
        if self
            .imp()
            .workspace
            .view
            .borrow_mut()
            .start_followed_threads()
        {
            self.send_command(RuntimeCommand::LoadFollowedThreads { cursor });
        }
    }

    fn show_files(&self) {
        if self.start_files_surface(&gettext("Loading files")) {
            self.send_command(RuntimeCommand::LoadFiles);
        }
    }

    fn show_slack_file(&self, file_id: &str, share_requested: bool) {
        if self.start_files_surface(&gettext("Loading file")) {
            self.send_command(RuntimeCommand::LoadFile {
                file_id: file_id.to_string(),
                share_requested,
            });
        }
    }

    fn start_files_surface(&self, loading_message: &str) -> bool {
        if !self.flush_current_drafts() {
            return false;
        }
        self.leave_activity_sidebar();
        self.record_navigation(&MainNavigationTarget::Files);
        let title = gettext("Files");
        self.imp().workspace.view.borrow_mut().start_files();
        self.render_closed_thread();
        self.imp().message_title.set_title(&title);
        self.queue_sidebar_render_after_view_change();
        self.show_secondary_loading(
            crate::secondary_views::SecondaryKind::Files,
            loading_message,
        );
        self.imp().workspace_split.set_show_content(true);
        true
    }

    fn show_later(&self) {
        if !self.flush_current_drafts() {
            return;
        }
        self.leave_activity_sidebar();
        self.record_navigation(&MainNavigationTarget::Saved);
        let title = gettext("Later");
        self.imp().workspace.view.borrow_mut().start_saved();
        self.imp().message_title.set_title(&title);
        self.render_closed_thread();
        self.queue_sidebar_render_after_view_change();
        self.show_secondary_loading(
            crate::secondary_views::SecondaryKind::Saved,
            &gettext("Loading saved items"),
        );
        self.send_command(RuntimeCommand::LoadSavedItems);
        self.imp().workspace_split.set_show_content(true);
    }

    fn search_messages(&self) {
        let query = self.imp().message_search_entry.text().trim().to_string();
        let filters = self.current_search_filters();
        let scope = crate::secondary_views::SearchScope::from_index(
            self.imp().search_type_dropdown.selected(),
        );
        if scope.is_local() {
            self.search_directory(scope, query);
            return;
        }
        if query.is_empty() && filters.is_empty() {
            self.set_status("Enter a message search query");
            return;
        }
        if !self.flush_current_drafts() {
            return;
        }
        self.record_navigation(&MainNavigationTarget::Search);
        self.imp().workspace.view.borrow_mut().start_search();
        let title = gettext("Search results");
        self.render_closed_thread();
        self.queue_sidebar_render_after_view_change();
        self.imp().message_title.set_title(&title);
        self.show_secondary_loading(
            crate::secondary_views::SecondaryKind::Search,
            &gettext("Searching"),
        );
        // Highlighting follows what was typed; the filters ride along as
        // query modifiers, which highlighting skips.
        let api_query = filters.api_query(&query);
        self.imp().search_query.replace(query);
        self.send_command(RuntimeCommand::SearchMessages { query: api_query });
        self.imp().workspace_split.set_show_content(true);
    }

    fn focus_workspace_search(&self) {
        self.imp().workspace_split.set_show_content(true);
        self.set_workspace_search_visible(true);
        let entry = self.imp().message_search_entry.get();
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    /// Lists people or channels by name from the local directory in the
    /// Search view; nothing is sent to Slack.
    fn search_directory(&self, scope: crate::secondary_views::SearchScope, query: String) {
        use crate::secondary_views::{channel_rows, people_rows, SearchScope, SecondaryRow};
        if !self.flush_current_drafts() {
            return;
        }
        self.record_navigation(&MainNavigationTarget::Search);
        {
            let mut view = self.imp().workspace.view.borrow_mut();
            view.start_search();
            view.apply_search_results(Vec::new());
        }
        self.render_closed_thread();
        self.queue_sidebar_render_after_view_change();
        self.imp()
            .message_title
            .set_title(&gettext("Search results"));
        let context = self.message_html_context(None);
        let directory = &self.imp().workspace.user_directory;
        let rows = match scope {
            SearchScope::People => people_rows(
                &directory.user_names.borrow(),
                &directory.user_full_names.borrow(),
                &directory.user_search_aliases.borrow(),
                &query,
            ),
            _ => channel_rows(
                self.imp()
                    .workspace
                    .conversations
                    .borrow()
                    .iter()
                    .map(|conversation| {
                        (
                            conversation.id.clone(),
                            self.conversation_title(&conversation.id),
                            sidebar::conversation_kind(conversation),
                        )
                    })
                    .collect::<Vec<_>>(),
                &query,
            ),
        };
        self.imp().search_query.replace(query);
        self.show_secondary_rows(
            crate::secondary_views::SecondaryKind::Search,
            rows.into_iter().map(SecondaryRow::Directory).collect(),
            &context,
        );
        self.imp().workspace_split.set_show_content(true);
    }

    fn current_search_filters(&self) -> crate::secondary_views::SearchFilters {
        let imp = self.imp();
        // Row 0 of "From" and "In" is the "any" entry; the rest map to ids.
        let option = |dropdown: &gtk::DropDown, options: &RefCell<Vec<String>>| {
            let index = usize::try_from(dropdown.selected()).ok()?.checked_sub(1)?;
            options.borrow().get(index).cloned()
        };
        let after = (imp.search_date_dropdown.selected() == 1)
            .then(|| {
                glib::DateTime::now_local()
                    .ok()?
                    .add_days(-7)
                    .ok()?
                    .format("%Y-%m-%d")
                    .ok()
                    .map(|day| day.to_string())
            })
            .flatten();
        crate::secondary_views::SearchFilters {
            direct_messages_only: crate::secondary_views::SearchScope::from_index(
                imp.search_type_dropdown.selected(),
            ) == crate::secondary_views::SearchScope::DirectMessages,
            from_user: option(&imp.search_from_dropdown, &imp.search_from_options),
            conversation_modifier: option(&imp.search_in_dropdown, &imp.search_in_options),
            after,
        }
    }

    /// Fills the "From" and "In" dropdowns from the cached directory and
    /// conversation list, keeping each current pick when it is still listed.
    fn refresh_search_filter_options(&self) {
        let imp = self.imp();
        imp.updating_search_filters.set(true);
        let mut people: Vec<(String, String)> = imp
            .workspace
            .user_directory
            .user_names
            .borrow()
            .iter()
            .map(|(id, name)| (name.clone(), id.clone()))
            .collect();
        people.sort_by_cached_key(|(name, id)| {
            (crate::search::normalize_for_search(name), id.clone())
        });
        let mut conversations: Vec<(String, String)> = imp
            .workspace
            .conversations
            .borrow()
            .iter()
            .filter_map(|conversation| {
                let modifier = crate::secondary_views::conversation_modifier(
                    sidebar::conversation_kind(conversation),
                    &conversation.id,
                    conversation.user.as_deref(),
                )?;
                Some((self.conversation_title(&conversation.id), modifier))
            })
            .collect();
        conversations.sort_by_cached_key(|(title, modifier)| {
            (crate::search::normalize_for_search(title), modifier.clone())
        });
        Self::fill_search_dropdown(
            &imp.search_from_dropdown,
            &imp.search_from_options,
            &gettext("From anyone"),
            people,
        );
        Self::fill_search_dropdown(
            &imp.search_in_dropdown,
            &imp.search_in_options,
            &gettext("In any conversation"),
            conversations,
        );
        imp.updating_search_filters.set(false);
    }

    fn fill_search_dropdown(
        dropdown: &gtk::DropDown,
        options: &RefCell<Vec<String>>,
        any_label: &str,
        entries: Vec<(String, String)>,
    ) {
        let previous = usize::try_from(dropdown.selected())
            .ok()
            .and_then(|index| index.checked_sub(1))
            .and_then(|index| options.borrow().get(index).cloned());
        let labels: Vec<&str> = std::iter::once(any_label)
            .chain(entries.iter().map(|(label, _)| label.as_str()))
            .collect();
        dropdown.set_model(Some(&gtk::StringList::new(&labels)));
        dropdown.set_enable_search(true);
        dropdown.set_expression(Some(&gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<&gtk::Expression>,
            "string",
        )));
        let ids: Vec<String> = entries.into_iter().map(|(_, id)| id).collect();
        let selected = previous
            .and_then(|previous| ids.iter().position(|id| *id == previous))
            .map_or(0, |index| index as u32 + 1);
        *options.borrow_mut() = ids;
        dropdown.set_selected(selected);
    }

    fn set_workspace_search_visible(&self, visible: bool) {
        let imp = self.imp();
        if visible && !imp.message_search_bar.is_search_mode() {
            self.refresh_search_filter_options();
        }
        if imp.message_search_bar.is_search_mode() != visible {
            imp.message_search_bar.set_search_mode(visible);
        }
        if imp.message_search_button.is_active() != visible {
            imp.message_search_button.set_active(visible);
        }
        if visible {
            imp.message_search_entry.grab_focus();
        }
    }

    fn focus_composer(&self) {
        self.imp().workspace_split.set_show_content(true);
        let imp = self.imp();
        if self.thread_pane().is_open() {
            imp.thread_entry.grab_focus();
        } else if self.visible_channel_id().is_some() {
            imp.message_entry.grab_focus();
        } else {
            self.set_status("Select a conversation");
        }
    }

    fn post_current_message(&self) {
        self.submit_composer(ComposerTarget::Message);
    }

    fn post_thread_reply(&self) {
        self.submit_composer(ComposerTarget::Thread);
    }

    fn submit_message_edit(&self) {
        let (target, channel_id, original, unchanged, already_submitted, uses_rich_blocks, payload) = {
            let edit = self.imp().message_edit.borrow();
            let Some(edit) = edit.as_ref() else {
                return;
            };
            let target = edit.target;
            let draft = self.composer_rich_draft(target);
            if !draft.attachments.is_empty() {
                let err_msg = match target {
                    ComposerTarget::Message => {
                        gettext("Attachments cannot be added while editing a message.")
                    }
                    ComposerTarget::Thread => {
                        gettext("Attachments cannot be added while editing a reply.")
                    }
                };
                self.set_status(&err_msg);
                return;
            }
            let Some(payload) = draft.slack_payload() else {
                let err_msg = match target {
                    ComposerTarget::Message => gettext("An edited message cannot be empty."),
                    ComposerTarget::Thread => gettext("An edited reply cannot be empty."),
                };
                self.set_status(&err_msg);
                return;
            };
            let original_payload = edit.original_draft.slack_payload();
            let uses_rich_blocks = edit.uses_rich_blocks;
            let unchanged = original_payload.as_ref().is_some_and(|original_payload| {
                if uses_rich_blocks {
                    original_payload == &payload
                } else {
                    original_payload.fallback_text == payload.fallback_text
                }
            });
            (
                target,
                edit.channel_id.clone(),
                edit.original.clone(),
                unchanged,
                edit.submitted,
                uses_rich_blocks,
                payload,
            )
        };
        if already_submitted {
            return;
        }
        if self.visible_channel_id().as_deref() != Some(channel_id.as_str()) {
            self.exit_message_edit(None, "abandoned");
            return;
        }
        if unchanged {
            let unchanged_msg = match target {
                ComposerTarget::Message => gettext("Message was unchanged."),
                ComposerTarget::Thread => gettext("Reply was unchanged."),
            };
            self.exit_message_edit(Some(&unchanged_msg), "unchanged");
            return;
        }
        if let Some(edit) = self.imp().message_edit.borrow_mut().as_mut() {
            edit.submitted = true;
        }
        self.set_message_edit_submission_state(target, true);
        let saving_msg = match target {
            ComposerTarget::Message => gettext("Saving edited message"),
            ComposerTarget::Thread => gettext("Saving edited reply"),
        };
        self.set_status(&saving_msg);
        record_test_message_edit_state(self, "submitted");
        if std::env::var_os("CONDUIT_TEST_MESSAGE_EDIT_NO_RUNTIME").is_some() {
            return;
        }
        self.send_command(RuntimeCommand::UpdateMessage {
            channel_id,
            original: Box::new((*original).clone()),
            text: payload.fallback_text,
            blocks_json: uses_rich_blocks.then_some(payload.blocks_json),
        });
    }

    fn submit_composer(&self, target: ComposerTarget) {
        self.submit_composer_as(target, false);
    }

    fn submit_composer_as(&self, target: ComposerTarget, literal: bool) {
        if literal
            && (!self.literal_send_button(target).is_visible()
                || !self.literal_send_button(target).is_sensitive())
        {
            return;
        }
        if self.message_edit_target() == Some(target) {
            self.submit_message_edit();
            return;
        }
        let Some(channel_id) = self.visible_channel_id() else {
            self.set_status("Select a conversation");
            return;
        };
        let thread_ts = match target {
            ComposerTarget::Message => None,
            ComposerTarget::Thread => {
                let Some(thread_ts) = self.selected_thread_ts() else {
                    self.set_status("Open a thread");
                    return;
                };
                Some(thread_ts)
            }
        };
        let draft = self.composer_rich_draft(target);
        // Never automatically publish failed command arguments to a channel.
        let slash_command = match if literal {
            SlashCommandValidation::NotACommand
        } else {
            validate_slash_command(&draft.text)
        } {
            SlashCommandValidation::MissingArguments { usage } => {
                self.set_status(&format!("Usage: {usage}"));
                return;
            }
            SlashCommandValidation::Supported(cmd) => Some(cmd),
            SlashCommandValidation::NotACommand => None,
        };
        let payload = draft.slack_payload();
        if payload.is_none() && draft.attachments.is_empty() {
            return;
        }
        let submitted = encode_rich_composer_draft(&draft);
        let Some(key) = self.draft_key(&channel_id, thread_ts.as_deref()) else {
            self.set_status("No Slack workspace is active");
            return;
        };
        if self.imp().pending_sent_drafts.borrow().contains_key(&key)
            || self.imp().pending_upload_drafts.borrow().contains_key(&key)
        {
            self.set_status(&gettext(match target {
                ComposerTarget::Message => "A message is already being sent.",
                ComposerTarget::Thread => "A reply is already being sent.",
            }));
            return;
        }

        if let Some(cmd) = slash_command {
            if !draft.attachments.is_empty() {
                self.set_status(&gettext(
                    "Remove attachments before running a slash command.",
                ));
                return;
            }
            if !self.remember_submitted_draft(&channel_id, thread_ts.as_deref(), &submitted) {
                return;
            }
            if !self.send_command(RuntimeCommand::ExecuteSlashCommand {
                channel_id,
                command: format!("/{}", cmd.name),
                text: cmd.arguments,
                thread_ts,
            }) {
                return;
            }
            self.set_composer_submission_sensitive(target, false);
            self.set_status(&format!("Executing /{}", cmd.name));
            return;
        }

        if draft.attachments.is_empty() {
            let Some(payload) = payload else {
                return;
            };
            if !self.remember_submitted_draft(&channel_id, thread_ts.as_deref(), &submitted) {
                return;
            }
            let reply_broadcast =
                target == ComposerTarget::Thread && self.imp().thread_broadcast_check.is_active();
            if !self.send_command(RuntimeCommand::PostMessage {
                channel_id,
                text: payload.fallback_text,
                blocks_json: Some(payload.blocks_json),
                attachments_json: None,
                thread_ts,
                reply_broadcast,
            }) {
                return;
            }
            self.set_composer_submission_sensitive(target, false);
            self.set_status(match target {
                ComposerTarget::Message => "Sending message",
                ComposerTarget::Thread => "Sending reply",
            });
            return;
        }

        if !self.flush_current_drafts() {
            return;
        }
        if !record_upload_submission(
            &mut self.imp().pending_upload_drafts.borrow_mut(),
            key,
            Some(submitted),
        ) {
            return;
        }
        let attachments = draft
            .attachments
            .into_iter()
            .map(|attachment| UploadAttachment {
                path: attachment.path,
                remove_after_upload: attachment.remove_after_upload,
            })
            .collect();
        if !self.send_command(RuntimeCommand::UploadFiles {
            channel_id,
            thread_ts,
            attachments,
            blocks_json: payload.map(|payload| payload.blocks_json),
            reply_broadcast: target == ComposerTarget::Thread
                && self.imp().thread_broadcast_check.is_active(),
        }) {
            return;
        }
        self.set_composer_submission_sensitive(target, false);
        let progress = self.composer_upload_progress(target);
        progress.set_visible(true);
        progress.set_fraction(0.0);
        progress.set_text(Some("Starting upload"));
        self.set_status("Starting upload");
    }

    fn choose_file_for_upload(&self, target: ComposerTarget) {
        if self.visible_channel_id().is_none() {
            self.set_status("Select a conversation");
            return;
        }
        if target == ComposerTarget::Thread && self.selected_thread_ts().is_none() {
            self.set_status("Open a thread before adding an attachment");
            return;
        }
        if self.composer_attachments(target).borrow().len() >= MAX_COMPOSER_ATTACHMENTS {
            self.set_status(&gettext("A message can contain up to 10 attachments."));
            return;
        }

        let dialog = gtk::FileDialog::builder()
            .title("Add Attachment")
            .accept_label("Add")
            .modal(true)
            .build();

        let weak_window = self.downgrade();
        dialog.open(Some(self), None::<&gio::Cancellable>, move |result| {
            if let Ok(file) = result {
                if let Some(path) = file.path() {
                    if let Some(window) = weak_window.upgrade() {
                        window.stage_composer_attachment(target, path, false);
                    }
                }
            }
        });
    }

    fn connect_image_paste(&self, text_view: &gtk::TextView, thread: bool) {
        let weak_window = self.downgrade();
        text_view.connect_paste_clipboard(move |text_view| {
            let clipboard = text_view.display().clipboard();
            if !clipboard_formats_include_image(&clipboard.formats()) {
                return;
            }
            text_view.stop_signal_emission_by_name("paste-clipboard");

            let Some(window) = weak_window.upgrade() else {
                return;
            };
            if window.visible_channel_id().is_none() {
                window.set_status("Select a conversation before pasting an image");
                return;
            }
            if thread && window.selected_thread_ts().is_none() {
                window.set_status("Open a thread before pasting an image here");
                return;
            }
            let target = if thread {
                ComposerTarget::Thread
            } else {
                ComposerTarget::Message
            };
            window.read_clipboard_image_for_upload(clipboard, target);
        });
    }

    fn connect_conversation_pane_image_paste(&self) {
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak_window = self.downgrade();
        controller.connect_key_pressed(move |_, key, _, state| {
            let Some(window) = weak_window.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let clipboard = window.display().clipboard();
            let Some(target) = window.conversation_pane_paste_target(
                clipboard_formats_include_image(&clipboard.formats()),
                key,
                state,
            ) else {
                return glib::Propagation::Proceed;
            };
            if window.visible_channel_id().is_none() {
                window.set_status("Select a conversation before pasting an image");
                return glib::Propagation::Stop;
            }
            if target == ComposerTarget::Thread && window.selected_thread_ts().is_none() {
                window.set_status("Open a thread before pasting an image here");
                return glib::Propagation::Stop;
            }
            window.read_clipboard_image_for_upload(clipboard, target);
            glib::Propagation::Stop
        });
        self.add_controller(controller);
    }

    fn conversation_pane_paste_target(
        &self,
        clipboard_has_image: bool,
        key: gtk::gdk::Key,
        state: gtk::gdk::ModifierType,
    ) -> Option<ComposerTarget> {
        let focus = self.focus()?;
        let imp = self.imp();
        let is_within = |widget: &gtk::Widget| focus == *widget || focus.is_ancestor(widget);
        let main_entry = imp.message_entry.get().upcast::<gtk::Widget>();
        let thread_entry = imp.thread_entry.get().upcast::<gtk::Widget>();
        let focus_kind = if is_within(&main_entry) || is_within(&thread_entry) {
            ConversationPanePasteFocus::Composer
        } else if focus.is::<gtk::Editable>() || focus.is::<gtk::TextView>() {
            ConversationPanePasteFocus::TextInput
        } else if is_within(&imp.thread_pane.get().upcast::<gtk::Widget>()) {
            ConversationPanePasteFocus::ThreadPane
        } else if is_within(&imp.message_pane.get().upcast::<gtk::Widget>()) {
            ConversationPanePasteFocus::MainPane
        } else {
            ConversationPanePasteFocus::Outside
        };
        conversation_pane_image_paste_target(focus_kind, clipboard_has_image, key, state)
    }

    fn read_clipboard_image_for_upload(
        &self,
        clipboard: gtk::gdk::Clipboard,
        target: ComposerTarget,
    ) {
        let weak_window = self.downgrade();
        clipboard.read_texture_async(None::<&gio::Cancellable>, move |result| {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let texture = match result {
                Ok(Some(texture)) => texture,
                Ok(None) => {
                    window.set_status("The clipboard image could not be read");
                    return;
                }
                Err(error) => {
                    window.set_status(&format!("Could not read clipboard image: {error}"));
                    return;
                }
            };

            window.stage_clipboard_screenshot(texture, target);
        });
    }

    /// Encodes a pasted clipboard image to PNG and stages it as an upload.
    /// The encode and the file write run on a blocking worker (a memory
    /// texture is immutable and thread-safe), so a large screenshot never
    /// stalls the GTK thread. The file is staged only if the composer still
    /// points at the conversation it was pasted into; otherwise it is
    /// discarded.
    fn stage_clipboard_screenshot(&self, texture: gtk::gdk::Texture, target: ComposerTarget) {
        let texture = memory_backed_texture(texture);
        let scope = self.composer_draft_key(target);
        let directory = config::upload_staging_dir();
        let path = directory.join(screenshot_filename());
        let weak_window = self.downgrade();
        glib::spawn_future_local(async move {
            let written = gio::spawn_blocking({
                let path = path.clone();
                move || write_screenshot_png(&texture, &directory, &path)
            })
            .await
            .unwrap_or_else(|_| {
                Err(ScreenshotWriteError::Encode(
                    "the encoder thread panicked".to_string(),
                ))
            });
            let Some(window) = weak_window.upgrade() else {
                let _ = std::fs::remove_file(&path);
                return;
            };
            if let Err(error) = written {
                let _ = std::fs::remove_file(&path);
                window.set_status(&error.to_string());
                return;
            }
            if window.composer_draft_key(target) != scope {
                let _ = std::fs::remove_file(&path);
                window.set_status(&gettext(
                    "The pasted image was discarded because the conversation changed.",
                ));
                return;
            }
            window.stage_composer_attachment(target, path, true);
        });
    }

    /// The draft scope a composer currently writes to: the visible channel,
    /// plus the open thread for the thread composer.
    fn composer_draft_key(&self, target: ComposerTarget) -> Option<DraftKey> {
        let channel_id = self.visible_channel_id()?;
        match target {
            ComposerTarget::Message => self.draft_key(&channel_id, None),
            ComposerTarget::Thread => {
                let thread_ts = self.selected_thread_ts()?;
                self.draft_key(&channel_id, Some(&thread_ts))
            }
        }
    }

    fn close_thread(&self) {
        if !self.flush_current_drafts() {
            return;
        }
        self.imp().workspace.view.borrow_mut().close_thread();
        self.render_closed_thread();
    }

    fn open_thread(&self, channel_id: &str, ts: &str) {
        if !self.flush_current_drafts() {
            return;
        }
        if self.visible_channel_id().as_deref() != Some(channel_id) {
            let title = self.conversation_title(channel_id);
            self.select_conversation(channel_id, &title);
        }
        if self.selected_thread_ts().as_deref() != Some(ts) {
            self.imp().thread_broadcast_check.set_active(false);
        }
        let outcome = self
            .imp()
            .workspace
            .view
            .borrow_mut()
            .open_thread(channel_id, ts);
        self.restore_thread_draft(channel_id, ts);
        match outcome {
            ThreadOpenOutcome::RenderCurrent => {
                let messages = self
                    .imp()
                    .workspace
                    .view
                    .borrow()
                    .current_thread_messages_shared();
                self.populate_thread(
                    channel_id,
                    ts,
                    messages,
                    TimelineScrollBehavior::StickToBottom,
                );
            }
            ThreadOpenOutcome::RenderCachedAndRefresh => {
                let messages = self
                    .imp()
                    .workspace
                    .view
                    .borrow()
                    .current_thread_messages_shared();
                self.populate_thread(
                    channel_id,
                    ts,
                    messages,
                    TimelineScrollBehavior::StickToBottom,
                );
                self.set_status(&gettext("Refreshing thread"));
                self.send_command(RuntimeCommand::LoadThread {
                    channel_id: channel_id.to_string(),
                    ts: ts.to_string(),
                });
            }
            ThreadOpenOutcome::RequestFresh => {
                self.set_status(&gettext("Loading thread"));
                self.show_thread_placeholder(&gettext("Loading thread"));
                self.send_command(RuntimeCommand::LoadThread {
                    channel_id: channel_id.to_string(),
                    ts: ts.to_string(),
                });
            }
            ThreadOpenOutcome::AwaitFresh => {
                self.set_status(&gettext("Loading thread"));
                self.show_thread_placeholder(&gettext("Loading thread"));
            }
            ThreadOpenOutcome::Ignored => {}
        }
    }

    fn render_closed_thread(&self) {
        self.set_composer_canonical_text(ComposerTarget::Thread, "");
        self.close_thread_pane();
    }

    /// The avatar image URL of `user_id`: the directory's, else the profile's.
    fn user_avatar_url(&self, user_id: &str) -> Option<String> {
        let workspace = &self.imp().workspace;
        workspace
            .user_directory
            .user_avatar_urls
            .borrow()
            .get(user_id)
            .cloned()
            .or_else(|| workspace.users.borrow().get(user_id)?.avatar_url())
    }

    /// Builds the profile dialog input from the workspace directory, if the
    /// user is known.
    fn profile_dialog_input(&self, user_id: &str) -> Option<crate::profile_dialog::ProfileInput> {
        let imp = self.imp();
        let user = imp.workspace.users.borrow().get(user_id).cloned()?;
        let avatar_url = self.user_avatar_url(user_id);
        let context = self.message_html_context(None);
        let avatar_path = avatar_url.and_then(|url| {
            crate::timeline_message_widget::resolve_cached_asset_path(&url, &context)
        });
        let can_message = imp.current_user_id.borrow().as_deref() != Some(user_id);
        Some(crate::profile_dialog::ProfileInput {
            user,
            avatar_path,
            custom_emojis: imp.custom_emojis.borrow().as_ref().clone(),
            can_message,
        })
    }

    /// Conversation kind of the open conversation, if known.
    fn visible_conversation(&self) -> Option<SlackConversation> {
        let channel_id = self.visible_channel_id()?;
        self.imp()
            .workspace
            .conversations
            .borrow()
            .get(&channel_id)
            .cloned()
    }

    fn channel_details_input(
        &self,
        conversation: &SlackConversation,
        loaded: bool,
    ) -> Option<crate::channel_details_dialog::DetailsInput> {
        let crate::channel_details::TitleBehavior::OpenDetails(layout) =
            crate::channel_details::title_behavior(sidebar::conversation_kind(conversation))?
        else {
            return None;
        };
        let now = glib::DateTime::now_local().ok();
        Some(crate::channel_details_dialog::DetailsInput {
            channel_id: conversation.id.clone(),
            title: self.conversation_title(&conversation.id),
            layout,
            is_private: sidebar::conversation_kind(conversation)
                == ConversationKind::PrivateChannel,
            is_group_dm: sidebar::conversation_kind(conversation)
                == ConversationKind::GroupDirectMessage,
            muted: conversation.is_muted_conversation(),
            starred: conversation.is_starred(),
            about: crate::channel_details::about_model(conversation),
            loaded,
            utc_offset_secs: now.map_or(0, |now| now.utc_offset().as_seconds()),
        })
    }

    /// Resolves member rows in one pass: shared state (asset context, user
    /// directory, emoji catalog) is borrowed once per batch, not per member.
    fn channel_member_rows(&self, user_ids: &[String]) -> Vec<crate::channel_details::MemberRow> {
        let imp = self.imp();
        let context = self.message_html_context(None);
        let users = imp.workspace.users.borrow();
        let user_names = imp.workspace.user_directory.user_names.borrow();
        let avatar_urls = imp.workspace.user_directory.user_avatar_urls.borrow();
        let emojis = imp.custom_emojis.borrow();
        let catalog = crate::emoji::EmojiCatalog::new(&emojis);
        let now = current_unix_seconds();
        let mut missing_avatars = Vec::new();
        let rows = user_ids
            .iter()
            .map(|user_id| {
                let user = users.get(user_id);
                let name = user_names
                    .get(user_id)
                    .cloned()
                    .or_else(|| user.and_then(SlackUser::display_name))
                    .unwrap_or_else(|| user_id.clone());
                let status = user
                    .and_then(SlackUser::status)
                    .filter(|status| status.active_at(now))
                    .map(|status| {
                        let glyph = match catalog.resolve(status.emoji_name()) {
                            Some(crate::emoji::EmojiValue::Unicode(glyph)) => glyph,
                            _ => "",
                        };
                        [glyph, status.text.trim()]
                            .into_iter()
                            .filter(|part| !part.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                let avatar_url = avatar_urls
                    .get(user_id)
                    .cloned()
                    .or_else(|| user.and_then(SlackUser::avatar_url));
                let avatar_path = avatar_url.as_deref().and_then(|url| {
                    crate::timeline_message_widget::resolve_cached_asset_path(url, &context)
                });
                if avatar_path.is_none() {
                    missing_avatars
                        .extend(avatar_url.as_deref().and_then(bounded_image_asset_request));
                }
                crate::channel_details::MemberRow {
                    user_id: user_id.clone(),
                    name,
                    status,
                    avatar_path,
                }
            })
            .collect::<Vec<_>>();
        drop((emojis, avatar_urls, user_names, users));
        // The rows show initials until each image lands; `patch_image_asset`
        // then swaps the picture into the open member list.
        self.send_image_asset_requests(missing_avatars);
        rows
    }

    fn channel_details_callbacks(&self) -> crate::channel_details_dialog::Callbacks {
        let weak = self.downgrade();
        let with_window = |weak: &glib::WeakRef<Self>| weak.clone();
        let star_weak = with_window(&weak);
        let edit_weak = with_window(&weak);
        let leave_weak = with_window(&weak);
        let convert_weak = with_window(&weak);
        let profile_weak = with_window(&weak);
        let member_weak = with_window(&weak);
        let name_weak = with_window(&weak);
        let plain_weak = with_window(&weak);
        crate::channel_details_dialog::Callbacks {
            on_star: Rc::new(move |channel_id, starred| {
                if let Some(window) = star_weak.upgrade() {
                    window.send_command(RuntimeCommand::SetConversationStarred {
                        channel_id,
                        starred,
                    });
                }
            }),
            on_edit: Rc::new(move |channel_id, field, text| {
                if let Some(window) = edit_weak.upgrade() {
                    window.send_command(RuntimeCommand::SetConversationText {
                        channel_id,
                        field,
                        text,
                    });
                }
            }),
            on_leave: Rc::new(move |channel_id| {
                if let Some(window) = leave_weak.upgrade() {
                    window.leave_channel(&channel_id);
                }
            }),
            on_convert_to_channel: Rc::new(move |channel_id| {
                if let Some(window) = convert_weak.upgrade() {
                    if let Some(conversation) = window
                        .imp()
                        .workspace
                        .conversations
                        .borrow()
                        .get(&channel_id)
                        .cloned()
                    {
                        window.show_convert_group_direct_message_dialog(&conversation);
                    }
                }
            }),
            on_profile: Rc::new(move |user_id| {
                if let Some(window) = profile_weak.upgrade() {
                    window.show_profile_dialog(&user_id);
                }
            }),
            resolve_members: Rc::new(move |user_ids| match member_weak.upgrade() {
                Some(window) => window.channel_member_rows(user_ids),
                None => user_ids
                    .iter()
                    .map(|user_id| crate::channel_details::MemberRow {
                        user_id: user_id.clone(),
                        name: user_id.clone(),
                        status: String::new(),
                        avatar_path: None,
                    })
                    .collect(),
            }),
            user_name: Rc::new(move |user_id| {
                name_weak.upgrade().and_then(|window| {
                    window
                        .imp()
                        .workspace
                        .user_directory
                        .user_names
                        .borrow()
                        .get(user_id)
                        .cloned()
                })
            }),
            plain_text: Rc::new(move |text| match plain_weak.upgrade() {
                Some(window) => {
                    let names = window
                        .imp()
                        .workspace
                        .user_directory
                        .user_names
                        .borrow()
                        .clone();
                    crate::channel_details::slack_text_to_plain(
                        text,
                        &window.imp().custom_emojis.borrow(),
                        &|id| names.get(id).cloned(),
                    )
                }
                None => text.to_string(),
            }),
        }
    }

    /// Opens the members of a user group, from the `usergroups.list` snapshot
    /// taken during discovery; members click through to their profiles.
    fn show_user_group_details(&self, group_id: &str) {
        let directory = &self.imp().workspace.user_directory;
        let handle = directory
            .user_group_names
            .borrow()
            .get(group_id)
            .map(|name| name.trim_start_matches('@').to_string())
            .unwrap_or_else(|| group_id.to_string());
        let members = directory
            .user_group_members
            .borrow()
            .get(group_id)
            .cloned()
            .unwrap_or_default();
        let input = crate::channel_details_dialog::DetailsInput {
            channel_id: group_id.to_string(),
            title: format!("@{handle}"),
            layout: crate::channel_details::DetailsLayout::USER_GROUP,
            is_private: false,
            is_group_dm: false,
            muted: false,
            starred: false,
            about: crate::channel_details::AboutModel {
                member_count: Some(members.len()),
                ..Default::default()
            },
            loaded: true,
            utc_offset_secs: 0,
        };
        crate::channel_details_dialog::present(self, &input, self.channel_details_callbacks());
        if members.is_empty() {
            // Without `usergroups:read` (older sign-ins) no groups load at all.
            crate::channel_details_dialog::show_error(
                group_id,
                &gettext("Members unavailable. Sign in again to load user groups."),
            );
        } else {
            crate::channel_details_dialog::append_members(group_id, &members, true);
        }
    }

    /// Opens the channel details dialog for the visible conversation and
    /// loads fresh info and members; the dialog updates in place.
    fn show_channel_details(&self) {
        if let Some(channel_id) = self.visible_channel_id() {
            self.show_channel_details_for(&channel_id);
        }
    }

    fn show_channel_details_for(&self, channel_id: &str) {
        let conversation = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .cloned();
        let Some(conversation) = conversation else {
            self.set_status(&gettext("Conversation is not available."));
            return;
        };
        let Some(input) = self.channel_details_input(&conversation, false) else {
            return;
        };
        crate::channel_details_dialog::present(self, &input, self.channel_details_callbacks());
        self.send_command(RuntimeCommand::LoadConversationDetails {
            channel_id: conversation.id,
        });
    }

    /// Pushes the latest cached conversation state (star, mute, topic) into
    /// the open details dialog, if it is for `channel_id`.
    fn refresh_channel_details(&self, channel_id: &str, loaded: bool) {
        let conversation = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .cloned();
        if let Some(input) =
            conversation.and_then(|conversation| self.channel_details_input(&conversation, loaded))
        {
            crate::channel_details_dialog::update(&input);
        }
    }

    /// Applies a `conversations.info` record to the dialog. The record is
    /// shown directly (not merged into the sidebar state) so read state and
    /// other locally tracked fields are never overwritten.
    fn apply_channel_details(&self, channel_id: &str, fresh: &SlackConversation) {
        let mut merged = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .cloned()
            .unwrap_or_else(|| fresh.clone());
        for key in ["topic", "purpose", "creator", "created", "num_members"] {
            if let Some(value) = fresh.extra.get(key) {
                merged.extra.insert(key.to_string(), value.clone());
            }
        }
        if let Some(input) = self.channel_details_input(&merged, true) {
            crate::channel_details_dialog::update(&input);
        }
    }

    fn refresh_profile_dialog(&self, user_id: &str) {
        if let Some(input) = self.profile_dialog_input(user_id) {
            crate::profile_dialog::update(user_id, &input);
        }
    }

    /// Opens the native profile dialog for `user_id` and loads the full
    /// profile; the dialog updates in place when it arrives.
    fn show_profile_dialog(&self, user_id: &str) {
        let user_id = user_id.trim();
        if user_id.is_empty() {
            return;
        }
        let weak_window = self.downgrade();
        crate::profile_dialog::present(
            self,
            user_id,
            self.profile_dialog_input(user_id),
            Rc::new(move |user_id| {
                if let Some(window) = weak_window.upgrade() {
                    window.send_command(RuntimeCommand::OpenDirectMessage { user_id });
                }
            }),
        );
        self.send_command(RuntimeCommand::LoadUserProfile {
            user_id: user_id.to_string(),
        });
        if let Some(url) = self.user_avatar_url(user_id) {
            self.send_image_asset_requests(bounded_image_asset_request(&url).into_iter().collect());
        }
    }

    /// Opens Slack message permalinks into a known conversation in Conduit,
    /// anything else in the default handler. Conversation membership, not the
    /// link's host, decides: permalinks use the workspace domain, which need
    /// not match the URL `auth.test` reports.
    fn open_link(&self, uri: &str) {
        if let Some(location) = crate::models::SearchMessageLocation::from_message_target_url(uri) {
            self.open_message_context(location);
            return;
        }
        let location =
            crate::models::SearchMessageLocation::from_permalink(uri).filter(|location| {
                self.imp()
                    .workspace
                    .conversations
                    .borrow()
                    .get(location.channel_id())
                    .is_some()
            });
        crate::debug::log(
            "links",
            &format!(
                "open_link url={} in_app={}",
                crate::debug::url_for_log(uri),
                location.is_some()
            ),
        );
        match location {
            Some(location) => self.open_message_context(location),
            None => self.open_external_link(uri),
        }
    }

    fn open_external_link(&self, uri: &str) {
        self.launch_external_uri(uri, |window, outcome| {
            if let ExternalLaunch::Failed(error) = outcome {
                window.report_status(&format!("Failed to open link: {error}"));
            }
        });
    }

    /// Hands `uri` to the desktop through `GtkUriLauncher` (the OpenURI
    /// portal when sandboxed). The launch is asynchronous, so the GTK thread
    /// never waits on a launcher process; `done` runs once on the main loop
    /// with the outcome, unless the window is gone by then.
    fn launch_external_uri(&self, uri: &str, done: impl FnOnce(&Self, ExternalLaunch) + 'static) {
        let weak_window = self.downgrade();
        gtk::UriLauncher::new(uri).launch(Some(self), gio::Cancellable::NONE, move |result| {
            if let Some(window) = weak_window.upgrade() {
                done(&window, result.into());
            }
        });
    }

    /// `launch_external_uri` for a local file, through `GtkFileLauncher`.
    fn launch_external_file(
        &self,
        path: &Path,
        done: impl FnOnce(&Self, ExternalLaunch) + 'static,
    ) {
        let file = gio::File::for_path(path);
        self.launch_file(&file, FileLaunch::Open, self.upcast_ref(), done);
    }

    /// Opens `file`, or the folder it is in, with any chooser shown over
    /// `parent`.
    fn launch_file(
        &self,
        file: &gio::File,
        launch: FileLaunch,
        parent: &gtk::Window,
        done: impl FnOnce(&Self, ExternalLaunch) + 'static,
    ) {
        let weak_window = self.downgrade();
        let done = move |result: Result<(), glib::Error>| {
            if let Some(window) = weak_window.upgrade() {
                done(&window, result.into());
            }
        };
        let launcher = gtk::FileLauncher::new(Some(file));
        match launch {
            FileLaunch::Open => launcher.launch(Some(parent), gio::Cancellable::NONE, done),
            FileLaunch::ShowInFolder => {
                launcher.open_containing_folder(Some(parent), gio::Cancellable::NONE, done)
            }
        }
    }

    fn copy_message_text(&self, channel_id: &str, ts: &str) {
        let Some(message) = self.find_message(channel_id, ts) else {
            self.set_status("Message is no longer loaded");
            return;
        };

        let text = message.visible_text();
        if text.trim().is_empty() {
            self.set_status("Message has no text to copy");
            return;
        }

        self.copy_to_clipboard(&text, "Copied message");
    }

    fn copy_message_with_metadata(&self, channel_id: &str, ts: &str) {
        let Some(message) = self.find_message(channel_id, ts) else {
            self.set_status("Message is no longer loaded");
            return;
        };

        let author = message.author_label();
        let time_str = crate::message_timestamp::localized_timestamp_parts(&message.ts)
            .map(|(_, _, short)| short)
            .unwrap_or_else(|| message.ts.clone());
        let text = message.visible_text();
        let formatted = format!("[{time_str}] {author}:\n{text}");
        self.copy_to_clipboard(&formatted, "Copied message with details");
    }

    fn copy_message_link(&self, channel_id: &str, ts: &str) {
        let Some(workspace_url) = self.imp().workspace_url.borrow().clone() else {
            self.set_status("Workspace URL is not available");
            return;
        };
        let Some(permalink) = message_permalink(&workspace_url, channel_id, ts) else {
            self.set_status("Could not build message link");
            return;
        };

        self.copy_to_clipboard(&permalink, "Copied message link");
    }

    /// Asks before deleting: Slack cannot restore a message.
    fn confirm_delete_message(&self, channel_id: &str, ts: &str) {
        let Some(message) = self.find_message(channel_id, ts) else {
            self.set_status(&gettext("Message is no longer loaded"));
            return;
        };
        if !message.deletable_by(self.imp().current_user_id.borrow().as_deref()) {
            return;
        }
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Delete message?"))
            .body(gettext(
                "It is deleted for everyone in this conversation. This cannot be undone.",
            ))
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("delete", &gettext("Delete"));
        dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        let channel_id = channel_id.to_string();
        let weak_window = self.downgrade();
        dialog.connect_response(Some("delete"), move |_, _| {
            if let Some(window) = weak_window.upgrade() {
                window.delete_message(&channel_id, &message);
            }
        });
        dialog.present(Some(self));
    }

    fn delete_message(&self, channel_id: &str, message: &SlackMessage) {
        let editing = self
            .imp()
            .message_edit
            .borrow()
            .as_ref()
            .is_some_and(|edit| edit.channel_id == channel_id && edit.original.ts == message.ts);
        if editing {
            self.exit_message_edit(None, "abandoned");
        }
        self.send_command(RuntimeCommand::DeleteMessage {
            channel_id: channel_id.to_string(),
            message: Box::new(message.clone()),
        });
    }

    fn forward_message(&self, channel_id: &str, ts: &str) {
        let source_channel_id = channel_id.to_string();
        let message_ts = ts.to_string();
        let source_message = self.find_message(channel_id, ts);
        let source_conversation = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .cloned();
        let workspace_url = self.imp().workspace_url.borrow().clone();

        self.show_conversation_picker(
            "Forward message",
            "Choose a conversation",
            false,
            move |window, action| {
                let user_info = source_message
                    .as_ref()
                    .and_then(|message| message.author_user_id())
                    .and_then(|uid| window.imp().workspace.users.borrow().get(uid).cloned());
                let user_display_name = user_info
                    .as_ref()
                    .and_then(|user| user.display_name().or_else(|| user.full_name()));
                let user_avatar_url = user_info.as_ref().and_then(|user| user.avatar_url());

                let (text, attachments_json) =
                    build_forward_message_payload(ForwardMessageContext {
                        source_channel_id: &source_channel_id,
                        target_channel_id: &action.channel_id,
                        message_ts: &message_ts,
                        source_message: source_message.as_deref(),
                        source_conversation: source_conversation.as_ref(),
                        workspace_url: workspace_url.as_deref(),
                        user_display_name: user_display_name.as_deref(),
                        user_avatar_url: user_avatar_url.as_deref(),
                    });

                let admitted = window.send_command(RuntimeCommand::PostMessage {
                    channel_id: action.channel_id,
                    text,
                    blocks_json: None,
                    attachments_json,
                    thread_ts: None,
                    reply_broadcast: false,
                });
                if admitted {
                    window.set_status("Forwarding message");
                }
                admitted
            },
        );
    }

    fn copy_to_clipboard(&self, text: &str, status: &str) {
        let Some(display) = gtk::gdk::Display::default() else {
            self.set_status("Clipboard is not available");
            return;
        };

        display.clipboard().set_text(text);
        self.set_status(status);
    }

    fn find_message(&self, channel_id: &str, ts: &str) -> Option<std::sync::Arc<SlackMessage>> {
        self.imp()
            .workspace
            .view
            .borrow()
            .find_message(channel_id, ts)
    }

    fn animate_sent_message_completion(
        &self,
        channel_id: &str,
        message_ts: &str,
        thread_ts: Option<&str>,
    ) {
        let Some(message) = self.find_message(channel_id, message_ts) else {
            return;
        };
        if self.visible_channel_id().as_deref() == Some(channel_id)
            && message.belongs_in_channel_timeline()
        {
            self.queue_ui_invalidations(UiInvalidations::MAIN);
        }
        if thread_ts.is_some_and(|thread_ts| {
            self.selected_thread_ts().as_deref() == Some(thread_ts)
                && message.belongs_to_thread(thread_ts)
        }) {
            self.queue_ui_invalidations(UiInvalidations::THREAD);
        }
    }

    fn show_loading(&self, status: &str) {
        self.apply_workspace_lifecycle(WorkspaceLifecycleEvent::ConnectRequested);
        self.imp().status_label.set_label(status);
    }

    fn show_login(&self, status: &str) {
        let imp = self.imp();
        self.reset_workspace_state();
        imp.content_stack.set_visible_child_name("connect");
        self.render_workspace_lifecycle();
        if !status.is_empty() {
            imp.connection_label.set_label(status);
        }
    }

    pub(crate) fn show_connect_requested(&self) {
        if !self.send_session_command(RuntimeCommand::Disconnect) {
            return;
        }
        self.imp().connect_requested.set(true);
        self.clear_last_conversation();
        self.imp()
            .workspace
            .transition_lifecycle(WorkspaceLifecycleEvent::SignedOut);
        self.show_login("Choose a workspace to continue");
    }

    pub(crate) fn set_auth_debug(&self, enabled: bool) {
        if enabled {
            eprintln!("[conduit::auth] Slack OAuth debug logging enabled");
        }
        self.imp().auth_debug.set(enabled);
    }

    fn reset_workspace_state(&self) {
        if !self.flush_current_drafts() {
            self.exit_message_edit(None, "abandoned");
            self.save_current_drafts();
        }
        self.close_media_viewer();
        self.withdraw_huddle_notification();
        let imp = self.imp();
        *imp.huddle_snapshot.borrow_mut() = HuddleSnapshot::default();
        imp.huddle_devices.borrow_mut().clear();
        if let Some(preflight) = imp.huddle_preflight_dialog.borrow_mut().take() {
            preflight.dialog.force_close();
        }
        let status_dialog = imp.status_dialog.borrow_mut().take();
        if let Some(state) = status_dialog {
            state.dialog.force_close();
        }
        imp.pending_status_update.borrow_mut().take();
        imp.huddle_revealer.set_reveal_child(false);
        imp.workspace.reset();
        imp.pending_ui_invalidations.borrow_mut().reset();
        imp.ui_flush_scheduled.set(false);
        self.clear_canvas_tabs();
        imp.activity_refresh.set(PickerRefreshGate::default());
        if let Some(view) = self.activity_view() {
            view.show_rows(Vec::new(), &MessageRenderContext::default());
            view.set_counts(0, 0);
        }
        self.refresh_activity_badge();
        self.sync_workspace_chrome();
        crate::timeline_message_widget::clear_timeline_view_caches();
        if let Some(timeline) = imp.native_timeline_view.borrow().as_ref() {
            timeline.invalidate_all();
        }
        if let Some(timeline) = self.thread_pane().native_timeline_view.borrow().as_ref() {
            timeline.invalidate_all();
        }
        imp.conversation_opening.borrow_mut().reset();
        imp.message_control_registry.borrow_mut().reset_session();
        self.set_realtime_status(RealtimeStatus::default());
        imp.navigation_history.borrow_mut().clear();
        imp.restoring_navigation.set(false);
        imp.profile_visible.set(false);
        self.sync_back_button();
        *imp.current_user_id.borrow_mut() = None;
        *imp.workspace_id.borrow_mut() = None;
        *imp.workspace_team_id.borrow_mut() = None;
        imp.workspace_ready.set(false);
        imp.initial_sync_complete.set(false);
        imp.pending_message_notifications.borrow_mut().clear();
        imp.pending_opened_conversation_ids.borrow_mut().clear();
        imp.pending_sent_drafts.borrow_mut().clear();
        imp.pending_upload_drafts.borrow_mut().clear();
        *imp.discovered_channels.borrow_mut() = Arc::default();
        imp.status_expiry_generation
            .set(imp.status_expiry_generation.get().saturating_add(1));
        *imp.workspace_name.borrow_mut() = None;
        *imp.workspace_url.borrow_mut() = None;
        *imp.workspace_icon_url.borrow_mut() = None;
        imp.workspace_avatar.set_text(None);
        self.refresh_threads_badge();
        imp.workspace_avatar
            .set_custom_image(None::<&gtk::gdk::Paintable>);
        *imp.sidebar_error.borrow_mut() = None;
        imp.image_assets.borrow_mut().set_workspace(None);
        imp.pending_image_assets.borrow_mut().clear();
        imp.failed_image_assets.borrow_mut().clear();
        imp.recovering_image_assets.borrow_mut().clear();
        imp.slash_commands.borrow_mut().clear();
        imp.learned_commands.borrow_mut().clear();
        imp.command_refresh.set(None);
        imp.slash_catalog_denied.set(false);
        *imp.custom_emojis.borrow_mut() = Arc::default();
        self.set_composer_canonical_text(ComposerTarget::Message, "");
        self.set_composer_canonical_text(ComposerTarget::Thread, "");
        for target in COMPOSER_TARGETS {
            self.set_composer_submission_sensitive(target, true);
            self.reset_composer_upload_progress(target);
        }
        imp.sidebar_filter_entry.set_text("");
        imp.sidebar_unread_filter_switch.set_active(false);
        imp.workspace_title_label.set_title(&gettext("Workspace"));
        imp.workspace_title_label.set_subtitle("");
        imp.workspace_title_label.set_tooltip_text(None);
        imp.workspace_title_label
            .update_property(&[gtk::accessible::Property::Description("")]);
        imp.workspace_status_label.set_label("");
        imp.message_status_label.set_label("");
        imp.workspace_split.set_show_content(false);
        self.close_thread_pane();
        self.sync_workspace_chrome();
        self.reconcile_sidebar(Vec::new());
        self.show_message_placeholder(&gettext("Select a conversation"));
    }

    fn show_workspace(&self, auth: AuthInfo) {
        let workspace_id = workspace_identity(&auth);
        if !cfg!(test) {
            let preview_scope = preview_workspace_scope(&auth);
            self.imp()
                .image_assets
                .borrow_mut()
                .set_workspace(Some(preview_workspace_cache_key(&preview_scope)));
        }
        *self.imp().workspace_id.borrow_mut() = workspace_id;
        self.validate_last_conversation_workspace();
        self.imp().workspace_ready.set(false);
        self.imp().initial_sync_complete.set(false);
        if let (Some(user_id), Some(user_name)) = (auth.user_id.as_deref(), auth.user.as_deref()) {
            let user_name = user_name.trim();
            if !user_name.is_empty() {
                Arc::make_mut(&mut self.imp().workspace.user_directory.user_names.borrow_mut())
                    .insert(user_id.to_string(), user_name.to_string());
            }
        }
        *self.imp().current_user_id.borrow_mut() = auth.user_id.clone();
        *self.imp().workspace_team_id.borrow_mut() = auth.team_id.clone();
        *self.imp().workspace_url.borrow_mut() = auth.url.clone();
        self.imp().connect_button.set_sensitive(true);
        let workspace_name = auth
            .team
            .or(auth.team_id)
            .unwrap_or_else(|| "Slack".to_string());
        *self.imp().workspace_name.borrow_mut() = Some(workspace_name.clone());
        self.imp().workspace_avatar.set_text(Some(&workspace_name));
        self.imp()
            .workspace_avatar
            .set_tooltip_text(Some(&workspace_name));
        self.refresh_workspace_title_status();
        self.set_status("");
        self.imp().content_stack.set_visible_child_name("workspace");
        self.imp().workspace_split.set_show_content(false);
        self.sync_workspace_chrome();
        self.render_workspace_lifecycle();
        self.activate_pending_navigation_intents();
    }

    /// Shows the workspace icon once its asset is cached; initials until then.
    fn sync_workspace_icon(&self, key: &str) {
        let imp = self.imp();
        if imp.workspace_icon_url.borrow().as_deref() != Some(key) {
            return;
        }
        let Some(path) = imp
            .image_assets
            .borrow()
            .path(key)
            .and_then(crate::timeline_message_widget::verified_cached_asset_path)
        else {
            return;
        };
        let weak = self.downgrade();
        let key = key.to_string();
        crate::timeline::cache::decode::with_texture(&path, move |texture| {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let imp = window.imp();
            // The workspace may have changed while it decoded.
            if imp.workspace_icon_url.borrow().as_deref() == Some(key.as_str()) {
                imp.workspace_avatar
                    .set_custom_image(Some(texture.upcast_ref::<gtk::gdk::Paintable>()));
            }
        });
    }

    /// Unread-thread count on the Threads rail button: followed threads with
    /// unread replies.
    fn refresh_threads_badge(&self) {
        self.imp()
            .pending_ui_invalidations
            .borrow_mut()
            .clear_flags(UiInvalidations::THREADS_BADGE);
        let unread = {
            let view = self.imp().workspace.view.borrow();
            self.imp()
                .workspace
                .threads
                .borrow()
                .unread_followed_count(view.followed_thread_keys())
        };
        let badge = &self.imp().threads_unread_badge;
        badge.set_visible(unread > 0);
        badge.set_label(&if unread > 99 {
            "99+".to_string()
        } else {
            unread.to_string()
        });
        if let Some(toggle) = self.imp().navigation_toggle_group.toggle_by_name("threads") {
            let tooltip = if unread > 0 {
                gettext("Threads, {count} unread").replace("{count}", &unread.to_string())
            } else {
                gettext("Threads")
            };
            toggle.set_tooltip(&tooltip);
        }
    }

    fn setup_activity_view(&self) {
        let view = crate::secondary_views::ActivityView::new();
        let window_weak = self.downgrade();
        view.set_on_action(move |action| {
            if let Some(window) = window_weak.upgrade() {
                window.handle_secondary_action(action);
            }
        });
        let window_weak = self.downgrade();
        view.set_on_filter_changed(move || {
            if let Some(window) = window_weak.upgrade() {
                window.queue_ui_invalidations(UiInvalidations::ACTIVITY);
            }
        });
        self.imp().sidebar_activity_page.append(view.widget());
        *self.imp().activity_view.borrow_mut() = Some(view);
    }

    fn activity_view(&self) -> Option<crate::secondary_views::ActivityView> {
        self.imp().activity_view.borrow().clone()
    }

    /// Replaces the conversation sidebar with the Activity list. The main
    /// pane is left as it is.
    fn show_activity(&self) {
        let imp = self.imp();
        imp.workspace
            .view
            .borrow_mut()
            .set_sidebar_mode(SidebarMode::Activity);
        self.sync_workspace_chrome();
        let mut gate = imp.activity_refresh.get();
        gate.shown();
        imp.activity_refresh.set(gate);
        self.queue_ui_invalidations(UiInvalidations::ACTIVITY);
        // The runtime skips the search while its stamp is under 15 minutes old.
        self.send_command(RuntimeCommand::LoadActivity);
        imp.workspace_split.set_show_content(false);
    }

    /// Brings the conversation sidebar back; every other rail destination
    /// calls this first.
    fn leave_activity_sidebar(&self) {
        let changed = self
            .imp()
            .workspace
            .view
            .borrow_mut()
            .set_sidebar_mode(SidebarMode::Conversations);
        if changed {
            self.sync_workspace_chrome();
        }
    }

    /// Queues one Activity rebuild for the next frame, but only while the
    /// list is on screen; otherwise it is marked stale and rebuilt on show.
    fn queue_activity_refresh(&self) {
        let imp = self.imp();
        let visible = imp.workspace.view.borrow().sidebar_mode() == SidebarMode::Activity;
        let mut gate = imp.activity_refresh.get();
        let rebuild = gate.request(visible);
        imp.activity_refresh.set(gate);
        if rebuild {
            self.queue_ui_invalidations(UiInvalidations::ACTIVITY);
        }
    }

    /// The feed changed: update the rail badge, refresh the list and, unless
    /// the change just came from the store, persist it shortly after.
    fn activity_changed(&self, persist: bool) {
        self.queue_ui_invalidations(UiInvalidations::ACTIVITY_BADGE);
        self.queue_activity_refresh();
        if persist && !self.imp().activity_save_pending.replace(true) {
            let weak_window = self.downgrade();
            glib::timeout_add_local_once(Duration::from_secs(2), move || {
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                window.imp().activity_save_pending.set(false);
                if window.imp().workspace_ready.get() {
                    let items = window.imp().workspace.activity.borrow().items().to_vec();
                    window.send_command(RuntimeCommand::SaveActivity(items));
                }
            });
        }
    }

    fn observe_activity(&self, observation: ActivityObservation) {
        let imp = self.imp();
        let Some(me) = imp.current_user_id.borrow().clone() else {
            return;
        };
        let changed = match observation {
            ActivityObservation::Message {
                channel_id,
                message,
            } => {
                let groups = imp
                    .workspace
                    .user_directory
                    .user_group_members
                    .borrow()
                    .clone();
                activity::mention_item(&channel_id, &message, &me, &|group| {
                    groups
                        .get(group)
                        .is_some_and(|members| members.contains(&me))
                })
                .is_some_and(|item| imp.workspace.activity.borrow_mut().merge([item]))
            }
            ActivityObservation::Reaction(change) => {
                let text = imp
                    .workspace
                    .view
                    .borrow()
                    .channel_messages(&change.channel_id)
                    .iter()
                    .find(|message| message.ts == change.ts)
                    .map(|m| m.visible_text())
                    .unwrap_or_default();
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                let now_ts = format!("{}.{:06}", now.as_secs(), now.subsec_micros());
                imp.workspace
                    .activity
                    .borrow_mut()
                    .reaction_changed(&change, &text, &now_ts)
            }
        };
        if changed {
            self.activity_changed(true);
        }
    }

    /// Unread mention and reaction items on the Activity rail button.
    fn refresh_activity_badge(&self) {
        let imp = self.imp();
        imp.pending_ui_invalidations
            .borrow_mut()
            .clear_flags(UiInvalidations::ACTIVITY_BADGE);
        let unread = activity::badge_count(
            &imp.workspace.activity.borrow(),
            &imp.workspace.read_states.borrow(),
        );
        let badge = &imp.activity_unread_badge;
        badge.set_visible(unread > 0);
        badge.set_label(&if unread > 99 {
            "99+".to_string()
        } else {
            unread.to_string()
        });
        if let Some(toggle) = imp.navigation_toggle_group.toggle_by_name("activity") {
            let tooltip = if unread > 0 {
                gettext("Activity, {count} unread").replace("{count}", &unread.to_string())
            } else {
                gettext("Activity")
            };
            toggle.set_tooltip(&tooltip);
        }
    }

    fn rebuild_activity(&self) {
        let Some(view) = self.activity_view() else {
            return;
        };
        let imp = self.imp();
        let me = imp.current_user_id.borrow().clone();
        let entries = activity::entries(
            &imp.workspace.activity.borrow(),
            &imp.workspace.read_states.borrow(),
            &imp.workspace.threads.borrow(),
            me.as_deref(),
        );
        let (mentions, threads) = activity::header_counts(&entries);
        view.set_counts(mentions, threads);
        let entries = activity::filter_entries(entries, view.filter(), view.unread_only());
        self.request_user_ids(
            crate::secondary_views::activity_user_ids(&entries)
                .into_iter()
                .collect(),
        );
        let context = self.message_html_context(None);
        let now = u64::try_from(current_unix_seconds()).unwrap_or_default();
        let rows = crate::secondary_views::activity_rows(
            &entries,
            &context,
            &|channel_id| self.activity_channel_label(channel_id),
            now,
        );
        view.show_rows(rows, &context);
    }

    fn activity_channel_label(&self, channel_id: &str) -> crate::secondary_views::ChannelLabel {
        let kind = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .map(sidebar::conversation_kind);
        crate::secondary_views::ChannelLabel {
            name: self.conversation_title(channel_id),
            direct: kind.map_or_else(
                || channel_id.starts_with('D'),
                |kind| {
                    matches!(
                        kind,
                        ConversationKind::DirectMessage | ConversationKind::GroupDirectMessage
                    )
                },
            ),
            private: kind == Some(ConversationKind::PrivateChannel),
        }
    }

    fn set_status(&self, status: &str) {
        let imp = self.imp();
        imp.status_label.set_label(status);
        imp.message_status_label.set_label(status);
    }

    fn restore_workspace_status(&self) {
        self.imp().message_status_label.set_label("");
        self.render_workspace_lifecycle();
    }

    fn apply_workspace_lifecycle(&self, event: WorkspaceLifecycleEvent) {
        let imp = self.imp();
        let lifecycle = imp.workspace.transition_lifecycle(event);
        imp.initial_sync_complete.set(initial_sync_completion(
            imp.initial_sync_complete.get(),
            lifecycle,
        ));
        self.render_workspace_lifecycle();
    }

    fn render_workspace_lifecycle(&self) {
        let imp = self.imp();
        let presentation = workspace_lifecycle_presentation(
            imp.workspace.lifecycle(),
            imp.workspace_id.borrow().is_some(),
            imp.initial_sync_complete.get(),
        );
        let status = gettext(presentation.status);
        imp.connection_label.set_label(&status);
        imp.workspace_status_label.set_label(&status);
        imp.workspace_split
            .set_sensitive(presentation.workspace_interactive);

        let (icon_name, tooltip) = match imp.workspace.lifecycle() {
            WorkspaceLifecycle::Ready => (
                match imp.realtime_status.get().phase {
                    RealtimePhase::Online => "network-wired-symbolic",
                    RealtimePhase::Connecting => "network-wireless-acquiring-symbolic",
                    RealtimePhase::Reconnecting | RealtimePhase::NotConfigured => {
                        "network-wired-offline-symbolic"
                    }
                    RealtimePhase::ConfigurationError => "dialog-warning-symbolic",
                },
                gettext(match imp.realtime_status.get().phase {
                    RealtimePhase::Online => "Realtime updates online",
                    RealtimePhase::Connecting => "Connecting realtime updates...",
                    RealtimePhase::Reconnecting => "Realtime connection interrupted; retrying...",
                    RealtimePhase::NotConfigured => "Realtime updates are not configured",
                    RealtimePhase::ConfigurationError => "Realtime updates could not be configured",
                }),
            ),
            WorkspaceLifecycle::Connecting | WorkspaceLifecycle::Syncing => (
                "network-wireless-acquiring-symbolic",
                gettext("Connecting to Slack..."),
            ),
            WorkspaceLifecycle::Disconnected | WorkspaceLifecycle::AuthenticationRequired => {
                ("network-wired-offline-symbolic", gettext("Disconnected"))
            }
            WorkspaceLifecycle::Degraded | WorkspaceLifecycle::StartupFailed => (
                "dialog-warning-symbolic",
                gettext("Connection degraded; retrying..."),
            ),
        };
        imp.connection_status_icon.set_icon_name(Some(icon_name));
        imp.connection_status_icon.set_tooltip_text(Some(&tooltip));

        imp.connect_button
            .set_sensitive(imp.workspace.lifecycle() != WorkspaceLifecycle::Connecting);
        match presentation.surface {
            WorkspaceLifecycleSurface::Connect => {
                imp.content_stack.set_visible_child_name("connect")
            }
            WorkspaceLifecycleSurface::Loading => {
                imp.status_label.set_label(&status);
                imp.content_stack.set_visible_child_name("loading");
            }
            WorkspaceLifecycleSurface::Workspace => {
                imp.content_stack.set_visible_child_name("workspace")
            }
        }
    }

    fn replace_custom_emojis(&self, emojis: HashMap<String, String>) {
        if **self.imp().custom_emojis.borrow() == emojis {
            return;
        }
        *self.imp().custom_emojis.borrow_mut() = Arc::new(emojis);
        if let Some(state) = self.imp().status_dialog.borrow().as_ref() {
            state
                .emoji_preview
                .set_custom_emojis(&self.imp().custom_emojis.borrow());
            write_status_dialog_test_state(self, state);
        }
        self.invalidate_composer_completions();
        self.queue_ui_invalidations(
            UiInvalidations::MAIN | UiInvalidations::THREAD | UiInvalidations::SIDEBAR,
        );
        self.queue_activity_refresh();
    }

    fn offer_command_handoff(&self, channel: &str, target: ComposerTarget, error: &str) {
        let Some(team) = self.imp().workspace_team_id.borrow().clone() else {
            return;
        };
        let Some(url) = crate::slack_link::command_channel_url(&team, channel) else {
            return;
        };
        let text = text_view_text(&self.composer_text_view(target));
        let Some(command) = crate::composer::parse_slash_command(&text) else {
            return;
        };
        let name = format!("/{}", command.name);
        let dialog=adw::AlertDialog::builder()
            .heading(gettext("Run the command in Slack?"))
            .body(format!("{error}\n\nCopy the command and open this conversation in Slack, then paste and send it there. Your draft stays here."))
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("Keep draft"));
        dialog.add_response("open", &gettext("Copy and open Slack"));
        dialog.set_response_appearance("open", adw::ResponseAppearance::Suggested);
        let weak = self.downgrade();
        let channel = channel.to_owned();
        dialog.connect_response(Some("open"), move |_, _| {
            let Some(w) = weak.upgrade() else { return };
            if w.imp().workspace_team_id.borrow().as_ref() != Some(&team)
                || w.visible_channel_id().as_deref() != Some(channel.as_str())
                || text_view_text(&w.composer_text_view(target)) != text
            {
                w.set_status(&gettext("Conversation or draft changed. Nothing copied."));
                return;
            }
            // Only a confirmed handoff contributes a suggestion. The session
            // list stores just names and is cleared on workspace reset.
            w.imp().learned_commands.borrow_mut().insert(name.clone());
            w.display().clipboard().set_text(&text);
            w.open_external_link(&url);
            w.set_status(&gettext("Command copied. Paste and send it in Slack."));
        });
        dialog.present(Some(self));
    }

    fn handle_runtime_error(&self, context: &OperationContext, failure: &RuntimeFailure) {
        let error = failure.message.as_str();
        match runtime_failure_recovery_for_failure(context, failure) {
            RuntimeFailureRecovery::Session => self.show_session_error(error),
            RuntimeFailureRecovery::Sidebar => self.show_conversation_load_error(error),
            RuntimeFailureRecovery::History(channel_id) => {
                let outcome = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .fail_history(&channel_id);
                self.fail_loading_older(&channel_id, None);
                if outcome.active {
                    self.set_status(error);
                    if !outcome.has_content {
                        self.show_main_surface_error(PlaceholderSurface::Messages, error);
                    }
                }
            }
            RuntimeFailureRecovery::Thread {
                channel_id,
                thread_ts,
            } => {
                let outcome = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .fail_thread(&channel_id, &thread_ts);
                self.fail_loading_older(&channel_id, Some(&thread_ts));
                if outcome.active {
                    self.set_status(error);
                    if !outcome.has_content {
                        self.show_thread_error(error);
                    }
                }
            }
            RuntimeFailureRecovery::Search => {
                let outcome = self.imp().workspace.view.borrow_mut().fail_search();
                if outcome.active {
                    self.set_status(error);
                    if !outcome.has_content {
                        self.show_main_surface_error(PlaceholderSurface::SearchResults, error);
                    }
                }
            }
            RuntimeFailureRecovery::Files => {
                let outcome = self.imp().workspace.view.borrow_mut().fail_files();
                if outcome.active {
                    self.set_status(error);
                    if !outcome.has_content {
                        self.show_main_surface_error(PlaceholderSurface::Files, error);
                    }
                }
            }
            RuntimeFailureRecovery::FollowedThreads => {
                let outcome = self
                    .imp()
                    .workspace
                    .view
                    .borrow_mut()
                    .fail_followed_threads();
                if outcome.active {
                    self.set_status(error);
                    if !outcome.has_content {
                        self.show_main_surface_error(PlaceholderSurface::Threads, error);
                    }
                }
            }
            RuntimeFailureRecovery::SavedItems => {
                let outcome = self.imp().workspace.view.borrow_mut().fail_saved();
                if outcome.active {
                    self.set_status(error);
                    if !outcome.has_content {
                        self.show_main_surface_error(PlaceholderSurface::SavedItems, error);
                    }
                }
            }
            RuntimeFailureRecovery::User(user_id) => {
                crate::profile_dialog::show_error(&user_id, error);
                self.imp()
                    .workspace
                    .user_directory
                    .pending_user_ids
                    .borrow_mut()
                    .remove(&user_id);
                crate::debug::log(
                    "ui",
                    &format!("UserLoadFailed user_id={user_id} error={error}"),
                );
            }
            RuntimeFailureRecovery::ConversationDetails(channel_id) => {
                crate::channel_details_dialog::show_error(&channel_id, error);
            }
            RuntimeFailureRecovery::Image(key) => self.mark_image_asset_failed(&key),
            RuntimeFailureRecovery::Media => {
                self.set_status(error);
                self.close_media_viewer();
            }
            RuntimeFailureRecovery::Attachment => self.set_status(error),
            RuntimeFailureRecovery::PostMessage {
                channel_id,
                thread_ts,
            } => {
                self.discard_submitted_draft(&channel_id, thread_ts.as_deref());
                if self.mutation_target_is_active(&channel_id, thread_ts.as_deref()) {
                    let target = if thread_ts.is_some() {
                        ComposerTarget::Thread
                    } else {
                        ComposerTarget::Message
                    };
                    self.set_composer_submission_sensitive(target, true);
                    if context.operation == RuntimeOperation::ExecuteSlashCommand
                        && failure.category == RuntimeFailureCategory::CommandPermission
                    {
                        self.offer_command_handoff(&channel_id, target, error);
                    }
                    self.set_status(error);
                }
            }
            RuntimeFailureRecovery::DeleteMessage => self.set_status(
                &gettext("Could not delete message: {error}").replace("{error}", error),
            ),
            RuntimeFailureRecovery::UpdateMessage {
                channel_id,
                message_ts,
            } => {
                let edit_active = {
                    let mut edit = self.imp().message_edit.borrow_mut();
                    edit.as_mut().is_some_and(|edit| {
                        let matches =
                            edit.channel_id == channel_id && edit.original.ts == message_ts;
                        if matches {
                            edit.submitted = false;
                        }
                        matches
                    })
                };
                if edit_active {
                    if let Some(target) = self.message_edit_target() {
                        self.sync_message_edit_presentation(target, true);
                        self.set_message_edit_submission_state(target, false);
                    }
                    self.set_status(error);
                    record_test_message_edit_state(self, "failed");
                } else if self.visible_channel_id().as_deref() == Some(channel_id.as_str()) {
                    self.set_status(error);
                }
            }
            RuntimeFailureRecovery::Reaction {
                channel_id,
                thread_ts,
            }
            | RuntimeFailureRecovery::Saved {
                channel_id,
                thread_ts,
            } => {
                if self.mutation_target_is_active(&channel_id, thread_ts.as_deref()) {
                    self.set_status(error);
                }
            }
            RuntimeFailureRecovery::ConversationStar => {
                self.set_status(error);
                if let Some(channel_id) = self.visible_channel_id() {
                    self.refresh_channel_details(&channel_id, true);
                }
            }
            RuntimeFailureRecovery::UserStatus => {
                let draft = self.imp().pending_status_update.borrow_mut().take();
                let error = current_user_status_error_message(failure);
                self.set_status(&error);
                if let Some(draft) = draft {
                    self.present_change_status_dialog(
                        draft.dialog_draft,
                        Some(&error),
                        draft.clearing,
                    );
                }
            }
            RuntimeFailureRecovery::Upload {
                channel_id,
                thread_ts,
            } => {
                if let Some(key) = self.draft_key(&channel_id, thread_ts.as_deref()) {
                    self.imp().pending_upload_drafts.borrow_mut().remove(&key);
                }
                if self.mutation_target_is_active(&channel_id, thread_ts.as_deref()) {
                    let target = if thread_ts.is_some() {
                        ComposerTarget::Thread
                    } else {
                        ComposerTarget::Message
                    };
                    self.set_composer_submission_sensitive(target, true);
                    self.reset_composer_upload_progress(target);
                    self.set_status(error);
                }
            }
            RuntimeFailureRecovery::NonDisruptive => {
                crate::debug::log(
                    "ui",
                    &format!(
                        "RuntimeOperationFailed operation={:?} target={:?} error={error}",
                        context.operation, context.target
                    ),
                );
            }
        }
    }

    fn show_session_error(&self, error: &str) {
        self.show_login(error);
    }

    fn mutation_target_is_active(&self, channel_id: &str, thread_ts: Option<&str>) -> bool {
        let state = self.imp().workspace.view.borrow();
        mutation_target_is_active(
            state.visible_channel_id(),
            state.selected_thread_ts(),
            channel_id,
            thread_ts,
        )
    }

    fn show_main_surface_error(&self, surface: PlaceholderSurface, error: &str) {
        let title = surface.title();
        let message = surface.error_message(error);
        match surface.secondary_kind() {
            None => self.show_message_text_placeholder(&title, &message),
            Some(kind) => {
                if let Some(view) = self.secondary_view() {
                    view.show_error(kind, &title, &message);
                }
                self.show_secondary_surface();
            }
        }
    }

    fn show_thread_error(&self, error: &str) {
        let message = localized_replies_error(error);
        self.show_thread_placeholder(&message);
    }

    fn mark_image_asset_failed(&self, key: &str) {
        let imp = self.imp();
        imp.pending_image_assets.borrow_mut().remove(key);
        imp.recovering_image_assets.borrow_mut().remove(key);
        imp.failed_image_assets
            .borrow_mut()
            .insert_evicting(key.to_string());
        imp.image_assets.borrow_mut().remove(key);
        self.patch_image_asset(key);
    }

    /// Shows the arrived avatar image `key` in the open profile dialog and
    /// member list, which are not timeline rows and rebind on their own.
    fn show_arrived_avatar(
        &self,
        key: &str,
        avatar_user_ids: &[String],
        profile_user: Option<&String>,
        context: &MessageRenderContext,
    ) {
        let profile_user = profile_user.filter(|user_id| {
            avatar_user_ids.contains(user_id)
                || self.user_avatar_url(user_id).as_deref() == Some(key)
        });
        if avatar_user_ids.is_empty() && profile_user.is_none() {
            return;
        }
        let Some(path) = crate::timeline_message_widget::resolve_cached_asset_path(key, context)
        else {
            return;
        };
        for user_id in avatar_user_ids {
            crate::channel_details_dialog::set_member_avatar_path(user_id, &path);
        }
        if let Some(user_id) = profile_user {
            self.refresh_profile_dialog(user_id);
        }
    }

    /// A render context carrying only the image state of `keys` (and the
    /// shared avatar map), for merging arrived images into bound timelines
    /// (`update_image_assets`). Looks up just those keys: no titles, no
    /// settings read, no copy of the whole image map.
    fn image_asset_context(&self, keys: &HashSet<String>) -> MessageRenderContext {
        let imp = self.imp();
        let image_assets = imp.image_assets.borrow();
        let failed = imp.failed_image_assets.borrow();
        MessageRenderContext {
            user_avatar_urls: imp
                .workspace
                .user_directory
                .user_avatar_urls
                .borrow()
                .clone(),
            image_assets: keys
                .iter()
                .filter_map(|key| {
                    image_assets
                        .path(key)
                        .map(|path| (key.clone(), path.to_path_buf()))
                })
                .collect(),
            failed_image_urls: keys
                .iter()
                .filter(|key| failed.contains(key))
                .cloned()
                .collect(),
            ..MessageRenderContext::default()
        }
    }

    /// Records that image asset `key` (an avatar, custom emoji or preview)
    /// arrived, failed or was evicted. The surfaces showing it refresh in the
    /// next frame flush, once for every asset that changed in that frame.
    fn patch_image_asset(&self, key: &str) {
        self.imp()
            .arrived_image_keys
            .borrow_mut()
            .insert(key.to_string());
        self.queue_ui_invalidations(UiInvalidations::IMAGES);
    }

    /// Refreshes the surfaces that show any of `keys`. Timelines re-render
    /// the affected rows in place, so scroll position and focus are kept;
    /// assets nothing shows are ignored. One render context (holding only
    /// these keys' image state) and one pass over the messages serve the
    /// whole batch. Returns the surfaces that need a full re-render.
    fn apply_arrived_images(&self, keys: &HashSet<String>) -> UiInvalidations {
        let mut invalidations = UiInvalidations::default();
        if keys.is_empty() {
            return invalidations;
        }
        for key in keys {
            self.sync_workspace_icon(key);
        }
        self.apply_arrived_canvas_images(keys);
        let avatar_users_by_key = {
            let imp = self.imp();
            let avatar_urls = imp
                .workspace
                .user_directory
                .user_avatar_urls
                .borrow()
                .clone();
            let mut index = imp.avatar_user_index.borrow_mut();
            let users_by_url = index.users_by_url(&avatar_urls);
            keys.iter()
                .filter_map(|key| users_by_url.get(key).map(|users| (key, users.clone())))
                .collect::<HashMap<_, _>>()
        };
        let avatar_user_ids = avatar_users_by_key
            .values()
            .flatten()
            .cloned()
            .collect::<HashSet<_>>();
        let context = self.image_asset_context(keys);
        let profile_user = crate::profile_dialog::open_user_id();
        for key in keys {
            let users = avatar_users_by_key
                .get(key)
                .map(Vec::as_slice)
                .unwrap_or_default();
            self.show_arrived_avatar(key, users, profile_user.as_ref(), &context);
        }
        let is_key = |candidate: &str| keys.contains(candidate);
        let (main_uses_asset, timeline_rows, thread_rows, main_view) = {
            let custom_emojis = self.imp().custom_emojis.borrow();
            let main_uses = self.main_view_uses_image_asset(&custom_emojis, is_key)
                || (!avatar_user_ids.is_empty()
                    && !self.main_view_user_ids().is_disjoint(&avatar_user_ids));
            let state = self.imp().workspace.view.borrow();
            // The conversation timeline keeps its rows while another main
            // view shows, and its re-renders leave image changes to this path.
            let timeline_rows = state
                .last_channel_id()
                .map(|channel_id| {
                    messages_showing_image_asset(
                        state.channel_messages(channel_id),
                        &custom_emojis,
                        is_key,
                        &avatar_user_ids,
                    )
                })
                .unwrap_or_default();
            let thread_rows = if state.selected_thread_ts().is_some() {
                messages_showing_image_asset(
                    state.current_thread_messages(),
                    &custom_emojis,
                    is_key,
                    &avatar_user_ids,
                )
            } else {
                HashSet::new()
            };
            (main_uses, timeline_rows, thread_rows, state.main_view())
        };
        let thread_uses_asset = !thread_rows.is_empty();

        let native_timeline = self.imp().native_timeline_view.borrow().clone();
        if let Some(timeline) = native_timeline
            .as_ref()
            .filter(|_| !timeline_rows.is_empty())
        {
            timeline.update_image_assets(&context, Some(keys), timeline_rows);
        }
        if main_uses_asset
            && (main_view != MainMessageView::Conversation || native_timeline.is_none())
        {
            invalidations.insert(UiInvalidations::MAIN);
        }
        if thread_uses_asset {
            let native_timeline = self.thread_pane().native_timeline_view.borrow().clone();
            match native_timeline {
                Some(timeline) => timeline.update_image_assets(&context, Some(keys), thread_rows),
                None => {
                    invalidations.insert(UiInvalidations::THREAD);
                }
            }
        }
        invalidations
    }

    fn show_conversation_load_error(&self, error: &str) {
        self.set_sidebar_error(error);
    }

    fn apply_workspace_patch(&self, patch: &WorkspacePatch, merged_patches: usize) {
        let started = Instant::now();
        let selected_before = self.selected_channel_id();
        let pending_before = self.imp().pending_last_conversation.borrow().clone();
        let revision = patch.revision();
        let application = self.imp().workspace.apply_workspace_patch(patch);
        let Some(application) = application else {
            crate::debug::log(
                "ui",
                &format!(
                    "WorkspacePatchIgnored reason=stale revision={}",
                    revision.value()
                ),
            );
            return;
        };
        #[cfg(test)]
        self.imp()
            .workspace_patch_applies
            .set(self.imp().workspace_patch_applies.get() + 1);
        if application.users_reset()
            || !application.changed_user_ids().is_empty()
            || !application.projected_user_ids().is_empty()
        {
            self.sync_workspace_user_projection(application.projected_user_ids());
        }
        if !application.timeline_changes().is_empty() {
            self.apply_workspace_timeline_projection(revision, application.timeline_changes());
        }
        if application.conversation_changed() {
            self.invalidate_composer_completions();
            if !application.removals().is_empty() {
                remove_patch_departures_from_discovery(
                    Arc::make_mut(&mut self.imp().discovered_channels.borrow_mut()),
                    application.removals(),
                );
            }
            for removal in application.removals() {
                let channel_id = removal.channel_id();
                if selected_before.as_deref() == Some(channel_id)
                    || pending_before
                        .as_ref()
                        .is_some_and(|pending| pending.channel_id == channel_id)
                {
                    self.clear_last_conversation();
                }
                self.imp()
                    .pending_opened_conversation_ids
                    .borrow_mut()
                    .remove(channel_id);
                if removal.was_visible() {
                    let title = gettext("Select a conversation");
                    self.imp().message_title.set_title(&title);
                    self.show_message_placeholder(&title);
                    self.render_closed_thread();
                }
            }
            let canvas = if application.conversation_reset() || !application.removals().is_empty() {
                UiInvalidations::CANVAS
            } else {
                self.canvas_patch_invalidations(application.changed_conversation_ids())
            };
            self.queue_ui_invalidations(canvas);
            if application.conversation_reset() {
                self.sync_conversations_from_catalog();
            } else {
                self.sync_changed_conversations(
                    application.changed_conversation_ids(),
                    application.conversation_structure_changed(),
                );
            }
        }
        if !application.read_state_changed_ids().is_empty() || application.conversation_reset() {
            self.queue_ui_invalidations(UiInvalidations::ACTIVITY_BADGE);
            self.queue_activity_refresh();
        }
        if !application.read_state_changed_ids().is_empty() {
            if !application.conversation_reset() {
                self.queue_changed_conversations(application.read_state_changed_ids());
            }
            // Only the visible channel's read state moves its "New" line.
            let visible_changed = self
                .visible_channel_id()
                .is_some_and(|visible| application.read_state_changed_ids().contains(&visible));
            if visible_changed {
                self.queue_ui_invalidations(UiInvalidations::MAIN_READ_MARKS);
            }
        }
        if application.thread_catalog_changed() {
            self.queue_activity_refresh();
            // Sidebar thread sub-rows ("Thread (N responses) (M unread)")
            // are derived from the thread catalog independently of which
            // main view is active, so they need their own invalidation here.
            let mut invalidations = UiInvalidations::SIDEBAR | UiInvalidations::THREADS_BADGE;
            if self.current_main_view() == MainMessageView::Threads {
                invalidations.insert(UiInvalidations::MAIN);
            }
            if application.selected_thread_record_changed() {
                invalidations.insert(UiInvalidations::THREAD_READ_MARKS);
            }
            self.queue_ui_invalidations(invalidations);
        }
        let timeline_count = application.timeline_changes().len();
        log_performance(started, |elapsed_ms| {
            format!(
                "workspace_patch_apply patches={merged_patches} changes={} timelines={timeline_count} elapsed_ms={:.2}",
                patch.changes().len(),
                elapsed_ms
            )
        });
    }

    fn sync_workspace_user_projection(&self, affected_user_ids: &[String]) {
        // `WorkspaceSessionState::apply_workspace_patch` already updated
        // `user_directory` at each reset (`replace = true`) and partial upsert
        // (`replace = false`); only surface invalidation and expiry remain.
        self.schedule_status_expiry();
        self.update_huddle_surface();
        if !affected_user_ids.is_empty() {
            // Only projected values (names, avatars, statuses, bots) reach
            // the composer and the timelines; other profile changes do not.
            for target in COMPOSER_TARGETS {
                self.refresh_composer_mention_names(target);
            }
            self.invalidate_composer_completions();
            self.patch_users_on_timelines(affected_user_ids);
            self.queue_user_projection_invalidations(affected_user_ids);
        }
        self.flush_pending_message_notifications();
    }

    fn queue_user_projection_invalidations(&self, affected_user_ids: &[String]) {
        let invalidations = {
            let imp = self.imp();
            let conversations = imp.workspace.conversations.borrow();
            let current_user_id = imp.current_user_id.borrow();
            let visible_channel_id = self.visible_channel_id();
            user_projection_invalidations(
                conversations.iter(),
                affected_user_ids,
                current_user_id.as_deref(),
                visible_channel_id.as_deref(),
                imp.conversation_picker_view
                    .borrow()
                    .as_ref()
                    .map(|view| view.include_discovery),
            )
        };
        if !invalidations.is_empty() {
            self.queue_ui_invalidations(invalidations);
        }
        if !affected_user_ids.is_empty() {
            self.queue_activity_refresh();
        }
    }

    fn apply_workspace_timeline_projection(
        &self,
        _revision: WorkspaceRevision,
        changes: &[TimelineProjectionApplication],
    ) {
        #[cfg(test)]
        self.imp()
            .workspace_timeline_projections
            .set(self.imp().workspace_timeline_projections.get() + 1);
        let mut refresh_derived_view = false;
        for change in changes {
            refresh_derived_view |= change.derived_view_changed();
            if !change.render() {
                continue;
            }
            let (surface, channel_id, has_context, fallback) = match change.target() {
                TimelineTarget::Channel(channel_id) => (
                    TimelineSurfaceId::Main,
                    channel_id.as_str(),
                    self.imp()
                        .workspace
                        .view
                        .borrow()
                        .has_channel_context(channel_id),
                    UiInvalidations::MAIN,
                ),
                TimelineTarget::Thread {
                    channel_id,
                    thread_ts,
                } => (
                    TimelineSurfaceId::Thread,
                    channel_id.as_str(),
                    self.imp()
                        .workspace
                        .view
                        .borrow()
                        .has_thread_context(channel_id, thread_ts),
                    UiInvalidations::THREAD,
                ),
            };
            if has_context {
                self.queue_ui_invalidations(fallback);
                continue;
            }
            if change.operations().is_empty() {
                continue;
            }

            for operation in change.operations() {
                match operation {
                    TimelineProjectionOperation::Upsert { message, .. } => {
                        let m = std::sync::Arc::new(message.as_ref().clone());
                        self.request_user_names(std::slice::from_ref(&m));
                        let m = std::sync::Arc::new(message.as_ref().clone());
                        self.request_image_assets(std::iter::once(&m));
                        if let Ok(target) = MessageRef::new(channel_id, message.ts.clone()) {
                            let _ = self
                                .imp()
                                .message_control_registry
                                .borrow_mut()
                                .replace_message_with_controls(
                                    surface,
                                    target,
                                    message_action_control_keys(
                                        message,
                                        self.browser_message_actions_available(),
                                    ),
                                );
                        }
                    }
                    TimelineProjectionOperation::Remove { message_ts } => {
                        if let Ok(target) = MessageRef::new(channel_id, message_ts.clone()) {
                            self.imp()
                                .message_control_registry
                                .borrow_mut()
                                .remove_message(surface, &target);
                        }
                    }
                }
            }
            self.queue_ui_invalidations(fallback);
        }
        if refresh_derived_view {
            // Search and Saved views re-render once per frame, not per patch.
            self.queue_ui_invalidations(UiInvalidations::MAIN);
        }
    }

    fn set_sidebar_error(&self, error: &str) {
        let imp = self.imp();
        let has_conversations = !imp.workspace.conversations.borrow().is_empty();
        *imp.sidebar_error.borrow_mut() = Some(error.to_string());
        if sidebar_error_change_needs_render(has_conversations) {
            self.queue_sidebar_render();
        }
    }

    fn populate_conversations(&self, conversations: Vec<SlackConversation>) {
        let incoming_ids = conversations
            .iter()
            .map(|conversation| conversation.id.as_str())
            .collect::<HashSet<_>>();
        let pending_ids = self.imp().pending_opened_conversation_ids.borrow().clone();
        let preserve_opened = {
            let catalog = self.imp().workspace.conversations.borrow();
            pending_ids
                .iter()
                .filter(|id| !incoming_ids.contains(id.as_str()))
                .filter_map(|id| catalog.get(id).cloned())
                .collect::<Vec<_>>()
        };
        {
            let mut catalog = self.imp().workspace.conversations.borrow_mut();
            let mut snapshot = catalog.begin_membership_snapshot();
            for conversation in conversations {
                snapshot.upsert(conversation);
            }
            if !catalog.commit_membership_snapshot(snapshot) {
                return;
            }
            for conversation in preserve_opened {
                catalog.upsert_opened(conversation);
            }
        }
        self.imp()
            .pending_opened_conversation_ids
            .borrow_mut()
            .clear();
        self.sync_conversations_from_catalog();
    }

    fn sync_conversations_from_catalog(&self) {
        self.invalidate_composer_completions();
        *self.imp().sidebar_error.borrow_mut() = None;
        self.request_conversation_user_names();
        // Restore, notification and URI intents below select from workspace
        // state, not the sidebar store, and sidebar selection never navigates
        // (only `connect_activate` does), so the rebuild can wait for the tick.
        self.queue_sidebar_render();
        self.refresh_current_conversation_title();
        self.finish_conversation_catalog_sync();
    }

    fn sync_changed_conversations(&self, changed_channel_ids: &[String], structure_changed: bool) {
        self.invalidate_composer_completions();
        *self.imp().sidebar_error.borrow_mut() = None;
        self.request_changed_conversation_user_names(changed_channel_ids);
        if structure_changed {
            self.queue_sidebar_render();
        } else {
            self.queue_changed_conversations(changed_channel_ids);
        }
        if self.selected_channel_id().as_ref().is_some_and(|selected| {
            changed_channel_ids
                .iter()
                .any(|channel_id| channel_id == selected)
        }) {
            self.refresh_current_conversation_title();
        }
        self.finish_conversation_catalog_sync();
    }

    fn render_changed_conversations(&self, changed_channel_ids: &[String]) -> bool {
        if changed_channel_ids.is_empty() {
            return true;
        }
        if self.imp().sidebar_unread_filter_switch.is_active() {
            // Unread state changes add or remove rows, so membership is not
            // stable enough for incremental row updates.
            return false;
        }
        let started = Instant::now();
        let rows = {
            let imp = self.imp();
            let conversations = imp.workspace.conversations.borrow();
            let user_names = imp.workspace.user_directory.user_names.borrow();
            let user_search_aliases = imp.workspace.user_directory.user_search_aliases.borrow();
            let user_full_names = imp.workspace.user_directory.user_full_names.borrow();
            let user_statuses = imp.workspace.user_directory.user_statuses.borrow();
            let user_avatar_urls = imp.workspace.user_directory.user_avatar_urls.borrow();
            let current_user_id = imp.current_user_id.borrow();
            let read_states = imp.workspace.read_states.borrow();
            let draft_channel_ids = self.draft_channel_ids();
            let query = imp.sidebar_filter_entry.text();
            let selected_channel = self.visible_channel_id();
            let active_huddle_channel_id = imp
                .huddle_snapshot
                .borrow()
                .huddle
                .as_ref()
                .map(|huddle| huddle.channel_id.clone());
            // Group DM rows need the full starred-user set; skip the scan
            // when no group DM changed.
            let starred_user_ids = changed_channel_ids
                .iter()
                .filter_map(|channel_id| conversations.get(channel_id))
                .any(|conversation| {
                    sidebar::conversation_kind(conversation) == ConversationKind::GroupDirectMessage
                })
                .then(|| {
                    sidebar::starred_user_ids(conversations.iter(), current_user_id.as_deref())
                });
            let options = sidebar::SidebarBuildOptions {
                selected_channel: selected_channel.as_deref(),
                active_huddle_channel_id: active_huddle_channel_id.as_deref(),
                current_user_id: current_user_id.as_deref(),
                query: query.as_str(),
                unread_only: false,
                unread_thread_channel_ids: None,
                read_states: Some(&read_states),
                draft_channel_ids: Some(&draft_channel_ids),
                loading: false,
                has_error: imp.sidebar_error.borrow().is_some(),
                user_search_aliases: Some(&user_search_aliases),
                user_full_names: Some(&user_full_names),
                user_statuses: Some(&user_statuses),
                user_avatar_urls: Some(&user_avatar_urls),
                starred_user_ids: starred_user_ids.as_ref(),
                catalog_stamp: Some(conversations.content_stamp()),
            };
            let mut rows = Vec::with_capacity(changed_channel_ids.len());
            for channel_id in changed_channel_ids {
                let Some(conversation) = conversations.get(channel_id) else {
                    return false;
                };
                let row = sidebar::sidebar_row_for_conversation(conversation, &user_names, options);
                if !sidebar_row_has_stable_incremental_membership(&row) {
                    return false;
                }
                rows.push(row);
            }
            rows
        };

        if !self.reconcile_sidebar_conversation_rows(&rows) {
            return false;
        }
        self.sync_workspace_chrome();
        log_performance(started, |elapsed_ms| {
            format!(
                "sidebar_patch conversations={} elapsed_ms={:.2}",
                rows.len(),
                elapsed_ms
            )
        });
        true
    }

    fn finish_conversation_catalog_sync(&self) {
        self.imp().workspace_ready.set(true);
        let explicit_intent_opened = self.activate_pending_navigation_intents();
        self.restore_last_conversation(false, explicit_intent_opened);
        self.invalidate_conversation_picker();

        if !self.imp().workspace.conversations.borrow().is_empty()
            && !self.imp().initial_sync_complete.get()
        {
            self.imp().initial_sync_complete.set(true);
            self.render_workspace_lifecycle();
        }
    }

    fn populate_user_names(&self, user_names: HashMap<String, String>) {
        if user_names.is_empty() {
            return;
        }

        let changed_user_ids = {
            let directory = &self.imp().workspace.user_directory;
            let user_names = user_names
                .into_iter()
                .filter(|(user_id, display_name)| {
                    !user_id.trim().is_empty() && !display_name.trim().is_empty()
                })
                .collect::<Vec<_>>();
            {
                let mut pending_user_ids = directory.pending_user_ids.borrow_mut();
                for (user_id, _) in &user_names {
                    pending_user_ids.remove(user_id);
                }
            }
            let mut changed_user_ids = directory
                .merge_user_names(user_names)
                .into_iter()
                .collect::<Vec<_>>();
            changed_user_ids.sort();
            changed_user_ids
        };

        if changed_user_ids.is_empty() {
            return;
        }

        for target in COMPOSER_TARGETS {
            self.refresh_composer_mention_names(target);
        }
        self.patch_users_on_timelines(&changed_user_ids);
        self.update_huddle_surface();
        self.queue_user_projection_invalidations(&changed_user_ids);
        self.flush_pending_message_notifications();
    }

    fn schedule_status_expiry(&self) {
        let imp = self.imp();
        let generation = imp.status_expiry_generation.get().saturating_add(1);
        imp.status_expiry_generation.set(generation);
        let now = current_unix_seconds();
        let Some(expiration) =
            nearest_status_expiration(&imp.workspace.user_directory.user_statuses.borrow(), now)
        else {
            return;
        };
        let delay = Duration::from_secs(expiration.saturating_sub(now).max(1) as u64);
        let weak_window = self.downgrade();
        glib::timeout_add_local_once(delay, move || {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            if window.imp().status_expiry_generation.get() == generation {
                let directory = &window.imp().workspace.user_directory;
                let mut user_ids = directory
                    .remove_expired_statuses(current_unix_seconds())
                    .into_iter()
                    .collect::<Vec<_>>();
                user_ids.extend(directory.user_statuses.borrow().keys().cloned());
                window.patch_users_on_timelines(&user_ids);
                window.queue_user_projection_invalidations(&user_ids);
                window.schedule_status_expiry();
            }
        });
    }

    /// User ids the active main view renders, computed once per call.
    fn main_view_user_ids(&self) -> HashSet<String> {
        let state = self.imp().workspace.view.borrow();
        let mut user_ids = HashSet::new();
        match state.main_view() {
            MainMessageView::Conversation => {
                if let Some(channel_id) = state.visible_channel_id() {
                    collect_message_user_ids(state.channel_messages(channel_id), &mut user_ids);
                }
            }
            MainMessageView::Threads => {
                let observed = self.followed_thread_roots();
                for (_, message) in &observed {
                    collect_thread_root_user_ids(message, &mut user_ids);
                }
                let conversations = self.imp().workspace.conversations.borrow();
                let channel_ids = observed
                    .iter()
                    .map(|(channel_id, _)| channel_id.as_str())
                    .collect::<HashSet<_>>();
                for channel_id in channel_ids {
                    if let Some(conversation) = conversations.get(channel_id) {
                        user_ids.extend(conversation.display_user_ids());
                    }
                }
            }
            MainMessageView::Search => {
                for result in state.search_results() {
                    collect_search_result_user_ids(result, &mut user_ids);
                }
            }
            MainMessageView::Saved => {
                for message in state
                    .saved_items()
                    .iter()
                    .filter_map(|item| item.message.as_ref())
                {
                    let m = std::sync::Arc::new(message.clone());
                    collect_message_user_ids(std::slice::from_ref(&m), &mut user_ids);
                }
            }
            MainMessageView::Files => {
                user_ids.extend(state.files().iter().filter_map(|file| file.user.clone()));
            }
            MainMessageView::Placeholder => {}
        }
        user_ids
    }

    fn main_view_uses_image_asset(
        &self,
        custom_emojis: &HashMap<String, String>,
        is_key: impl Fn(&str) -> bool,
    ) -> bool {
        let state = self.imp().workspace.view.borrow();
        match state.main_view() {
            MainMessageView::Conversation => state.visible_channel_id().is_some_and(|channel_id| {
                messages_use_image_asset(state.channel_messages(channel_id), custom_emojis, &is_key)
            }),
            MainMessageView::Threads => self.followed_thread_roots().iter().any(|(_, message)| {
                messages_use_image_asset(
                    std::slice::from_ref(&std::sync::Arc::new(message.clone())),
                    custom_emojis,
                    &is_key,
                )
            }),
            MainMessageView::Saved => state.saved_items().iter().any(|item| {
                item.message.as_ref().is_some_and(|message| {
                    messages_use_image_asset(
                        std::slice::from_ref(&std::sync::Arc::new(message.clone())),
                        custom_emojis,
                        &is_key,
                    )
                })
            }),
            MainMessageView::Files => state
                .files()
                .iter()
                .filter_map(image_asset_request)
                .any(|(candidate, _)| is_key(&candidate)),
            MainMessageView::Search | MainMessageView::Placeholder => false,
        }
    }

    /// Queues at most one main and one thread re-render for a batch of changed users.
    fn patch_users_on_timelines<'a>(&self, user_ids: impl IntoIterator<Item = &'a String>) {
        let user_ids = user_ids.into_iter().collect::<Vec<_>>();
        if user_ids.is_empty() {
            return;
        }
        let (mut main_user_ids, thread_user_ids) = {
            let state = self.imp().workspace.view.borrow();
            let mut main_user_ids = HashSet::new();
            if let Some(channel_id) = state.visible_channel_id() {
                collect_message_user_ids(state.channel_messages(channel_id), &mut main_user_ids);
            }
            let mut thread_user_ids = HashSet::new();
            if state.selected_thread_ts().is_some() {
                collect_message_user_ids(state.current_thread_messages(), &mut thread_user_ids);
            }
            (main_user_ids, thread_user_ids)
        };
        main_user_ids.extend(self.main_view_user_ids());

        if user_ids.iter().any(|id| main_user_ids.contains(*id)) {
            self.queue_ui_invalidations(UiInvalidations::MAIN);
        }
        if user_ids.iter().any(|id| thread_user_ids.contains(*id)) {
            self.queue_ui_invalidations(UiInvalidations::THREAD);
        }
    }

    fn unread_thread_summaries(&self) -> Vec<sidebar::SidebarThreadSummary> {
        let imp = self.imp();
        let current_user_id = imp.current_user_id.borrow();
        let Some(current_user_id) = current_user_id.as_deref() else {
            return Vec::new();
        };
        imp.workspace
            .threads
            .borrow()
            .unread_summaries_for_user(current_user_id)
            .map(|(channel_id, thread_ts, reply_count, unread_count)| {
                sidebar::SidebarThreadSummary {
                    channel_id: channel_id.to_string(),
                    thread_ts: thread_ts.to_string(),
                    reply_count,
                    unread_count,
                }
            })
            .collect()
    }

    /// Renders the full sidebar immediately. Call sites that do not need the
    /// store rebuilt synchronously should use `queue_sidebar_render` instead
    /// so bursts of changes cost one render per frame.
    fn render_conversations(&self) {
        let started = Instant::now();
        // This render covers any queued sidebar flush, so drop it rather than
        // rebuilding the same rows again on the next tick.
        self.imp()
            .pending_ui_invalidations
            .borrow_mut()
            .clear_flags(UiInvalidations::SIDEBAR | UiInvalidations::SIDEBAR_ROWS);
        self.sync_workspace_chrome();
        let thread_summaries = self.unread_thread_summaries();
        let unread_thread_channel_ids = thread_summaries
            .iter()
            .map(|summary| summary.channel_id.clone())
            .collect::<HashSet<_>>();
        let (model, conversation_count) = {
            let imp = self.imp();
            let conversations = imp.workspace.conversations.borrow();
            let user_names = imp.workspace.user_directory.user_names.borrow();
            let user_search_aliases = imp.workspace.user_directory.user_search_aliases.borrow();
            let selected_channel = self.visible_channel_id();
            let active_huddle_channel_id = imp
                .huddle_snapshot
                .borrow()
                .huddle
                .as_ref()
                .map(|huddle| huddle.channel_id.clone());
            let model = sidebar::build_sidebar_list(
                conversations.iter(),
                &user_names,
                sidebar::SidebarBuildOptions {
                    selected_channel: selected_channel.as_deref(),
                    active_huddle_channel_id: active_huddle_channel_id.as_deref(),
                    current_user_id: imp.current_user_id.borrow().as_deref(),
                    query: imp.sidebar_filter_entry.text().as_str(),
                    unread_only: imp.sidebar_unread_filter_switch.is_active(),
                    unread_thread_channel_ids: Some(&unread_thread_channel_ids),
                    read_states: Some(&imp.workspace.read_states.borrow()),
                    draft_channel_ids: Some(&self.draft_channel_ids()),
                    loading: false,
                    has_error: imp.sidebar_error.borrow().is_some(),
                    user_search_aliases: Some(&user_search_aliases),
                    user_full_names: Some(&imp.workspace.user_directory.user_full_names.borrow()),
                    user_statuses: Some(&imp.workspace.user_directory.user_statuses.borrow()),
                    user_avatar_urls: Some(&imp.workspace.user_directory.user_avatar_urls.borrow()),
                    starred_user_ids: None,
                    catalog_stamp: Some(conversations.content_stamp()),
                },
            );
            (model, conversations.len())
        };

        self.reconcile_sidebar(model.keyed_items_with_collapsed_sections(
            &self.imp().collapsed_sidebar_sections.borrow(),
            &thread_summaries,
        ));
        log_performance(started, |elapsed_ms| {
            format!(
                "sidebar_render render_seq={} conversations={} elapsed_ms={:.2}",
                SIDEBAR_RENDER_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1,
                conversation_count,
                elapsed_ms
            )
        });
    }

    pub(crate) fn show_sidebar_context_menu(
        &self,
        row: &gtk::Widget,
        channel_id: &str,
        pointing_to: Option<gtk::gdk::Rectangle>,
    ) -> Option<gtk::Popover> {
        let popover = gtk::Popover::new();
        popover.add_css_class("sidebar-context-menu");
        popover.set_parent(row);
        popover.set_pointing_to(pointing_to.as_ref());
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        let menu = gtk::Box::new(gtk::Orientation::Vertical, 0);
        menu.set_margin_top(6);
        menu.set_margin_bottom(6);
        menu.set_margin_start(6);
        menu.set_margin_end(6);

        let conversation = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .cloned();

        if let Some(conv) = conversation.as_ref() {
            let mark_read_button = gtk::Button::with_label(&gettext("Mark as read"));
            mark_read_button.add_css_class("flat");
            let channel_id_clone = channel_id.to_string();
            let weak_window = self.downgrade();
            let popover_for_read = popover.clone();
            let target_ts = conv
                .latest_message_ts()
                .map(ToString::to_string)
                .unwrap_or_else(|| {
                    format!(
                        "{}.000000",
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs()
                    )
                });
            mark_read_button.connect_clicked(move |_| {
                popover_for_read.popdown();
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                // An explicit mark read ends a mark-unread hold.
                window
                    .imp()
                    .read_hold
                    .borrow_mut()
                    .release(&channel_id_clone);
                window.mark_conversation_read(&channel_id_clone, &target_ts);
            });
            menu.append(&mark_read_button);
        }

        if let Some(action) = conversation
            .as_ref()
            .and_then(sidebar_conversation_star_action)
        {
            let star_button = gtk::Button::with_label(&gettext(action.label()));
            star_button.add_css_class("flat");
            let channel_id = channel_id.to_string();
            let weak_window = self.downgrade();
            let popover_for_star = popover.clone();
            star_button.connect_clicked(move |_| {
                popover_for_star.popdown();
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                window.set_status(&gettext(if action.starred {
                    "Starring conversation..."
                } else {
                    "Unstarring conversation..."
                }));
                window.send_command(RuntimeCommand::SetConversationStarred {
                    channel_id: channel_id.clone(),
                    starred: action.starred,
                });
            });
            menu.append(&star_button);
        }

        if let Some(action) = conversation.as_ref().and_then(conversation_profile_action) {
            let profile_button = gtk::Button::with_label(&gettext(action.label()));
            profile_button.add_css_class("flat");
            let weak_window = self.downgrade();
            let popover_for_profile = popover.clone();
            profile_button.connect_clicked(move |_| {
                popover_for_profile.popdown();
                if let Some(window) = weak_window.upgrade() {
                    window.show_profile_dialog(&action.user_id);
                }
            });
            menu.append(&profile_button);
        }

        if let Some(conversation) = conversation.as_ref() {
            let add_people_button = gtk::Button::with_label(&gettext("Add people"));
            add_people_button.add_css_class("flat");
            let conversation_for_add = conversation.clone();
            let weak_window = self.downgrade();
            let popover_for_people = popover.clone();
            add_people_button.connect_clicked(move |_| {
                popover_for_people.popdown();
                if let Some(window) = weak_window.upgrade() {
                    window.show_add_people_picker(&conversation_for_add);
                }
            });
            menu.append(&add_people_button);

            if conversation.is_mpim.unwrap_or(false) {
                let convert_button = gtk::Button::with_label(&gettext("Convert to channel"));
                convert_button.add_css_class("flat");
                let conversation_for_convert = conversation.clone();
                let weak_window = self.downgrade();
                let popover_for_convert = popover.clone();
                convert_button.connect_clicked(move |_| {
                    popover_for_convert.popdown();
                    if let Some(window) = weak_window.upgrade() {
                        window.show_convert_group_direct_message_dialog(&conversation_for_convert);
                    }
                });
                menu.append(&convert_button);
            }
        }
        if let Some(conversation) = conversation.filter(sidebar_conversation_can_leave) {
            let leave_button = gtk::Button::with_label(&gettext("Leave channel"));
            leave_button.add_css_class("flat");
            leave_button.add_css_class("destructive-action");
            let weak_window = self.downgrade();
            let popover_for_leave = popover.clone();
            leave_button.connect_clicked(move |_| {
                popover_for_leave.popdown();
                let Some(window) = weak_window.upgrade() else {
                    return;
                };
                if sidebar_conversation_leave_requires_confirmation(&conversation) {
                    window.confirm_leave_private_channel(&conversation);
                } else {
                    window.leave_channel(&conversation.id);
                }
            });
            menu.append(&leave_button);
        }

        popover.set_child(Some(&menu));
        popover.popup();
        Some(popover)
    }

    fn confirm_leave_private_channel(&self, conversation: &SlackConversation) {
        let channel_name = conversation.display_name();
        let dialog = adw::AlertDialog::builder()
            .heading(format!("{} {channel_name}?", gettext("Leave")))
            .body(gettext(
                "You won't be able to rejoin this private channel unless someone invites you again.",
            ))
            .default_response("cancel")
            .close_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("leave", &gettext("Leave channel"));
        dialog.set_response_appearance("leave", adw::ResponseAppearance::Destructive);
        let channel_id = conversation.id.clone();
        let weak_window = self.downgrade();
        dialog.connect_response(Some("leave"), move |_, _| {
            if let Some(window) = weak_window.upgrade() {
                window.leave_channel(&channel_id);
            }
        });
        dialog.present(Some(self));
    }

    fn leave_channel(&self, channel_id: &str) {
        self.send_command(RuntimeCommand::LeaveConversation {
            channel_id: channel_id.to_string(),
        });
    }

    fn reconcile_sidebar(&self, next_items: Vec<KeyedSidebarItem>) {
        let imp = self.imp();
        let selection = imp
            .conversation_list
            .model()
            .and_downcast::<gtk::SingleSelection>()
            .expect("sidebar list should own a single-selection model");
        let store = selection
            .model()
            .and_downcast::<gio::ListStore>()
            .expect("sidebar selection should own a list store");
        let mut projection = imp.sidebar_projection.borrow_mut();
        let operations = projection.reconcile(next_items);
        apply_sidebar_store_operations(&store, projection.items(), &operations);
        let selected_position = sidebar_selected_position(projection.items());
        drop(projection);
        let reveal = imp.reveal_sidebar_selection.take();
        if selected_position == gtk::INVALID_LIST_POSITION {
            selection.set_can_unselect(true);
            selection.set_selected(gtk::INVALID_LIST_POSITION);
        } else {
            selection.set_selected(selected_position);
            selection.set_can_unselect(false);
            if reveal {
                imp.conversation_list.scroll_to(
                    selected_position,
                    gtk::ListScrollFlags::NONE,
                    None,
                );
            }
        }
    }

    fn reconcile_sidebar_conversation_rows(&self, rows: &[SidebarRowModel]) -> bool {
        let imp = self.imp();
        let selection = imp
            .conversation_list
            .model()
            .and_downcast::<gtk::SingleSelection>()
            .expect("sidebar list should own a single-selection model");
        let store = selection
            .model()
            .and_downcast::<gio::ListStore>()
            .expect("sidebar selection should own a list store");
        let mut projection = imp.sidebar_projection.borrow_mut();
        let Some(operations) = projection.update_conversation_rows(rows) else {
            return false;
        };
        apply_sidebar_store_operations(&store, projection.items(), &operations);
        let selected_position = sidebar_selected_position(projection.items());
        drop(projection);
        if selected_position == gtk::INVALID_LIST_POSITION {
            selection.set_can_unselect(true);
            selection.set_selected(gtk::INVALID_LIST_POSITION);
        } else {
            selection.set_selected(selected_position);
            selection.set_can_unselect(false);
        }
        true
    }

    fn activate_sidebar_item(&self, position: u32) {
        let item = self
            .imp()
            .sidebar_projection
            .borrow()
            .items()
            .get(position as usize)
            .cloned();
        match item.map(|item| item.model) {
            Some(SidebarItemModel::SectionHeader { kind, .. }) => {
                self.toggle_sidebar_section(kind);
            }
            Some(SidebarItemModel::Conversation(model)) => {
                let title = self.conversation_title(&model.id);
                self.select_conversation(&model.id, &title);
            }
            Some(SidebarItemModel::ThreadSummary {
                channel_id,
                thread_ts,
                ..
            }) => {
                self.open_thread(&channel_id, &thread_ts);
            }
            Some(SidebarItemModel::Placeholder(_)) | None => {}
        }
    }

    fn toggle_sidebar_section(&self, section: SidebarSectionKind) {
        let mut collapsed = self.imp().collapsed_sidebar_sections.borrow_mut();
        toggle_sidebar_section_state(&mut collapsed, section);
        drop(collapsed);
        self.queue_ui_invalidations(UiInvalidations::SIDEBAR);
    }

    fn show_conversation_switcher(&self) {
        self.show_conversation_picker(
            "Switch conversation",
            "Search conversations",
            true,
            |window, action| match action.action {
                ConversationPickerAction::OpenConversation => {
                    let title = window.conversation_title(&action.channel_id);
                    window.select_conversation(&action.channel_id, &title);
                    true
                }
                ConversationPickerAction::JoinChannel => {
                    window.send_command(RuntimeCommand::JoinConversation {
                        channel_id: action.channel_id,
                    })
                }
                ConversationPickerAction::OpenDirectMessage => {
                    window.send_command(RuntimeCommand::OpenDirectMessage {
                        user_id: action.channel_id,
                    })
                }
            },
        );
        self.request_discovery();
    }

    /// Lists channels, people and user groups for the pickers and composer
    /// completion. Paging every channel is costly, so it runs when one of them
    /// first needs it or after `DISCOVERY_STARTUP_DELAY`, then at most once
    /// per `DISCOVERY_TTL`.
    fn request_discovery(&self) {
        let discovery = &self.imp().workspace.user_directory.discovery;
        if discovery.should_request(std::time::Instant::now()) {
            self.send_command(RuntimeCommand::DiscoverConversations);
        }
    }

    /// Starts discovery in the background once startup traffic has settled,
    /// so channel mention names and the pickers are filled without user
    /// action. Reconnects share the single timer and the discovery gate.
    fn schedule_startup_discovery(&self) {
        if !self
            .imp()
            .workspace
            .user_directory
            .discovery
            .schedule_startup()
        {
            return;
        }
        let weak_window = self.downgrade();
        glib::timeout_add_local_once(DISCOVERY_STARTUP_DELAY, move || {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            if window
                .imp()
                .workspace
                .user_directory
                .discovery
                .start_scheduled()
            {
                window.request_discovery();
            }
        });
    }

    fn show_change_status_dialog(&self) {
        if let Some(state) = self.imp().status_dialog.borrow().as_ref() {
            state.dialog.present(Some(self));
            return;
        }
        if self.imp().pending_status_update.borrow().is_some() {
            self.set_status(&gettext("A status update is already in progress"));
            return;
        }
        let Some(user_id) = self.imp().current_user_id.borrow().clone() else {
            self.set_status(&gettext("Your Slack profile is not available yet"));
            return;
        };
        let now = current_unix_seconds();
        let status = self
            .imp()
            .workspace
            .user_directory
            .user_statuses
            .borrow()
            .get(&user_id)
            .filter(|status| status.active_at(now))
            .cloned()
            .unwrap_or_default();
        self.present_change_status_dialog(status, None, false);
    }

    fn present_change_status_dialog(
        &self,
        status: SlackUserStatus,
        error: Option<&str>,
        clearing_retry: bool,
    ) {
        if let Some(state) = self.imp().status_dialog.borrow().as_ref() {
            state.dialog.present(Some(self));
            return;
        }

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_hexpand(true);
        if let Some(error) = error.filter(|error| !error.trim().is_empty()) {
            let error_label = gtk::Label::new(Some(error));
            error_label.set_wrap(true);
            error_label.set_xalign(0.0);
            error_label.add_css_class("error");
            error_label.set_accessible_role(gtk::AccessibleRole::Alert);
            error_label.update_property(&[gtk::accessible::Property::Description(error)]);
            content.append(&error_label);
        }

        let group = adw::PreferencesGroup::new();
        let status_entry = adw::EntryRow::builder()
            .title(gettext("Status"))
            .activates_default(true)
            .build();
        status_entry.set_text(status.text.trim());
        status_entry.set_tooltip_text(Some(&gettext(
            "Enter up to 100 characters for your Slack status",
        )));
        group.add(&status_entry);
        content.append(&group);

        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Set a status"))
            .body(gettext("Choose what teammates see beside your name."))
            .extra_child(&content)
            .default_response("save")
            .close_response("cancel")
            .build();

        let selected_emoji = Rc::new(RefCell::new(status.emoji_name().to_string()));
        let emoji_row = adw::ActionRow::builder()
            .title(gettext("Status emoji"))
            .activatable(true)
            .build();
        let emoji_preview =
            StatusEmojiPreview::new(status.emoji_name(), &self.imp().custom_emojis.borrow());
        let emoji_button = emoji_preview.button().clone();

        let weak_dialog = dialog.downgrade();
        let weak_status_entry = status_entry.downgrade();
        let selected_emoji_clone = selected_emoji.clone();
        let preview_for_picker = emoji_preview.clone();
        let weak_window = self.downgrade();

        let open_picker = move |btn: &gtk::Button| {
            let weak_dialog = weak_dialog.clone();
            let weak_status_entry = weak_status_entry.clone();
            let selected_emoji_clone = selected_emoji_clone.clone();
            let preview_for_picker = preview_for_picker.clone();
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let custom_emojis = window.imp().custom_emojis.borrow().clone();
            let picker = crate::emoji_picker_window::EmojiPickerWindow::new(
                btn,
                &custom_emojis,
                move |chosen| {
                    selected_emoji_clone.replace(chosen.to_string());
                    preview_for_picker.set_name(chosen);
                    if let (Some(dialog), Some(status_entry)) =
                        (weak_dialog.upgrade(), weak_status_entry.upgrade())
                    {
                        update_status_dialog_save_response(&dialog, &status_entry, chosen);
                    }
                },
            );
            picker.present();
        };

        let open_picker_clone = open_picker.clone();
        emoji_button.connect_clicked(open_picker_clone);
        let open_picker_row = open_picker;
        let weak_emoji_btn = emoji_button.downgrade();
        emoji_row.connect_activated(move |_| {
            if let Some(btn) = weak_emoji_btn.upgrade() {
                open_picker_row(&btn);
            }
        });
        emoji_row.add_suffix(&emoji_button);
        group.add(&emoji_row);

        let now = current_unix_seconds();
        let (expiration_labels, expiration_choices, expiration_selected) =
            status_expiration_options(status.expiration, now);
        let expiration_label_refs = expiration_labels
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>();
        let expiration_model = gtk::StringList::new(&expiration_label_refs);
        let expiration_row = adw::ComboRow::builder()
            .title(gettext("Clear after"))
            .model(&expiration_model)
            .selected(expiration_selected)
            .build();
        group.add(&expiration_row);

        dialog.add_response("cancel", &gettext("Cancel"));
        if status_dialog_clear_available(&status, now, clearing_retry) {
            dialog.add_response("clear", &gettext("Clear status"));
        }
        dialog.add_response("save", &gettext("Save"));
        dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        update_status_dialog_save_response(&dialog, &status_entry, &selected_emoji.borrow());

        {
            let weak_dialog = dialog.downgrade();
            let selected_name = selected_emoji.clone();
            status_entry.connect_changed(move |entry| {
                enforce_status_text_limit(entry);
                let Some(dialog) = weak_dialog.upgrade() else {
                    return;
                };
                update_status_dialog_save_response(&dialog, entry, &selected_name.borrow());
            });
        }

        let expiration_choice_count = expiration_choices.len();
        let expiration_choices = Rc::new(expiration_choices);
        let weak_status_entry = status_entry.downgrade();
        let weak_expiration_row = expiration_row.downgrade();
        let weak_window = self.downgrade();
        let dialog_draft = status.clone();
        let selected_emoji_for_response = selected_emoji.clone();
        dialog.connect_response(None, move |_, response| {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            window.imp().status_dialog.borrow_mut().take();
            let pending = match response {
                "clear" => Some(PendingStatusUpdate {
                    requested: SlackUserStatus::default(),
                    dialog_draft: dialog_draft.clone(),
                    clearing: true,
                }),
                "save" => {
                    let (Some(status_entry), Some(expiration_row)) =
                        (weak_status_entry.upgrade(), weak_expiration_row.upgrade())
                    else {
                        return;
                    };
                    let emoji = selected_emoji_for_response.borrow().clone();
                    let choice = expiration_choices
                        .get(expiration_row.selected() as usize)
                        .copied()
                        .unwrap_or(StatusExpirationChoice::Never);
                    let now = current_unix_seconds();
                    let (end_today, end_week) = status_expiration_boundaries(now);
                    let status = status_from_dialog_input(
                        status_entry.text().as_str(),
                        &emoji,
                        choice,
                        now,
                        end_today,
                        end_week,
                    );
                    Some(PendingStatusUpdate {
                        requested: status.clone(),
                        dialog_draft: status,
                        clearing: false,
                    })
                }
                _ => None,
            };
            if let Some(pending) = pending {
                window.submit_current_user_status(pending);
            }
        });

        self.imp()
            .status_dialog
            .borrow_mut()
            .replace(StatusDialogState {
                dialog: dialog.clone(),
                status_entry: status_entry.clone(),
                selected_emoji,
                emoji_preview,
                expiration_choice_count,
            });
        dialog.present(Some(self));
        status_entry.grab_focus();
        if let Some(state) = self.imp().status_dialog.borrow().as_ref() {
            write_status_dialog_test_state(self, state);
        }
    }

    fn submit_current_user_status(&self, pending: PendingStatusUpdate) {
        if self.imp().current_user_id.borrow().is_none() {
            self.set_status(&gettext("Your Slack profile is not available yet"));
            return;
        }
        let status = pending.requested.clone();
        self.imp()
            .pending_status_update
            .borrow_mut()
            .replace(pending);
        self.set_status(&gettext("Updating status..."));
        self.send_command(RuntimeCommand::SetCurrentUserStatus { status });
    }

    fn show_new_message_picker(&self) {
        self.show_people_picker(
            "New message",
            "Start conversation",
            &[],
            |window, user_ids| {
                if user_ids.len() == 1 {
                    window.send_command(RuntimeCommand::OpenDirectMessage {
                        user_id: user_ids[0].clone(),
                    })
                } else {
                    window.send_command(RuntimeCommand::OpenGroupDirectMessage { user_ids })
                }
            },
        );
    }

    fn show_add_people_picker(&self, conversation: &SlackConversation) {
        let excluded = conversation.display_user_ids();
        let conversation = conversation.clone();
        self.show_people_picker(
            "Add people",
            "Add",
            &excluded,
            move |window, mut user_ids| {
                if conversation.is_im.unwrap_or(false) || conversation.is_mpim.unwrap_or(false) {
                    user_ids.extend(conversation.display_user_ids());
                    user_ids.sort();
                    user_ids.dedup();
                    window.send_command(RuntimeCommand::OpenGroupDirectMessage { user_ids })
                } else {
                    window.send_command(RuntimeCommand::InviteToChannel {
                        channel_id: conversation.id.clone(),
                        user_ids,
                    })
                }
            },
        );
    }

    fn show_people_picker<F>(
        &self,
        title: &str,
        confirm_label: &str,
        excluded_user_ids: &[String],
        on_submit: F,
    ) where
        F: Fn(&Self, Vec<String>) -> bool + 'static,
    {
        let dialog = gtk::Window::builder()
            .title(title)
            .transient_for(self)
            .modal(true)
            .default_width(480)
            .default_height(560)
            .build();
        let container = gtk::Box::new(gtk::Orientation::Vertical, 8);
        container.set_margin_top(12);
        container.set_margin_bottom(12);
        container.set_margin_start(12);
        container.set_margin_end(12);
        dialog.set_child(Some(&container));
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(&gettext("Search people")));
        container.append(&search);
        let confirm = gtk::Button::with_label(confirm_label);
        confirm.add_css_class("suggested-action");
        confirm.set_sensitive(false);
        let confirm_for_checks = confirm.clone();
        let model = PeoplePickerModel::new(move |any_checked| {
            confirm_for_checks.set_sensitive(any_checked);
        });
        let list = model.list.clone();
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));
        container.append(&scroller);
        container.append(&confirm);
        let has_discovered_people = !self
            .imp()
            .workspace
            .user_directory
            .discovered_users
            .borrow()
            .is_empty();
        let shown = Rc::<RefCell<Vec<PeoplePickerPerson>>>::default();
        let discovery_complete = Rc::new(Cell::new(has_discovered_people));
        *self.imp().people_picker_view.borrow_mut() = Some(PeoplePickerView {
            model: model.clone(),
            search: search.clone(),
            confirm: confirm.clone(),
            excluded_user_ids: excluded_user_ids.iter().cloned().collect(),
            discovery_complete: discovery_complete.clone(),
            shown: shown.clone(),
        });
        self.imp()
            .people_picker_refresh
            .set(PickerRefreshGate::default());

        let weak_window = self.downgrade();
        list.connect_map(move |list| {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let is_active = window
                .imp()
                .people_picker_view
                .borrow()
                .as_ref()
                .is_some_and(|view| view.model.list == *list);
            let mut gate = window.imp().people_picker_refresh.get();
            let rebuild = is_active && gate.shown();
            window.imp().people_picker_refresh.set(gate);
            if rebuild {
                window.refresh_open_people_picker();
            }
        });

        let model_for_search = model.clone();
        let shown_for_search = shown.clone();
        let complete_for_search = discovery_complete.clone();
        search.connect_search_changed(move |search| {
            let query = search.text().trim().to_string();
            model_for_search.show(
                &query,
                people_picker_list_entries(
                    &shown_for_search.borrow(),
                    complete_for_search.get(),
                    &query,
                ),
            );
        });
        let weak_window = self.downgrade();
        let dialog_for_submit = dialog.clone();
        let on_submit = Rc::new(on_submit);
        confirm.connect_clicked(move |_| {
            let user_ids = model.checked_in(&shown.borrow());
            if let Some(window) = weak_window.upgrade() {
                if on_submit(&window, user_ids) {
                    dialog_for_submit.close();
                }
            }
        });

        let weak_window = self.downgrade();
        let list_for_close = list.clone();
        dialog.connect_close_request(move |_| {
            if let Some(window) = weak_window.upgrade() {
                let mut active = window.imp().people_picker_view.borrow_mut();
                if active
                    .as_ref()
                    .is_some_and(|view| view.model.list == list_for_close)
                {
                    active.take();
                }
            }
            glib::Propagation::Proceed
        });

        dialog.present();
        search.grab_focus();
        self.refresh_open_people_picker();
        self.request_discovery();
    }

    /// Marks people discovery complete and coalesces the open people
    /// picker's rebuild into the next frame flush.
    fn invalidate_people_picker(&self) {
        if let Some(view) = self.imp().people_picker_view.borrow().as_ref() {
            view.discovery_complete.set(true);
            self.queue_ui_invalidations(UiInvalidations::PEOPLE_PICKER);
        }
    }

    fn refresh_open_people_picker(&self) {
        let Some(view) = self.imp().people_picker_view.borrow().clone() else {
            return;
        };
        let mut gate = self.imp().people_picker_refresh.get();
        let rebuild = gate.request(view.model.list.is_mapped());
        self.imp().people_picker_refresh.set(gate);
        if !rebuild {
            return;
        }
        let discovery_complete = view.discovery_complete.get();
        let current_user_id = self.imp().current_user_id.borrow().clone();
        let people = people_picker_entries(
            &self
                .imp()
                .workspace
                .user_directory
                .discovered_users
                .borrow(),
            current_user_id.as_deref(),
            &view.excluded_user_ids,
        )
        .into_iter()
        .map(|(user_id, name)| PeoplePickerPerson::new(user_id, name))
        .collect::<Vec<_>>();
        if !people.is_empty() && *view.shown.borrow() == people {
            return;
        }
        view.model.retain_checked(
            &people
                .iter()
                .map(|person| person.user_id.clone())
                .collect::<HashSet<_>>(),
        );
        view.shown.borrow_mut().clone_from(&people);

        // Only people added, removed or renamed since the last refresh touch
        // the list; checked people, the scroll position and the search stay.
        let query = view.search.text().trim().to_string();
        view.model.show(
            &query,
            people_picker_list_entries(&people, discovery_complete, &query),
        );
        view.confirm.set_sensitive(view.model.has_checked());
    }

    fn show_new_channel_dialog(&self) {
        let dialog = gtk::Window::builder()
            .title(gettext("New channel"))
            .transient_for(self)
            .modal(true)
            .default_width(440)
            .build();
        let container = gtk::Box::new(gtk::Orientation::Vertical, 12);
        container.set_margin_top(18);
        container.set_margin_bottom(18);
        container.set_margin_start(18);
        container.set_margin_end(18);
        dialog.set_child(Some(&container));
        let name = gtk::Entry::new();
        name.set_placeholder_text(Some(&gettext("channel-name")));
        container.append(&name);
        let private = gtk::CheckButton::with_label(&gettext("Private channel"));
        container.append(&private);
        let create = gtk::Button::with_label(&gettext("Create channel"));
        create.add_css_class("suggested-action");
        create.set_sensitive(false);
        container.append(&create);
        let create_for_name = create.clone();
        name.connect_changed(move |name| {
            create_for_name.set_sensitive(valid_channel_name(name.text().as_str()));
        });
        let weak_window = self.downgrade();
        let dialog_for_create = dialog.clone();
        let name_for_create = name.clone();
        create.connect_clicked(move |_| {
            if let Some(window) = weak_window.upgrade() {
                if window.send_command(RuntimeCommand::CreateChannel {
                    name: name_for_create.text().trim().to_string(),
                    is_private: private.is_active(),
                }) {
                    dialog_for_create.close();
                }
            }
        });
        dialog.present();
        name.grab_focus();
    }

    fn show_convert_group_direct_message_dialog(&self, conversation: &SlackConversation) {
        let dialog = gtk::Window::builder()
            .title(gettext("Convert to channel"))
            .transient_for(self)
            .modal(true)
            .default_width(440)
            .build();
        let container = gtk::Box::new(gtk::Orientation::Vertical, 12);
        container.set_margin_top(18);
        container.set_margin_bottom(18);
        container.set_margin_start(18);
        container.set_margin_end(18);
        dialog.set_child(Some(&container));
        let name = gtk::Entry::new();
        name.set_placeholder_text(Some(&gettext("channel-name")));
        container.append(&name);
        let convert = gtk::Button::with_label(&gettext("Convert to channel"));
        convert.add_css_class("suggested-action");
        convert.set_sensitive(false);
        container.append(&convert);
        let convert_for_name = convert.clone();
        name.connect_changed(move |name| {
            convert_for_name.set_sensitive(valid_channel_name(name.text().as_str()));
        });
        let weak_window = self.downgrade();
        let dialog_for_convert = dialog.clone();
        let name_for_convert = name.clone();
        let channel_id = conversation.id.clone();
        let user_ids = conversation.display_user_ids();
        convert.connect_clicked(move |_| {
            if let Some(window) = weak_window.upgrade() {
                if window.send_command(RuntimeCommand::ConvertGroupDirectMessageToChannel {
                    channel_id: channel_id.clone(),
                    name: name_for_convert.text().trim().to_string(),
                    user_ids: user_ids.clone(),
                }) {
                    dialog_for_convert.close();
                }
            }
        });
        dialog.present();
        name.grab_focus();
    }

    fn show_conversation_picker<F>(
        &self,
        title: &str,
        placeholder: &str,
        include_discovery: bool,
        on_activate: F,
    ) where
        F: Fn(&Self, SidebarRowAction) -> bool + 'static,
    {
        if !include_discovery && self.imp().workspace.conversations.borrow().is_empty() {
            self.set_status(&gettext("No conversations loaded"));
            return;
        }

        let dialog = gtk::Window::builder()
            .title(title)
            .transient_for(self)
            .modal(true)
            .default_width(520)
            .default_height(560)
            .build();

        let container = gtk::Box::new(gtk::Orientation::Vertical, 8);
        container.set_margin_top(12);
        container.set_margin_bottom(12);
        container.set_margin_start(12);
        container.set_margin_end(12);
        dialog.set_child(Some(&container));

        let close_controller = gtk::EventControllerKey::new();
        close_controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let dialog_for_close = dialog.clone();
        close_controller.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                dialog_for_close.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        dialog.add_controller(close_controller);

        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some(placeholder));
        container.append(&search);

        let weak_window = self.downgrade();
        let model = ConversationPickerModel::new(move |entry| {
            weak_window.upgrade().map_or_else(
                || gtk::Label::new(None).upcast(),
                |window| window.conversation_picker_entry_widget(entry),
            )
        });
        let list = model.list.clone();
        model.bind_search_navigation(&search);

        let scroller = gtk::ScrolledWindow::new();
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));
        container.append(&scroller);

        model.show(
            "",
            vec![ConversationPickerListEntry::Placeholder(gettext(
                "Loading conversations…",
            ))],
        );

        *self.imp().conversation_picker_view.borrow_mut() = Some(ConversationPickerView {
            model: model.clone(),
            search: search.clone(),
            include_discovery,
        });
        self.imp()
            .conversation_picker_refresh
            .set(PickerRefreshGate::default());

        let weak_window = self.downgrade();
        list.connect_map(move |list| {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let is_active = window
                .imp()
                .conversation_picker_view
                .borrow()
                .as_ref()
                .is_some_and(|view| view.model.list == *list);
            let mut gate = window.imp().conversation_picker_refresh.get();
            let rebuild = is_active && gate.shown();
            window.imp().conversation_picker_refresh.set(gate);
            if rebuild {
                window.refresh_open_conversation_picker();
            }
        });

        let weak_window = self.downgrade();
        search.connect_search_changed(move |_| {
            if let Some(window) = weak_window.upgrade() {
                window.schedule_picker_filter();
            }
        });

        let weak_window = self.downgrade();
        let list_for_close = list.clone();
        dialog.connect_close_request(move |_| {
            if let Some(window) = weak_window.upgrade() {
                let closed_active_picker = {
                    let mut active = window.imp().conversation_picker_view.borrow_mut();
                    if active
                        .as_ref()
                        .is_some_and(|view| view.model.list == list_for_close)
                    {
                        active.take();
                        true
                    } else {
                        false
                    }
                };
                if closed_active_picker {
                    let generation = window
                        .imp()
                        .picker_filter_generation
                        .get()
                        .saturating_add(1);
                    window.imp().picker_filter_generation.set(generation);
                }
            }
            glib::Propagation::Proceed
        });

        let weak_window = self.downgrade();
        let dialog_for_activate = dialog.clone();
        list.connect_activate(move |_, position| {
            let action = model.action_at(position);
            if let (Some(window), Some(action)) = (weak_window.upgrade(), action) {
                if on_activate(&window, action) {
                    dialog_for_activate.close();
                }
            }
        });

        dialog.present();
        search.grab_focus();
        let weak_window = self.downgrade();
        let list_for_initial_population = list.clone();
        glib::idle_add_local_once(move || {
            if let Some(window) = weak_window.upgrade() {
                let picker_is_active = window
                    .imp()
                    .conversation_picker_view
                    .borrow()
                    .as_ref()
                    .is_some_and(|view| view.model.list == list_for_initial_population);
                if picker_is_active {
                    window.refresh_open_conversation_picker();
                }
            }
        });
    }

    /// Coalesces a picker rebuild into the next frame flush, and skips it
    /// entirely while no conversation picker is open.
    fn invalidate_conversation_picker(&self) {
        if self.imp().conversation_picker_view.borrow().is_some() {
            self.queue_ui_invalidations(UiInvalidations::PICKER);
        }
    }

    fn refresh_open_conversation_picker(&self) {
        let Some(view) = self.imp().conversation_picker_view.borrow().clone() else {
            return;
        };
        let mut gate = self.imp().conversation_picker_refresh.get();
        let rebuild = gate.request(view.model.list.is_mapped());
        self.imp().conversation_picker_refresh.set(gate);
        if !rebuild {
            return;
        }
        let query = view.search.text();
        let sections = {
            let imp = self.imp();
            let conversations = imp.workspace.conversations.borrow().conversations();
            picker_sections(
                view.include_discovery,
                sidebar::ConversationPickerSource {
                    conversations: &conversations,
                    discovered_channels: &imp.discovered_channels.borrow(),
                    discovered_users: &imp.workspace.user_directory.discovered_users.borrow(),
                    user_names: &imp.workspace.user_directory.user_names.borrow(),
                    current_user_id: imp.current_user_id.borrow().as_deref(),
                    known_user_search_aliases: &imp
                        .workspace
                        .user_directory
                        .user_search_aliases
                        .borrow(),
                    user_full_names: &imp.workspace.user_directory.user_full_names.borrow(),
                    user_statuses: &imp.workspace.user_directory.user_statuses.borrow(),
                    user_avatar_urls: &imp.workspace.user_directory.user_avatar_urls.borrow(),
                    read_states: Some(&imp.workspace.read_states.borrow()),
                    draft_channel_ids: Some(&self.draft_channel_ids()),
                },
                query.as_str(),
            )
        };
        view.model.show(
            query.as_str(),
            conversation_picker_population_entries(&sections),
        );
    }

    fn conversation_picker_entry_widget(&self, entry: &ConversationPickerListEntry) -> gtk::Widget {
        match entry {
            ConversationPickerListEntry::Header(title) => {
                let label = gtk::Label::new(Some(title));
                label.set_xalign(0.0);
                label.set_margin_top(10);
                label.set_margin_bottom(4);
                label.set_margin_start(9);
                label.set_margin_end(9);
                label.add_css_class("caption");
                label.add_css_class("heading");
                label.upcast()
            }
            ConversationPickerListEntry::Item(item) => {
                let widgets = crate::sidebar_widgets::ConversationRowWidgets::new(
                    crate::sidebar_widgets::SidebarRowLayout::switcher(),
                );
                let custom_emojis = std::sync::Arc::clone(&self.imp().custom_emojis.borrow());
                let generation = std::rc::Rc::new(std::cell::Cell::new(1));
                widgets.update(&item.row, &custom_emojis, generation, 1);
                widgets.status_indicator.set_focusable(false);
                widgets.content.upcast()
            }
            ConversationPickerListEntry::Placeholder(text) => self.placeholder_label(text).upcast(),
        }
    }

    fn refresh_current_conversation_title(&self) {
        if self.message_edit_target() == Some(ComposerTarget::Message) {
            self.sync_message_edit_presentation(ComposerTarget::Message, true);
            return;
        }
        let imp = self.imp();
        if self.current_main_view() == MainMessageView::Conversation {
            if let Some(channel_id) = self.visible_channel_id() {
                imp.message_title
                    .set_title(&self.conversation_title(&channel_id));
                self.refresh_conversation_title_status(&channel_id);
            }
        }
        self.sync_message_title_profile_action();
    }

    fn current_message_title_profile_action(&self) -> Option<ConversationProfileAction> {
        let imp = self.imp();
        let conversation = self.visible_channel_id().and_then(|channel_id| {
            imp.workspace
                .conversations
                .borrow()
                .get(&channel_id)
                .cloned()
        });
        message_title_profile_action(
            self.current_main_view(),
            imp.profile_visible.get(),
            self.message_edit_is_active(),
            conversation.as_ref(),
        )
    }

    fn sync_message_title_profile_action(&self) {
        let imp = self.imp();
        let action = self.current_message_title_profile_action();
        let details = action.is_none() && self.message_title_opens_details();
        let interactive = action.is_some() || details;
        imp.message_title_lock
            .set_visible(self.message_title_shows_private_lock());
        imp.message_title_action
            .set_title(imp.message_title.title().as_str());
        imp.message_title_action
            .set_subtitle(imp.message_title.subtitle().as_str());
        let status_description = action.as_ref().and_then(|action| {
            imp.workspace
                .user_directory
                .user_statuses
                .borrow()
                .get(&action.user_id)
                .and_then(|status| {
                    user_status_presentation(
                        status,
                        &imp.custom_emojis.borrow(),
                        current_unix_seconds(),
                    )
                })
                .map(|status| message_title_profile_status_description(&status.accessible_text))
        });
        let label = action
            .map(|_| message_title_profile_label(imp.message_title.title().as_str()))
            .or_else(|| details.then(|| gettext("Conversation details")));
        let tooltip = label
            .as_deref()
            .map(|label| message_title_profile_tooltip(label, status_description.as_deref()));
        imp.message_title_button
            .set_tooltip_text(tooltip.as_deref());
        imp.message_title_button
            .update_property(&[gtk::accessible::Property::Label(
                label.as_deref().unwrap_or_default(),
            )]);
        imp.message_title_button
            .update_property(&[gtk::accessible::Property::Description(
                status_description.as_deref().unwrap_or_default(),
            )]);
        imp.message_title_stack
            .set_visible_child_name(if interactive { "profile" } else { "passive" });
    }

    fn message_title_shows_private_lock(&self) -> bool {
        message_title_shows_private_lock(
            self.current_main_view(),
            self.message_edit_is_active(),
            self.visible_conversation().as_ref(),
        )
    }

    fn message_title_opens_details(&self) -> bool {
        message_title_opens_details(
            self.current_main_view(),
            self.message_edit_is_active(),
            self.visible_conversation().as_ref(),
        )
    }

    fn open_message_title_profile(&self) {
        if let Some(action) = self.current_message_title_profile_action() {
            self.show_profile_dialog(&action.user_id);
        } else if self.message_title_opens_details() {
            self.show_channel_details();
        }
    }

    fn refresh_workspace_title_status(&self) {
        let imp = self.imp();
        let current_user_id = imp.current_user_id.borrow().clone();
        let workspace_name = imp.workspace_name.borrow().clone();
        let title = current_user_header_title(
            current_user_id.as_deref(),
            &imp.workspace.user_directory.user_names.borrow(),
            workspace_name.as_deref(),
        );
        imp.workspace_title_label.set_title(&title);

        let presentation = current_user_id
            .as_deref()
            .and_then(|user_id| {
                imp.workspace
                    .user_directory
                    .user_statuses
                    .borrow()
                    .get(user_id)
                    .cloned()
            })
            .and_then(|status| {
                user_status_presentation(
                    &status,
                    &imp.custom_emojis.borrow(),
                    current_unix_seconds(),
                )
            });
        if let Some(presentation) = presentation {
            imp.workspace_title_label
                .set_subtitle(&presentation.subtitle);
            let tooltip = workspace_name.as_deref().map_or_else(
                || format!("Status: {}", presentation.accessible_text),
                |workspace| {
                    format!(
                        "{}\nStatus: {}",
                        workspace.trim(),
                        presentation.accessible_text
                    )
                },
            );
            imp.workspace_title_label.set_tooltip_text(Some(&tooltip));
            imp.workspace_title_label
                .update_property(&[gtk::accessible::Property::Description(&tooltip)]);
        } else {
            imp.workspace_title_label.set_subtitle("");
            let workspace_name = workspace_name
                .as_deref()
                .map(str::trim)
                .filter(|workspace| !workspace.is_empty());
            imp.workspace_title_label.set_tooltip_text(workspace_name);
            imp.workspace_title_label
                .update_property(&[gtk::accessible::Property::Description(
                    workspace_name.unwrap_or_default(),
                )]);
        }
    }

    fn refresh_conversation_title_status(&self, channel_id: &str) {
        if self.message_edit_is_active() {
            return;
        }
        let imp = self.imp();
        let status = imp
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .filter(|conversation| conversation.is_im.unwrap_or(false))
            .and_then(|conversation| conversation.user.as_deref().map(str::to_string))
            .and_then(|user_id| {
                imp.workspace
                    .user_directory
                    .user_statuses
                    .borrow()
                    .get(&user_id)
                    .cloned()
            })
            .and_then(|status| {
                user_status_presentation(
                    &status,
                    &imp.custom_emojis.borrow(),
                    current_unix_seconds(),
                )
            });
        if let Some(status) = status {
            imp.message_title.set_subtitle(&status.subtitle);
            imp.message_title
                .set_tooltip_text(Some(&status.accessible_text));
            imp.message_title
                .update_property(&[gtk::accessible::Property::Description(&format!(
                    "Status: {}",
                    status.accessible_text
                ))]);
        } else {
            imp.message_title.set_subtitle("");
            imp.message_title.set_tooltip_text(None);
            imp.message_title
                .update_property(&[gtk::accessible::Property::Description("")]);
        }
    }

    /// Handles a user (or programmatic) change of the navigation toggle group.
    /// Programmatic syncs from `sync_workspace_chrome` already match the
    /// authoritative view, so comparing against it breaks the feedback loop.
    fn navigation_toggle_changed(&self, group: &adw::ToggleGroup) {
        let current = {
            let view = self.imp().workspace.view.borrow();
            navigation_selection(view.sidebar_mode(), view.main_view())
        };
        let requested = group
            .active_name()
            .and_then(|name| WorkspaceNavigationSelection::from_toggle_name(&name));
        if requested == current {
            return;
        }
        match requested {
            Some(WorkspaceNavigationSelection::Messages) => self.show_messages(),
            Some(WorkspaceNavigationSelection::Activity) => self.show_activity(),
            Some(WorkspaceNavigationSelection::Threads) => self.show_threads(),
            Some(WorkspaceNavigationSelection::Files) => self.show_files(),
            Some(WorkspaceNavigationSelection::Saved) => self.show_later(),
            None => {}
        }
        // A refused switch (for example unsaved drafts) must not leave the
        // toggle group out of step with the visible view.
        self.sync_workspace_chrome();
    }

    fn sync_workspace_chrome(&self) {
        let imp = self.imp();
        self.sync_back_button();
        let (main_view, sidebar_mode) = {
            let view = imp.workspace.view.borrow();
            (view.main_view(), view.sidebar_mode())
        };
        let selection = navigation_selection(sidebar_mode, main_view);
        imp.sidebar_stack
            .set_visible_child_name(if sidebar_mode == SidebarMode::Activity {
                "activity"
            } else {
                "conversations"
            });
        imp.navigation_toggle_group
            .set_active_name(selection.map(WorkspaceNavigationSelection::toggle_name));
        imp.message_composer
            .set_visible(workspace_composer_visible(main_view));
        if main_view != MainMessageView::Conversation {
            // Other main views render on the messages page.
            self.select_canvas_tab(CanvasTabSelection::Messages, false);
            imp.message_title.set_subtitle("");
            imp.message_title.set_tooltip_text(None);
            imp.message_title
                .update_property(&[gtk::accessible::Property::Description("")]);
        }
        self.sync_message_title_profile_action();
        self.update_huddle_surface();
    }

    fn sync_attention_preferences(&self) {
        let Some(settings) = self.imp().settings.borrow().as_ref().cloned() else {
            return;
        };
        let preferences = attention_settings::load(&settings);
        self.flush_pending_message_notifications();
        self.send_command(RuntimeCommand::UpdateAttentionPreferences(preferences));
    }

    fn select_conversation(&self, channel_id: &str, title: &str) {
        let _ = self.select_conversation_target(channel_id, title, None);
    }

    fn select_conversation_target(
        &self,
        channel_id: &str,
        title: &str,
        explicit_message_ts: Option<&str>,
    ) -> bool {
        if !self.flush_current_drafts() {
            return false;
        }
        self.record_navigation(&MainNavigationTarget::Conversation(channel_id.to_string()));
        crate::debug::log(
            "ui",
            &format!("select_conversation channel_id={channel_id} title={title}"),
        );
        let imp = self.imp();
        imp.read_hold.borrow_mut().select(channel_id);
        self.withdraw_conversation_notification(channel_id);
        let current_messages = imp
            .workspace
            .view
            .borrow()
            .channel_messages_shared(channel_id);
        let open_intent = ConversationOpenIntent::choose(explicit_message_ts);
        imp.conversation_opening
            .borrow_mut()
            .begin(channel_id, open_intent);
        let outcome = imp
            .workspace
            .view
            .borrow_mut()
            .select_conversation(channel_id);
        imp.message_title.set_title(title);
        self.refresh_conversation_title_status(channel_id);
        self.sync_message_title_profile_action();
        self.restore_channel_draft(channel_id);
        self.set_composer_canonical_text(ComposerTarget::Thread, "");
        self.close_thread_pane();
        self.reset_canvas_tab();
        imp.workspace_split.set_show_content(true);
        // Deferred so the timeline paints first; the row highlight is derived
        // from workspace state at flush time and the composer focus below is
        // unaffected by the sidebar store.
        self.queue_sidebar_render_after_view_change();

        match outcome.decision {
            ConversationSelectionDecision::RenderCurrent
            | ConversationSelectionDecision::RenderCached
            | ConversationSelectionDecision::RenderCachedAndRefresh => {
                self.populate_history_with_scroll(
                    channel_id,
                    current_messages,
                    timeline_scroll_behavior(
                        outcome
                            .scroll
                            .unwrap_or(WorkspaceScrollBehavior::StickToBottom),
                    ),
                );
                if outcome.decision.requests_history() {
                    self.send_command(RuntimeCommand::LoadHistory {
                        channel_id: channel_id.to_string(),
                    });
                }
            }
            ConversationSelectionDecision::RequestFresh => {
                self.show_message_text_placeholder(
                    &gettext("Messages"),
                    &gettext("Loading messages"),
                );
                self.send_command(RuntimeCommand::LoadHistory {
                    channel_id: channel_id.to_string(),
                });
            }
            ConversationSelectionDecision::AwaitFresh => {
                self.show_message_text_placeholder(
                    &gettext("Messages"),
                    &gettext("Loading messages"),
                );
            }
        }
        self.imp().pending_last_conversation.borrow_mut().take();
        self.save_selected_conversation();
        imp.message_entry.grab_focus();
        true
    }

    fn populate_history(&self, channel_id: &str, messages: SharedMessages) {
        self.populate_history_with_scroll(
            channel_id,
            messages,
            TimelineScrollBehavior::StickToBottom,
        );
    }

    fn populate_history_with_scroll(
        &self,
        channel_id: &str,
        messages: SharedMessages,
        scroll_behavior: TimelineScrollBehavior,
    ) {
        let imp = self.imp();
        if self.message_edit_target() == Some(ComposerTarget::Message) {
            self.sync_message_edit_presentation(ComposerTarget::Message, true);
        } else {
            imp.message_title
                .set_title(&self.conversation_title(channel_id));
        }
        self.request_image_assets(messages.iter());
        let mut context = self.message_html_context(None);
        self.prune_message_control_handles(TimelineSurfaceId::Main, channel_id, &messages);
        context.timeline_scroll = scroll_behavior;
        context.unread_separator_ts = earliest_unread_ts(context.last_read.as_deref(), &messages);
        let active_open_generation = imp
            .conversation_opening
            .borrow()
            .active_generation_for(channel_id);
        let opening_generation = imp
            .conversation_opening
            .borrow()
            .positioning_generation_for(channel_id);
        let opening_position = {
            let mut opening = imp.conversation_opening.borrow_mut();
            opening_generation
                .and_then(|generation| opening.resolve_position(generation, channel_id, &messages))
        };
        if opening_position.is_none()
            && imp
                .conversation_opening
                .borrow()
                .active_waits_for_explicit_target(channel_id)
        {
            self.show_message_text_placeholder(
                &gettext("Messages"),
                &gettext("Loading message context"),
            );
            return;
        }
        let explicit_focus_ts = imp
            .workspace
            .view
            .borrow_mut()
            .take_channel_focus_for_render(channel_id, &messages);
        let opening_focus_ts = match opening_position {
            Some(ConversationOpenPosition::Latest) => {
                context.timeline_scroll = TimelineScrollBehavior::Bottom;
                None
            }
            Some(ConversationOpenPosition::Message(message_ts)) => {
                context.timeline_scroll = TimelineScrollBehavior::Preserve;
                Some(message_ts)
            }
            None => None,
        };
        let focus_message_ts = opening_focus_ts.or(explicit_focus_ts);
        crate::debug::log(
            "ui",
            &format!(
                "populate_history channel_id={channel_id} messages={} image_assets={} pending_images={} failed_images={}",
                messages.len(),
                context.image_assets.len(),
                imp.pending_image_assets.borrow().len(),
                context.failed_image_urls.len()
            ),
        );
        let render_action = active_open_generation.and_then(|generation| {
            imp.conversation_opening
                .borrow_mut()
                .note_render_requested(generation)
        });
        if render_action != Some(ConversationOpenRenderAction::HoldReconciliation) {
            if let Some(native_timeline) = imp.native_timeline_view.borrow().as_ref() {
                native_timeline.set_read_mark_target(channel_id, None);
                native_timeline.set_messages(&messages, &context, focus_message_ts.as_deref());
            }
            // The native timeline renders synchronously, so once this snapshot has been
            // applied the position is already settled: commit it so any snapshot held back
            // by a concurrent HoldReconciliation gets reconciled against current state.
            if let Some(generation) = active_open_generation {
                let weak_window = self.downgrade();
                glib::idle_add_local_once(move || {
                    let Some(window) = weak_window.upgrade() else {
                        return;
                    };
                    let reconcile = {
                        let mut opening = window.imp().conversation_opening.borrow_mut();
                        opening.commit_position(generation)
                            && opening.take_pending_reconciliation(generation)
                    };
                    if reconcile {
                        window.reconcile_current_conversation_snapshot();
                    }
                });
            }
        }
        self.show_timeline_surface();
        drop(messages);
        self.queue_history_asset_followups(channel_id);
    }

    fn reconcile_current_conversation_snapshot(&self) {
        let projection = {
            let view = self.imp().workspace.view.borrow();
            if view.main_view() != MainMessageView::Conversation {
                None
            } else {
                view.last_channel_id().map(|channel_id| {
                    (
                        channel_id.to_string(),
                        view.channel_messages_shared(channel_id),
                    )
                })
            }
        };
        let Some((channel_id, messages)) = projection else {
            return;
        };
        if !messages.is_empty() {
            self.populate_history_with_scroll(
                &channel_id,
                messages,
                TimelineScrollBehavior::Preserve,
            );
        }
    }

    /// Requests names and images for the rendered channel once idle. The
    /// list is read then, not captured: a held handle would make the next
    /// realtime change copy the whole shared list.
    fn queue_history_asset_followups(&self, channel_id: &str) {
        let weak_window = self.downgrade();
        let channel_id = channel_id.to_string();
        glib::idle_add_local_once(move || {
            if let Some(window) = weak_window.upgrade() {
                if window.visible_channel_id().as_deref() == Some(channel_id.as_str()) {
                    let messages = window
                        .imp()
                        .workspace
                        .view
                        .borrow()
                        .channel_messages_shared(&channel_id);
                    window.request_user_names(&messages);
                    window.request_image_assets(messages.iter());
                }
            }
        });
    }

    fn populate_thread(
        &self,
        channel_id: &str,
        ts: &str,
        messages: SharedMessages,
        scroll_behavior: TimelineScrollBehavior,
    ) {
        let imp = self.imp();
        self.request_image_assets(messages.iter());
        let mut context = self.message_html_context(Some(ts));
        self.prune_message_control_handles(TimelineSurfaceId::Thread, channel_id, &messages);
        context.timeline_scroll = scroll_behavior;
        let thread_last_read = imp
            .workspace
            .threads
            .borrow()
            .get(channel_id, ts)
            .and_then(|record| record.last_read.clone());
        context.unread_separator_ts = earliest_unread_ts(thread_last_read.as_deref(), &messages);
        let focus_message_ts = imp
            .workspace
            .view
            .borrow_mut()
            .take_thread_focus_for_render(channel_id, ts, &messages);

        {
            let thread_native_timeline = self.thread_pane().ensure_native_timeline();
            let window_weak = self.downgrade();
            thread_native_timeline.set_on_action(move |action| {
                use crate::timeline_message_widget::TimelineAction;
                let Some(window) = window_weak.upgrade() else {
                    return;
                };
                match action {
                    // Replies are edited in the thread's own composer.
                    TimelineAction::EditMessage(ts) => {
                        window.edit_message_from_menu(ComposerTarget::Thread, &ts);
                    }
                    action => window.handle_timeline_action(action),
                }
            });
            thread_native_timeline.set_window_active(self.is_active());
            thread_native_timeline.set_read_mark_target(channel_id, Some(ts));
            thread_native_timeline.set_messages(&messages, &context, focus_message_ts.as_deref());
            self.thread_pane().ensure_open();
            record_test_timeline_lifecycle(self);
        }
    }

    /// Followed thread roots in server order, or the cached ones before the
    /// first page arrives.
    fn followed_thread_roots(&self) -> Vec<(String, SlackMessage)> {
        let view = self.imp().workspace.view.borrow();
        self.imp()
            .workspace
            .threads
            .borrow()
            .followed_roots(view.followed_thread_keys())
    }

    fn populate_threads(&self) {
        let observed = self.followed_thread_roots();
        let roots = observed
            .iter()
            .map(|(_, message)| std::sync::Arc::new(message.clone()))
            .collect::<Vec<_>>();
        self.request_user_names(&roots);
        self.request_image_assets(roots.iter());
        let states = {
            let catalog = self.imp().workspace.threads.borrow();
            observed
                .iter()
                .map(|(channel_id, root)| {
                    let state = catalog
                        .get(channel_id, &root.ts)
                        .map(|record| {
                            let mut participant_ids = record
                                .participant_user_ids
                                .iter()
                                .cloned()
                                .collect::<Vec<_>>();
                            participant_ids.sort();
                            crate::secondary_views::ThreadState {
                                has_unread: record.has_unread_replies(),
                                unread_count: record.unread_reply_count(),
                                participant_ids,
                            }
                        })
                        .unwrap_or_default();
                    ((channel_id.clone(), root.ts.clone()), state)
                })
                .collect::<HashMap<_, _>>()
        };
        self.request_user_ids(
            states
                .values()
                .flat_map(|state| state.participant_ids.iter().cloned())
                .chain(
                    roots
                        .iter()
                        .flat_map(|root| root.reply_users.iter().flatten().cloned()),
                )
                .collect(),
        );
        if observed.is_empty()
            && self
                .imp()
                .workspace
                .view
                .borrow()
                .followed_threads_loading()
        {
            self.show_secondary_loading(
                crate::secondary_views::SecondaryKind::Threads,
                &gettext("Loading threads"),
            );
            return;
        }
        let context = self.message_html_context(None);
        let rows = crate::secondary_views::thread_rows(
            observed,
            &|channel_id, ts| {
                states
                    .get(&(channel_id.to_string(), ts.to_string()))
                    .cloned()
                    .unwrap_or_default()
            },
            &|channel_id| self.conversation_title(channel_id),
            &context,
        );
        self.show_secondary_rows(
            crate::secondary_views::SecondaryKind::Threads,
            rows.into_iter()
                .map(crate::secondary_views::SecondaryRow::Thread)
                .collect(),
            &context,
        );
    }

    fn populate_search_results(&self, results: Vec<SearchMatch>) {
        let kind = crate::secondary_views::SecondaryKind::Search;
        if self.imp().workspace.view.borrow().search_loading() {
            self.show_secondary_loading(kind, &gettext("Searching"));
            return;
        }
        self.request_user_ids(
            results
                .iter()
                .filter_map(|result| result.user.clone())
                .collect(),
        );
        let context = self.message_html_context(None);
        let query = self.imp().search_query.borrow().clone();
        let rows = crate::secondary_views::search_rows(
            &results,
            &query,
            &|channel_id| self.known_conversation_title(channel_id),
            &context,
        );
        self.show_secondary_rows(
            kind,
            rows.into_iter()
                .map(crate::secondary_views::SecondaryRow::Search)
                .collect(),
            &context,
        );
    }

    fn populate_files(&self, files: Vec<SlackFile>) {
        let kind = crate::secondary_views::SecondaryKind::Files;
        self.queue_sidebar_render();
        if self.imp().workspace.view.borrow().files_loading() {
            self.show_secondary_loading(kind, &gettext("Loading files"));
            return;
        }
        self.request_user_ids(files.iter().filter_map(|file| file.user.clone()).collect());
        self.send_image_asset_requests(files.iter().filter_map(image_asset_request).collect());
        let context = self.message_html_context(None);
        let rows = crate::secondary_views::file_rows(
            &files,
            &|channel_id| self.conversation_title(channel_id),
            &context,
        );
        self.show_secondary_rows(
            kind,
            rows.into_iter()
                .map(crate::secondary_views::SecondaryRow::File)
                .collect(),
            &context,
        );
    }

    fn populate_saved_items(&self, items: Vec<SavedItem>) {
        let kind = crate::secondary_views::SecondaryKind::Saved;
        if self.imp().workspace.view.borrow().saved_loading() {
            self.show_secondary_loading(kind, &gettext("Loading saved items"));
            return;
        }
        let saved_messages = items
            .iter()
            .filter_map(|item| {
                item.message
                    .as_ref()
                    .map(|m| std::sync::Arc::new(m.clone()))
            })
            .collect::<Vec<_>>();
        self.request_user_names(&saved_messages);
        self.request_image_assets(saved_messages.iter());
        let context = self.message_html_context(None);
        let rows = crate::secondary_views::saved_rows(&items, &|channel_id| {
            self.conversation_title(channel_id)
        });
        self.show_secondary_rows(
            kind,
            rows.into_iter()
                .map(crate::secondary_views::SecondaryRow::Saved)
                .collect(),
            &context,
        );
    }

    /// Routes an action raised in the Threads, Search, Files or Later view.
    fn handle_secondary_action(&self, action: crate::secondary_views::SecondaryAction) {
        use crate::secondary_views::SecondaryAction;
        match action {
            SecondaryAction::OpenThread {
                channel_id,
                thread_ts,
            } => self.open_thread_in_conversation(&channel_id, &thread_ts),
            SecondaryAction::LoadMoreThreads => {
                let cursor = self
                    .imp()
                    .workspace
                    .view
                    .borrow()
                    .followed_threads_cursor()
                    .map(ToString::to_string);
                if cursor.is_some() {
                    self.load_followed_threads(cursor);
                }
            }
            SecondaryAction::OpenMessage(location) => self.open_message_context(location),
            SecondaryAction::OpenExternal(url) => self.open_link(&url),
            SecondaryAction::OpenMedia { url, name, video } => {
                self.open_media_viewer(MediaGalleryItem {
                    url,
                    name,
                    kind: if video {
                        MediaKind::Video
                    } else {
                        MediaKind::Image
                    },
                });
            }
            SecondaryAction::RemoveSaved {
                channel_id,
                ts,
                thread_ts,
            } => {
                if self.send_command(RuntimeCommand::SetSaved {
                    channel_id,
                    ts,
                    add: false,
                    thread_ts,
                }) {
                    self.set_status(&gettext("Removing saved message"));
                }
            }
            SecondaryAction::Author(action) => self.handle_timeline_action(action),
        }
    }

    /// Opens a message in its conversation (and thread), loading the
    /// surrounding history when it is not cached.
    /// Lands the channel timeline on the thread root, then opens the thread.
    fn open_thread_in_conversation(&self, channel_id: &str, thread_ts: &str) {
        let Some(root) = crate::models::SearchMessageLocation::new(channel_id, thread_ts, None)
        else {
            return;
        };
        self.open_message_context(root);
        if self.visible_channel_id().as_deref() == Some(channel_id) {
            self.open_thread(channel_id, thread_ts);
        }
    }

    fn open_message_context(&self, location: crate::models::SearchMessageLocation) {
        let channel_id = location.channel_id().to_string();
        // Replies are not part of the channel timeline: land it on the thread
        // root and focus the reply itself in the thread pane.
        let channel_target = location
            .thread_ts()
            .unwrap_or(location.message_ts())
            .to_string();
        let title = self.conversation_title(&channel_id);
        if !self.select_conversation_target(&channel_id, &title, Some(&channel_target)) {
            return;
        }
        let mut contexts = Vec::with_capacity(2);
        if let Some(thread_ts) = location.thread_ts() {
            self.open_thread(&channel_id, thread_ts);
            contexts.extend(crate::models::SearchMessageLocation::new(
                &channel_id,
                thread_ts,
                None,
            ));
        }
        contexts.push(location);
        let mut loading = false;
        for context in contexts {
            if self
                .imp()
                .workspace
                .view
                .borrow_mut()
                .focus_message(&context)
            {
                loading |= self.send_command(RuntimeCommand::LoadMessageContext(context));
            }
        }
        if loading {
            self.set_status(&gettext("Loading message context"));
        }
    }

    /// The loaded context did not contain the target message (deleted, or
    /// beyond the pages fetched): stop waiting for it and show the latest
    /// messages instead of a permanent loading placeholder.
    fn recover_missing_message_context(&self, location: &crate::models::SearchMessageLocation) {
        let channel_id = location.channel_id();
        if let Some(thread_ts) = location.thread_ts() {
            let messages = {
                let view = self.imp().workspace.view.borrow();
                (view.selected_thread_target() == Some((channel_id, thread_ts)))
                    .then(|| view.current_thread_messages_shared())
            };
            if let Some(messages) = messages {
                self.populate_thread(
                    channel_id,
                    thread_ts,
                    messages,
                    TimelineScrollBehavior::Preserve,
                );
            }
        } else if self
            .imp()
            .conversation_opening
            .borrow()
            .active_waits_for_explicit_target(channel_id)
        {
            self.imp()
                .conversation_opening
                .borrow_mut()
                .begin(channel_id, ConversationOpenIntent::Latest);
            if self.visible_channel_id().as_deref() == Some(channel_id) {
                self.rerender_current_main_messages();
            }
        }
        self.set_status(&gettext("Message not found, showing the latest messages"));
    }

    fn handle_huddle_event(&self, event: HuddleEvent) {
        match event {
            HuddleEvent::Snapshot(snapshot) => {
                let previous_phase = self.imp().huddle_snapshot.borrow().phase;
                self.request_user_ids(
                    snapshot
                        .participants
                        .iter()
                        .map(|participant| participant.user_id.clone())
                        .collect(),
                );
                *self.imp().huddle_snapshot.borrow_mut() = (*snapshot).clone();

                if snapshot.phase != HuddlePhase::Preflight {
                    if let Some(preflight) = self.imp().huddle_preflight_dialog.borrow_mut().take()
                    {
                        preflight.dialog.force_close();
                    }
                }
                self.sync_huddle_notification(&snapshot);
                self.update_huddle_surface();
                self.queue_ui_invalidations(UiInvalidations::SIDEBAR);

                if snapshot.phase == HuddlePhase::Preflight
                    && previous_phase != HuddlePhase::Preflight
                {
                    self.show_huddle_preflight();
                } else if snapshot.phase == HuddlePhase::Preflight {
                    self.refresh_huddle_preflight_devices();
                }
            }
            HuddleEvent::DevicesAvailable(devices) => {
                *self.imp().huddle_devices.borrow_mut() = devices;
                self.refresh_huddle_preflight_devices();
            }
            HuddleEvent::OpenExternalRequested(huddle) => match external_huddle_url(&huddle) {
                Ok(uri) => {
                    self.open_external_link(&uri);
                    self.set_status(&gettext("Opened huddle in Slack"));
                }
                Err(_) => self.set_status(&gettext("Slack returned an invalid huddle link.")),
            },
        }
    }

    fn update_huddle_surface(&self) {
        let imp = self.imp();
        let snapshot = imp.huddle_snapshot.borrow().clone();
        let presentation = present_huddle(&snapshot, self.visible_channel_id().as_deref());
        imp.huddle_revealer.set_reveal_child(presentation.visible);
        if !presentation.visible {
            record_test_huddle_surface(imp);
            return;
        }

        imp.huddle_title_label
            .set_label(&gettext(presentation.title));
        imp.huddle_detail_label
            .set_label(&self.huddle_detail(&snapshot));
        imp.huddle_primary_button
            .set_visible(presentation.primary_label.is_some());
        if let Some(label) = presentation.primary_label {
            imp.huddle_primary_button.set_label(&gettext(label));
        }
        imp.huddle_external_button
            .set_visible(presentation.show_external);
        imp.huddle_controls_box
            .set_visible(presentation.show_controls);
        imp.huddle_mute_button
            .set_sensitive(presentation.controls_sensitive);
        imp.huddle_camera_button
            .set_sensitive(presentation.controls_sensitive);
        imp.huddle_share_button.set_sensitive(
            presentation.controls_sensitive && !presentation.screen_share_requesting,
        );
        imp.huddle_leave_button.set_visible(presentation.show_leave);
        imp.huddle_dismiss_button
            .set_visible(presentation.show_dismiss);

        let (mute_icon, mute_label) = if presentation.microphone_muted {
            ("microphone-disabled-symbolic", gettext("Unmute microphone"))
        } else {
            (
                "microphone-sensitivity-high-symbolic",
                gettext("Mute microphone"),
            )
        };
        set_huddle_button_state(&imp.huddle_mute_button, mute_icon, &mute_label);

        let (camera_icon, camera_label) = if presentation.camera_enabled {
            ("camera-video-symbolic", gettext("Turn camera off"))
        } else {
            ("camera-video-symbolic", gettext("Turn camera on"))
        };
        set_huddle_button_state(&imp.huddle_camera_button, camera_icon, &camera_label);

        let (share_icon, share_label) = if presentation.screen_share_requesting {
            (
                "video-display-symbolic",
                gettext("Waiting for screen sharing permission"),
            )
        } else if presentation.screen_share_active {
            ("video-display-symbolic", gettext("Stop sharing screen"))
        } else {
            ("video-display-symbolic", gettext("Share screen"))
        };
        set_huddle_button_state(&imp.huddle_share_button, share_icon, &share_label);
        record_test_huddle_surface(imp);
    }

    fn huddle_detail(&self, snapshot: &HuddleSnapshot) -> String {
        if let Some(failure) = snapshot.failure.as_ref() {
            return gettext(&failure.message);
        }
        if let Some(failure) = snapshot.screen_share_failure.as_ref() {
            return gettext(&failure.message);
        }

        let names = self.imp().workspace.user_directory.user_names.borrow();
        let mut participant_names = snapshot
            .participants
            .iter()
            .filter_map(|participant| names.get(&participant.user_id).cloned())
            .collect::<Vec<_>>();
        participant_names.sort();
        participant_names.dedup();
        let participant_text = if participant_names.is_empty() {
            match snapshot.participants.len() {
                0 => gettext("No participant details"),
                1 => gettext("1 participant"),
                count => format!("{count} {}", gettext("participants")),
            }
        } else {
            participant_names
                .into_iter()
                .take(3)
                .collect::<Vec<_>>()
                .join(", ")
        };

        let mut indicators = Vec::new();
        if snapshot.phase == HuddlePhase::Connected {
            indicators.push(if snapshot.controls.microphone_muted {
                gettext("mic muted")
            } else {
                gettext("mic on")
            });
            indicators.push(if snapshot.controls.camera_enabled {
                gettext("camera on")
            } else {
                gettext("camera off")
            });
            if snapshot.screen_share_state == HuddleScreenShareState::Active {
                indicators.push(gettext("sharing screen"));
            }
        }
        if indicators.is_empty() {
            participant_text
        } else {
            format!("{participant_text} · {}", indicators.join(" · "))
        }
    }

    fn activate_huddle_primary_action(&self) {
        let snapshot = self.imp().huddle_snapshot.borrow().clone();
        let presentation = present_huddle(&snapshot, self.visible_channel_id().as_deref());
        let Some(call_id) = snapshot.call_id().map(str::to_string) else {
            return;
        };
        let command = match presentation.primary_action {
            HuddlePrimaryAction::None => return,
            HuddlePrimaryAction::OpenPreflight => HuddleCommand::OpenPreflight { call_id },
            HuddlePrimaryAction::Join => HuddleCommand::Join { call_id },
            HuddlePrimaryAction::OpenExternal => HuddleCommand::OpenExternally { call_id },
        };
        self.send_command(RuntimeCommand::Huddle(command));
    }

    fn open_active_huddle_externally(&self) {
        let Some(call_id) = self
            .imp()
            .huddle_snapshot
            .borrow()
            .call_id()
            .map(str::to_string)
        else {
            return;
        };
        self.send_command(RuntimeCommand::Huddle(HuddleCommand::OpenExternally {
            call_id,
        }));
    }

    fn toggle_huddle_mute(&self) {
        let muted = self
            .imp()
            .huddle_snapshot
            .borrow()
            .controls
            .microphone_muted;
        self.send_command(RuntimeCommand::Huddle(HuddleCommand::SetMuted(!muted)));
    }

    fn toggle_huddle_camera(&self) {
        let enabled = self.imp().huddle_snapshot.borrow().controls.camera_enabled;
        self.send_command(RuntimeCommand::Huddle(HuddleCommand::SetCameraEnabled(
            !enabled,
        )));
    }

    fn toggle_huddle_screen_share(&self) {
        let enabled = self
            .imp()
            .huddle_snapshot
            .borrow()
            .controls
            .screen_share_enabled;
        self.send_command(RuntimeCommand::Huddle(
            HuddleCommand::SetScreenShareEnabled(!enabled),
        ));
    }

    fn dismiss_huddle(&self) {
        self.send_command(RuntimeCommand::Huddle(HuddleCommand::Dismiss));
    }

    fn show_huddle_preflight(&self) {
        if self.imp().huddle_preflight_dialog.borrow().is_some() {
            return;
        }
        let snapshot = self.imp().huddle_snapshot.borrow().clone();
        if snapshot.phase != HuddlePhase::Preflight || snapshot.huddle.is_none() {
            return;
        }

        let microphone = self.huddle_device_picker(HuddleDeviceKind::Microphone);
        let speaker = self.huddle_device_picker(HuddleDeviceKind::Speaker);
        let camera = self.huddle_device_picker(HuddleDeviceKind::Camera);
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 9);
        choices.append(&huddle_device_row(
            &gettext("Microphone"),
            &microphone.dropdown,
        ));
        choices.append(&huddle_device_row(&gettext("Speaker"), &speaker.dropdown));
        choices.append(&huddle_device_row(&gettext("Camera"), &camera.dropdown));
        let privacy = gtk::Label::new(Some(&gettext(
            "Camera and screen sharing stay off until you turn them on.",
        )));
        privacy.set_wrap(true);
        privacy.set_xalign(0.0);
        privacy.add_css_class("caption");
        privacy.add_css_class("dim-label");
        choices.append(&privacy);

        let primary_label = if snapshot.native_join_available {
            gettext("Join")
        } else {
            gettext("Open in Slack")
        };
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Join Slack huddle"))
            .body(if snapshot.native_join_available {
                gettext("Choose devices before joining. Capture starts only after you join.")
            } else {
                gettext(
                    "Native joining is unavailable for this Slack session. Review the devices, then continue in Slack.",
                )
            })
            .extra_child(&choices)
            .default_response("primary")
            .close_response("cancel")
            .build();
        dialog.add_response("cancel", &gettext("Cancel"));
        dialog.add_response("primary", &primary_label);
        dialog.set_response_appearance("primary", adw::ResponseAppearance::Suggested);

        let weak_window = self.downgrade();
        dialog.connect_response(None, move |_, response| {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            window.imp().huddle_preflight_dialog.borrow_mut().take();
            if response == "primary" {
                window.activate_huddle_primary_action();
            } else if window.imp().huddle_snapshot.borrow().phase == HuddlePhase::Preflight {
                window.dismiss_huddle();
            }
        });

        self.imp()
            .huddle_preflight_dialog
            .borrow_mut()
            .replace(HuddlePreflightDialog {
                dialog: dialog.clone(),
                microphone,
                speaker,
                camera,
            });
        self.refresh_huddle_preflight_devices();
        dialog.present(Some(self));
    }

    fn huddle_device_picker(&self, kind: HuddleDeviceKind) -> HuddleDevicePicker {
        let dropdown = gtk::DropDown::from_strings(&[&gettext("System default")]);
        dropdown.set_hexpand(true);
        dropdown.set_enable_search(true);
        let ids = Rc::new(RefCell::new(Vec::<String>::new()));
        let updating = Rc::new(Cell::new(false));
        let weak_window = self.downgrade();
        let ids_for_selection = Rc::clone(&ids);
        let updating_for_selection = Rc::clone(&updating);
        dropdown.connect_selected_notify(move |dropdown| {
            if updating_for_selection.get() {
                return;
            }
            let Some(id) = ids_for_selection
                .borrow()
                .get(dropdown.selected() as usize)
                .cloned()
            else {
                return;
            };
            if let Some(window) = weak_window.upgrade() {
                window.send_command(RuntimeCommand::Huddle(HuddleCommand::SelectDevice {
                    kind,
                    id,
                }));
            }
        });
        HuddleDevicePicker {
            dropdown,
            ids,
            updating,
        }
    }

    fn refresh_huddle_preflight_devices(&self) {
        let Some(preflight) = self.imp().huddle_preflight_dialog.borrow().clone() else {
            return;
        };
        let devices = self.imp().huddle_devices.borrow().clone();
        let selection = self.imp().huddle_snapshot.borrow().devices.clone();
        for (picker, kind) in [
            (&preflight.microphone, HuddleDeviceKind::Microphone),
            (&preflight.speaker, HuddleDeviceKind::Speaker),
            (&preflight.camera, HuddleDeviceKind::Camera),
        ] {
            update_huddle_device_picker(picker, kind, &devices, selection.selected(kind));
        }
    }

    fn sync_huddle_notification(&self, snapshot: &HuddleSnapshot) {
        if snapshot.phase == HuddlePhase::Discovered {
            let Some(huddle) = snapshot.huddle.as_ref() else {
                return;
            };
            if self.imp().notified_huddle_call_id.borrow().as_deref()
                == Some(huddle.call_id.as_str())
            {
                return;
            }
            self.withdraw_huddle_notification();
            let Some(workspace_id) = self.imp().workspace_id.borrow().clone() else {
                return;
            };
            let Some(application) = self
                .application()
                .and_then(|application| application.downcast::<crate::ConduitApplication>().ok())
            else {
                return;
            };
            application.send_huddle_notification(
                &workspace_id,
                &huddle.channel_id,
                &huddle.call_id,
            );
            self.imp()
                .notified_huddle_call_id
                .borrow_mut()
                .replace(huddle.call_id.clone());
        } else if matches!(
            snapshot.phase,
            HuddlePhase::Idle
                | HuddlePhase::Preflight
                | HuddlePhase::Joining
                | HuddlePhase::Connected
                | HuddlePhase::ExternallyHandedOff
        ) {
            self.withdraw_huddle_notification();
        }
    }

    fn withdraw_huddle_notification(&self) {
        let Some(call_id) = self.imp().notified_huddle_call_id.borrow_mut().take() else {
            return;
        };
        let Some(workspace_id) = self.imp().workspace_id.borrow().clone() else {
            return;
        };
        let Some(application) = self
            .application()
            .and_then(|application| application.downcast::<crate::ConduitApplication>().ok())
        else {
            return;
        };
        application.withdraw_huddle_notification(&workspace_id, &call_id);
    }

    fn handle_attention_notification_candidate(
        &self,
        channel_id: &str,
        message: &SlackMessage,
        decision: &AttentionDecision,
    ) {
        let remains_relevant = self
            .imp()
            .settings
            .borrow()
            .as_ref()
            .map(attention_settings::load)
            .is_some_and(|preferences| {
                decision.remains_notification_relevant(&message.visible_text(), &preferences)
            });
        if !remains_relevant {
            return;
        }
        let muted = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .is_some_and(SlackConversation::is_muted_conversation);
        if attention_notification_should_deliver(
            self.is_active(),
            self.visible_channel_id().as_deref(),
            channel_id,
            muted,
        ) {
            self.send_or_defer_message_notification(channel_id, message, decision);
        }
    }

    fn send_or_defer_message_notification(
        &self,
        channel_id: &str,
        message: &SlackMessage,
        decision: &AttentionDecision,
    ) {
        let conversation = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .cloned();
        let content = message_notification_conversation(
            conversation.as_ref(),
            &self.imp().workspace.user_directory.user_names.borrow(),
            &self.imp().workspace.user_directory.user_full_names.borrow(),
            self.imp().current_user_id.borrow().as_deref(),
        )
        .and_then(|(title, channel_notification)| {
            message_notification_content(
                &title,
                channel_notification,
                message,
                &self.imp().workspace.user_directory.user_names.borrow(),
                &self.imp().workspace.user_directory.user_full_names.borrow(),
            )
        });
        if let Some((title, body)) = content {
            self.send_notification(channel_id, &title, &body, message.thread_root_ts());
            return;
        }

        let key = (channel_id.to_string(), message.ts.clone());
        let mut pending = self.imp().pending_message_notifications.borrow_mut();
        if !pending.contains_key(&key) && pending.len() >= MAX_PENDING_MESSAGE_NOTIFICATIONS {
            if let Some(oldest) = pending
                .iter()
                .min_by(|(_, left), (_, right)| left.message.ts.cmp(&right.message.ts))
                .map(|(key, _)| key.clone())
            {
                pending.remove(&oldest);
            }
        }
        pending.insert(
            key,
            PendingMessageNotification {
                channel_id: channel_id.to_string(),
                message: message.clone(),
                decision: decision.clone(),
            },
        );
        drop(pending);
        let mut user_ids = conversation
            .as_ref()
            .into_iter()
            .flat_map(SlackConversation::display_user_ids)
            .chain(rendering::extract_user_ids(message))
            .collect::<Vec<_>>();
        user_ids.sort();
        user_ids.dedup();
        self.request_user_ids(user_ids);
    }

    fn flush_pending_message_notifications(&self) {
        let current_preferences = self
            .imp()
            .settings
            .borrow()
            .as_ref()
            .map(attention_settings::load);
        let user_names = self
            .imp()
            .workspace
            .user_directory
            .user_names
            .borrow()
            .clone();
        let user_full_names = self
            .imp()
            .workspace
            .user_directory
            .user_full_names
            .borrow()
            .clone();
        let current_user_id = self.imp().current_user_id.borrow().clone();
        let pending = self
            .imp()
            .pending_message_notifications
            .borrow()
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for notification in pending {
            let key = (
                notification.channel_id.clone(),
                notification.message.ts.clone(),
            );
            if !current_preferences.as_ref().is_some_and(|preferences| {
                notification.decision.remains_notification_relevant(
                    &notification.message.visible_text(),
                    preferences,
                )
            }) {
                self.imp()
                    .pending_message_notifications
                    .borrow_mut()
                    .remove(&key);
                continue;
            }
            let conversation = self
                .imp()
                .workspace
                .conversations
                .borrow()
                .get(&notification.channel_id)
                .cloned();
            let muted = conversation
                .as_ref()
                .is_some_and(SlackConversation::is_muted_conversation);
            if !attention_notification_should_deliver(
                self.is_active(),
                self.visible_channel_id().as_deref(),
                &notification.channel_id,
                muted,
            ) {
                self.imp()
                    .pending_message_notifications
                    .borrow_mut()
                    .remove(&key);
                continue;
            }
            let Some((title, channel_notification)) = message_notification_conversation(
                conversation.as_ref(),
                &user_names,
                &user_full_names,
                current_user_id.as_deref(),
            ) else {
                continue;
            };
            let Some((title, body)) = message_notification_content(
                &title,
                channel_notification,
                &notification.message,
                &user_names,
                &user_full_names,
            ) else {
                continue;
            };
            self.imp()
                .pending_message_notifications
                .borrow_mut()
                .remove(&key);
            self.send_notification(
                &notification.channel_id,
                &title,
                &body,
                notification.message.thread_root_ts(),
            );
        }
    }

    fn send_notification(
        &self,
        channel_id: &str,
        title: &str,
        body: &str,
        thread_ts: Option<&str>,
    ) {
        let Some(workspace_id) = self.imp().workspace_id.borrow().clone() else {
            return;
        };
        let Some(application) = self
            .application()
            .and_then(|application| application.downcast::<crate::ConduitApplication>().ok())
        else {
            return;
        };

        application.send_conversation_notification(
            &workspace_id,
            channel_id,
            title,
            body,
            thread_ts,
        );
    }

    fn withdraw_conversation_notification(&self, channel_id: &str) {
        let Some(workspace_id) = self.imp().workspace_id.borrow().clone() else {
            return;
        };
        let Some(application) = self
            .application()
            .and_then(|application| application.downcast::<crate::ConduitApplication>().ok())
        else {
            return;
        };

        application.withdraw_conversation_notification(&workspace_id, channel_id);
    }

    pub(crate) fn open_notification_target(
        &self,
        workspace_id: String,
        channel_id: String,
        thread_ts: Option<String>,
    ) -> bool {
        *self.imp().pending_notification_target.borrow_mut() = Some(NotificationTarget {
            workspace_id,
            channel_id,
            thread_ts,
        });
        self.activate_pending_notification_target()
    }

    pub(crate) fn open_slack_uri(&self, uri: SlackUri) -> bool {
        {
            let mut pending = self.imp().pending_slack_uris.borrow_mut();
            if pending.len() == MAX_PENDING_SLACK_URIS {
                pending.pop_front();
            }
            pending.push_back(uri);
        }
        let opened = self.activate_pending_slack_uris();
        self.present();
        opened
    }

    fn activate_pending_slack_uris(&self) -> bool {
        if self.message_edit_submission_pending() {
            self.set_status(&gettext("Wait for the edited message to finish saving."));
            record_test_message_edit_state(self, "navigation-blocked");
            return false;
        }
        let mut opened = false;
        loop {
            let Some(uri) = self.imp().pending_slack_uris.borrow().front().cloned() else {
                break;
            };
            let current_team_id = self.imp().workspace_team_id.borrow().clone();
            match resolve_slack_uri(
                current_team_id.as_deref(),
                self.imp().workspace_ready.get(),
                &uri,
            ) {
                SlackUriResolution::Wait => break,
                SlackUriResolution::RejectWorkspace => {
                    self.imp().pending_slack_uris.borrow_mut().pop_front();
                    self.set_status(&gettext(
                        "This Slack link belongs to a different workspace.",
                    ));
                }
                SlackUriResolution::Open => {
                    if self.activate_slack_uri(uri) {
                        self.imp().pending_slack_uris.borrow_mut().pop_front();
                        opened = true;
                    } else {
                        break;
                    }
                }
            }
        }
        opened
    }

    fn activate_slack_uri(&self, uri: SlackUri) -> bool {
        match uri.target().clone() {
            SlackUriTarget::Open => {
                self.present();
                true
            }
            SlackUriTarget::Message(location) => {
                self.open_message_context(location);
                true
            }
            SlackUriTarget::Channel(channel_id) => {
                if channel_id.starts_with('D') {
                    let title = self.conversation_title(&channel_id);
                    self.select_conversation(&channel_id, &title);
                    true
                } else {
                    self.open_channel_reference(&channel_id)
                }
            }
            SlackUriTarget::User(user_id) => {
                self.send_command(RuntimeCommand::OpenDirectMessage { user_id })
            }
            SlackUriTarget::File { file_id, action } => {
                self.show_slack_file(&file_id, action == SlackFileAction::Share);
                true
            }
            SlackUriTarget::App { app_id, .. } => {
                if let Some(team_id) = uri.team_id() {
                    self.open_external_link(&slack_app_web_fallback(team_id, &app_id));
                }
                true
            }
        }
    }

    fn activate_pending_notification_target(&self) -> bool {
        if self.message_edit_submission_pending() {
            self.set_status(&gettext("Wait for the edited message to finish saving."));
            record_test_message_edit_state(self, "navigation-blocked");
            return false;
        }
        let Some(target) = self.imp().pending_notification_target.borrow().clone() else {
            return false;
        };
        let current_workspace_id = self.imp().workspace_id.borrow().clone();
        match notification_target_resolution(
            current_workspace_id.as_deref(),
            self.imp().workspace_ready.get(),
            &target,
        ) {
            NotificationTargetResolution::Wait => false,
            NotificationTargetResolution::RejectWorkspace => {
                self.imp().pending_notification_target.borrow_mut().take();
                self.set_status(&gettext(
                    "This notification belongs to a different workspace.",
                ));
                false
            }
            NotificationTargetResolution::Open => {
                let action = {
                    let conversations = self.imp().workspace.conversations.borrow();
                    conversation_target_action(&target.channel_id, conversations.iter())
                };
                let opened = match action {
                    ConversationTargetAction::SelectConversation(channel_id) => {
                        let title = self.conversation_title(&channel_id);
                        self.select_conversation(&channel_id, &title);
                        if let Some(thread_ts) = target.thread_ts.as_deref() {
                            self.open_thread(&channel_id, thread_ts);
                        }
                        self.visible_channel_id().as_deref() == Some(channel_id.as_str())
                    }
                    ConversationTargetAction::OpenDirectMessage(user_id) => {
                        self.send_command(RuntimeCommand::OpenDirectMessage { user_id })
                    }
                };
                if opened {
                    self.imp().pending_notification_target.borrow_mut().take();
                }
                self.present();
                opened
            }
        }
    }

    fn conversation_title(&self, channel_id: &str) -> String {
        self.known_conversation_title(channel_id)
            .unwrap_or_else(|| "Slack".to_string())
    }

    fn known_conversation_title(&self, channel_id: &str) -> Option<String> {
        let imp = self.imp();
        let user_names = imp.workspace.user_directory.user_names.borrow().clone();
        let current_user_id = imp.current_user_id.borrow().clone();
        imp.workspace
            .conversations
            .borrow()
            .get(channel_id)
            .map(|conversation| {
                conversation.display_name_with_users(&user_names, current_user_id.as_deref())
            })
    }

    fn open_channel_reference(&self, channel_id: &str) -> bool {
        if self
            .imp()
            .workspace
            .conversations
            .borrow()
            .get(channel_id)
            .is_some()
        {
            let title = self.conversation_title(channel_id);
            self.select_conversation(channel_id, &title);
            true
        } else {
            self.send_command(RuntimeCommand::JoinConversation {
                channel_id: channel_id.to_string(),
            })
        }
    }

    fn placeholder_label(&self, text: &str) -> gtk::Label {
        let label = gtk::Label::new(Some(text));
        label.set_margin_top(12);
        label.set_margin_bottom(12);
        label.set_margin_start(12);
        label.set_margin_end(12);
        label.set_xalign(0.0);
        label.add_css_class("dim-label");
        label
    }

    fn show_message_placeholder(&self, text: &str) {
        if let Some(native_timeline) = self.imp().native_timeline_view.borrow().as_ref() {
            native_timeline.show_placeholder(text);
        }
        self.show_timeline_surface();
    }

    /// Shows a titled text placeholder (loading state, empty state, error) in the main
    /// timeline surface, for flows that previously rendered `placeholder_document` HTML.
    fn show_message_text_placeholder(&self, title: &str, message: &str) {
        self.show_message_placeholder(&format!("{title}\n\n{message}"));
    }

    /// Cloned handle, so no `RefCell` borrow is held while the view runs.
    fn secondary_view(&self) -> Option<crate::secondary_views::SecondaryView> {
        self.imp().secondary_view.borrow().clone()
    }

    /// Shows the loading state of a native secondary view.
    fn show_secondary_loading(&self, kind: crate::secondary_views::SecondaryKind, message: &str) {
        if let Some(view) = self.secondary_view() {
            view.show_loading(kind, message);
        }
        self.show_secondary_surface();
    }

    /// Renders `rows` in the secondary view, or its empty state.
    fn show_secondary_rows(
        &self,
        kind: crate::secondary_views::SecondaryKind,
        rows: Vec<crate::secondary_views::SecondaryRow>,
        context: &MessageRenderContext,
    ) {
        self.imp().message_title.set_title(&kind.title());
        if let Some(view) = self.secondary_view() {
            view.show_rows(kind, rows, context);
        }
        self.show_secondary_surface();
    }

    fn show_surface(&self, name: &str) {
        if let Some(viewer) = self.imp().media_viewer.borrow().as_ref() {
            if viewer.surface_stack.visible_child_name().as_deref() == Some("media") {
                self.close_media_viewer();
            }
            viewer.surface_stack.set_visible_child_name(name);
        }
    }

    fn show_timeline_surface(&self) {
        self.show_surface("native_timeline");
    }

    fn show_secondary_surface(&self) {
        self.show_surface("secondary");
    }

    fn close_thread_pane(&self) {
        self.thread_pane().close();
        record_test_timeline_lifecycle(self);
    }

    fn show_thread_placeholder(&self, message: &str) {
        self.thread_pane().show_placeholder(message);
        record_test_timeline_lifecycle(self);
    }

    fn thread_pane(&self) -> ThreadPane {
        self.imp()
            .thread_pane_controller
            .borrow()
            .as_ref()
            .expect("thread pane should be initialized")
            .clone()
    }

    fn send_command(&self, command: RuntimeCommand) -> bool {
        let (identity, previous) = {
            let mut coordinator = self.imp().request_coordinator.borrow_mut();
            let previous = coordinator.clone();
            (coordinator.issue(&command), previous)
        };
        self.send_identified_command(identity, command, previous)
    }

    fn send_session_command(&self, command: RuntimeCommand) -> bool {
        let (identity, previous) = {
            let mut coordinator = self.imp().request_coordinator.borrow_mut();
            let previous = coordinator.clone();
            (coordinator.begin_session(&command), previous)
        };
        let admitted = self.send_identified_command(identity, command, previous);
        if admitted {
            self.imp()
                .message_control_registry
                .borrow_mut()
                .reset_session();
        }
        admitted
    }

    fn send_identified_command(
        &self,
        identity: RuntimeIdentity,
        command: RuntimeCommand,
        previous: RequestCoordinator,
    ) -> bool {
        let runtime = self.imp().runtime.borrow().clone();
        let rejection = match runtime {
            Some(runtime) => runtime.send(identity, command).err(),
            None => {
                let context = command.operation_context();
                Some(Box::new(RuntimeCommandRejection { context, command }))
            }
        };
        let Some(rejection) = rejection else {
            return true;
        };
        *self.imp().request_coordinator.borrow_mut() = previous;
        if !self.in_destruction() {
            self.handle_command_rejection(rejection);
        }
        false
    }

    fn handle_command_rejection(&self, rejection: Box<RuntimeCommandRejection>) {
        let RuntimeCommandRejection { context, command } = *rejection;
        let recover_failed_operation = !matches!(
            &command,
            RuntimeCommand::SignOut | RuntimeCommand::Disconnect
        );
        if let RuntimeCommand::ExecuteMessageAction { control_handle, .. } = &command {
            self.finish_message_action(control_handle, false);
        }
        let failure = RuntimeFailure::validation(gettext("Conduit is busy. Try again."));
        self.set_status(&failure.message);
        if recover_failed_operation {
            self.handle_runtime_error(&context, &failure);
        }
    }

    fn request_user_names(&self, messages: &[Arc<SlackMessage>]) {
        let mut ids = messages
            .iter()
            .flat_map(|m| rendering::extract_user_ids(m.as_ref()))
            .collect::<Vec<_>>();
        ids.sort();
        ids.dedup();

        self.request_user_ids(ids);
        self.request_channel_names(messages);
    }

    /// Asks Slack about `<#C...>` mentions and quoted messages whose
    /// conversation is neither joined nor discovered. See `ChannelNameLookups` for the bounds.
    fn request_channel_names(&self, messages: &[Arc<SlackMessage>]) {
        let ids = messages
            .iter()
            .flat_map(|m| {
                let mut ids = rendering::extract_channel_ids(m.as_ref());
                ids.extend(m.document.quote_channel_ids().map(ToString::to_string));
                ids
            })
            .collect::<HashSet<_>>();
        if ids.is_empty() {
            return;
        }
        let imp = self.imp();
        let missing = {
            let conversations = imp.workspace.conversations.borrow();
            let discovered = imp.discovered_channels.borrow();
            ids.into_iter()
                .filter(|id| {
                    conversations.get(id).is_none()
                        && !discovered.iter().any(|channel| &channel.id == id)
                })
                .collect::<Vec<_>>()
        };
        let to_send = imp
            .workspace
            .user_directory
            .channel_lookups
            .borrow_mut()
            .request(missing);
        for channel_id in to_send {
            self.send_command(RuntimeCommand::LoadChannelInfo { channel_id });
        }
    }

    fn schedule_channel_lookup_retry(&self, channel_id: String, delay: Duration) {
        let weak_window = self.downgrade();
        glib::timeout_add_local_once(delay, move || {
            let Some(window) = weak_window.upgrade() else {
                return;
            };
            let to_send = window
                .imp()
                .workspace
                .user_directory
                .channel_lookups
                .borrow_mut()
                .begin_retry(&channel_id);
            for channel_id in to_send {
                window.send_command(RuntimeCommand::LoadChannelInfo { channel_id });
            }
        });
    }

    fn request_conversation_user_names(&self) {
        let mut ids = self
            .imp()
            .workspace
            .conversations
            .borrow()
            .iter()
            .flat_map(SlackConversation::display_user_ids)
            .collect::<Vec<_>>();
        ids.sort();
        ids.dedup();

        self.request_user_ids(ids);
    }

    fn request_changed_conversation_user_names(&self, changed_channel_ids: &[String]) {
        let conversations = self.imp().workspace.conversations.borrow();
        let mut ids = changed_channel_ids
            .iter()
            .filter_map(|channel_id| conversations.get(channel_id))
            .flat_map(SlackConversation::display_user_ids)
            .collect::<Vec<_>>();
        drop(conversations);
        ids.sort();
        ids.dedup();

        self.request_user_ids(ids);
    }

    fn request_user_ids(&self, ids: Vec<String>) {
        let known_users = self.imp().workspace.user_directory.user_names.borrow();
        let mut pending_user_ids = self
            .imp()
            .workspace
            .user_directory
            .pending_user_ids
            .borrow_mut();
        let missing_ids = ids
            .into_iter()
            .filter(|user_id| {
                !known_users.contains_key(user_id) && pending_user_ids.insert(user_id.clone())
            })
            .collect::<Vec<_>>();
        drop(pending_user_ids);
        drop(known_users);

        for user_id in missing_ids {
            self.send_command(RuntimeCommand::LoadUser { user_id });
        }
    }

    fn request_image_assets<'a>(
        &self,
        messages: impl IntoIterator<Item = &'a std::sync::Arc<SlackMessage>>,
    ) {
        let avatar_urls = self
            .imp()
            .workspace
            .user_directory
            .user_avatar_urls
            .borrow();
        let custom_emojis = self.imp().custom_emojis.borrow();
        let requests = message_image_asset_requests(messages, &avatar_urls, &custom_emojis);
        drop(custom_emojis);
        drop(avatar_urls);
        self.send_image_asset_requests(requests);
    }

    /// Requests the `(key, url)` image assets that are not cached, pending or
    /// known to have failed.
    fn send_image_asset_requests(&self, requests: Vec<(String, String)>) {
        if requests.is_empty() {
            return;
        }

        let known_assets = self.imp().image_assets.borrow();
        let failed_assets = self.imp().failed_image_assets.borrow();
        let mut pending_assets = self.imp().pending_image_assets.borrow_mut();
        let missing_requests = requests
            .into_iter()
            .filter(|(key, _)| {
                !known_assets.contains_key(key)
                    && !failed_assets.contains(key)
                    && pending_assets.try_insert(key.clone())
            })
            .collect::<Vec<_>>();
        drop(pending_assets);
        drop(failed_assets);
        drop(known_assets);

        crate::debug::log(
            "ui",
            &format!("request_image_assets missing={}", missing_requests.len()),
        );
        for (key, url) in missing_requests {
            crate::debug::log(
                "ui",
                &format!(
                    "request_image_asset key={} url={}",
                    crate::debug::url_for_log(&key),
                    crate::debug::url_for_log(&url)
                ),
            );
            self.send_command(RuntimeCommand::LoadImageAsset { key, url });
        }
    }

    fn rerender_current_main_messages(&self) {
        #[cfg(test)]
        self.imp()
            .main_message_rerenders
            .set(self.imp().main_message_rerenders.get() + 1);
        let main_view = self.imp().workspace.view.borrow().main_view();
        match main_view {
            MainMessageView::Conversation => {
                let projection = {
                    let view = self.imp().workspace.view.borrow();
                    view.last_channel_id().map(|channel_id| {
                        (
                            channel_id.to_string(),
                            view.channel_messages_shared(channel_id),
                        )
                    })
                };
                if let Some((channel_id, messages)) = projection {
                    self.populate_history(&channel_id, messages);
                }
            }
            MainMessageView::Threads => self.populate_threads(),
            MainMessageView::Search => {
                let results = self.imp().workspace.view.borrow().search_results().to_vec();
                self.populate_search_results(results);
            }
            MainMessageView::Files => {
                let files = self.imp().workspace.view.borrow().files().to_vec();
                self.populate_files(files);
            }
            MainMessageView::Saved => {
                let items = self.imp().workspace.view.borrow().saved_items().to_vec();
                self.populate_saved_items(items);
            }
            MainMessageView::Placeholder => {
                self.show_timeline_surface();
            }
        }
    }

    fn rerender_current_thread(&self) {
        let projection = {
            let view = self.imp().workspace.view.borrow();
            view.selected_thread_target()
                .map(|(channel_id, thread_ts)| {
                    (
                        channel_id.to_string(),
                        thread_ts.to_string(),
                        view.current_thread_messages_shared(),
                    )
                })
        };
        if let Some((channel_id, thread_ts, messages)) = projection {
            self.populate_thread(
                &channel_id,
                &thread_ts,
                messages,
                TimelineScrollBehavior::Preserve,
            );
        }
    }

    /// Forgets the action handles of messages no longer on `surface`.
    /// Handles are minted on demand when a control is clicked, never per
    /// render: fresh tokens would make every render look changed.
    fn prune_message_control_handles(
        &self,
        surface: TimelineSurfaceId,
        channel_id: &str,
        messages: &[Arc<SlackMessage>],
    ) {
        let live = messages
            .iter()
            .map(|message| message.ts.as_str())
            .collect::<HashSet<_>>();
        self.imp()
            .message_control_registry
            .borrow_mut()
            .retain_surface_messages(surface, |message| {
                message.channel_id() == channel_id && live.contains(message.timestamp())
            });
    }

    /// Moves the "New" separators to the first message after the current
    /// read position, so dwell-based reads move (or clear) the line live.
    fn refresh_unread_separators(&self) {
        self.refresh_unread_separator_surfaces(true, true);
    }

    fn refresh_unread_separator_surfaces(&self, main: bool, thread: bool) {
        let imp = self.imp();
        if let Some(channel_id) = self.visible_channel_id().filter(|_| main) {
            let last_read = imp
                .workspace
                .read_states
                .borrow()
                .get(&channel_id)
                .and_then(|state| state.last_read.clone());
            let anchor = earliest_unread_ts(
                last_read.as_deref(),
                imp.workspace.view.borrow().channel_messages(&channel_id),
            );
            let native_timeline = imp.native_timeline_view.borrow().clone();
            if let Some(native_timeline) = native_timeline {
                native_timeline.set_unread_separator(anchor);
            }
        }
        let thread_target = imp
            .workspace
            .view
            .borrow()
            .selected_thread_target()
            .filter(|_| thread)
            .map(|(channel_id, ts)| (channel_id.to_string(), ts.to_string()));
        if let Some((channel_id, ts)) = thread_target {
            let last_read = imp
                .workspace
                .threads
                .borrow()
                .get(&channel_id, &ts)
                .and_then(|record| record.last_read.clone());
            let anchor = earliest_unread_ts(
                last_read.as_deref(),
                imp.workspace.view.borrow().current_thread_messages(),
            );
            self.thread_pane()
                .ensure_native_timeline()
                .set_unread_separator(anchor);
        }
    }

    fn message_html_context(&self, thread_ts: Option<&str>) -> MessageRenderContext {
        let imp = self.imp();
        let user_names = imp.workspace.user_directory.user_names.borrow().clone();
        let current_user_id = imp.current_user_id.borrow().clone();
        let conversation_titles = imp.conversation_titles.borrow_mut().get(
            &user_names,
            current_user_id.as_deref(),
            &imp.discovered_channels.borrow(),
            &imp.workspace.conversations.borrow(),
        );
        let recent_reactions = imp
            .settings
            .borrow()
            .as_ref()
            .map(|settings| settings.strv(config::RECENT_REACTIONS_KEY))
            .map(|names| names.iter().map(ToString::to_string).collect())
            .unwrap_or_default();
        let image_assets = imp
            .image_assets
            .borrow()
            .iter()
            .map(|(key, path)| (key.clone(), path.to_path_buf()))
            .collect();
        let last_read = self.visible_channel_id().and_then(|channel_id| {
            imp.workspace
                .read_states
                .borrow()
                .get(&channel_id)
                .and_then(|state| state.last_read.clone())
        });
        MessageRenderContext {
            user_names,
            user_full_names: imp
                .workspace
                .user_directory
                .user_full_names
                .borrow()
                .clone(),
            user_avatar_urls: imp
                .workspace
                .user_directory
                .user_avatar_urls
                .borrow()
                .clone(),
            bot_user_ids: imp.workspace.user_directory.bot_user_ids.borrow().clone(),
            conversation_titles: conversation_titles.titles,
            private_conversation_ids: conversation_titles.private_ids,
            inaccessible_conversation_ids: imp
                .workspace
                .user_directory
                .channel_lookups
                .borrow()
                .inaccessible(),
            user_statuses: imp.workspace.user_directory.user_statuses.borrow().clone(),
            user_group_names: imp
                .workspace
                .user_directory
                .user_group_names
                .borrow()
                .clone(),
            user_group_members: imp
                .workspace
                .user_directory
                .user_group_members
                .borrow()
                .clone(),
            current_user_id,
            thread_ts: thread_ts.map(ToString::to_string),
            timeline_scroll: TimelineScrollBehavior::Preserve,
            last_read,
            unread_separator_ts: None,
            image_assets,
            failed_image_urls: imp.failed_image_assets.borrow().iter().cloned().collect(),
            recent_reactions,
            custom_emojis: imp.custom_emojis.borrow().clone(),
        }
    }

    fn remember_recent_reaction(&self, name: &str) {
        let settings = self.imp().settings.borrow().clone();
        let Some(settings) = settings else {
            return;
        };
        let stored = settings.strv(config::RECENT_REACTIONS_KEY);
        let names = promoted_recent_reactions(stored.iter().map(|value| value.as_str()), name);
        let values = names.iter().map(String::as_str).collect::<Vec<_>>();
        let _ = settings.set_strv(config::RECENT_REACTIONS_KEY, values);
    }

    fn selected_channel_id(&self) -> Option<String> {
        self.imp()
            .workspace
            .view
            .borrow()
            .last_channel_id()
            .map(ToString::to_string)
    }

    fn visible_channel_id(&self) -> Option<String> {
        self.imp()
            .workspace
            .view
            .borrow()
            .visible_channel_id()
            .map(ToString::to_string)
    }

    fn selected_thread_ts(&self) -> Option<String> {
        self.imp()
            .workspace
            .view
            .borrow()
            .selected_thread_ts()
            .map(ToString::to_string)
    }

    fn selected_thread_target(&self) -> Option<(String, String)> {
        self.imp()
            .workspace
            .view
            .borrow()
            .selected_thread_target()
            .map(|(channel_id, thread_ts)| (channel_id.to_string(), thread_ts.to_string()))
    }

    fn current_main_view(&self) -> MainMessageView {
        self.imp().workspace.view.borrow().main_view()
    }
}

fn set_huddle_button_state(button: &gtk::Button, icon_name: &str, label: &str) {
    button.set_icon_name(icon_name);
    button.set_tooltip_text(Some(label));
    button.update_property(&[gtk::accessible::Property::Label(label)]);
}

fn record_test_timeline_lifecycle(window: &ConduitWindow) {
    let Some(path) = std::env::var_os("CONDUIT_TEST_TIMELINE_LIFECYCLE_FILE") else {
        return;
    };
    let imp = window.imp();
    let thread_pane = window.thread_pane();
    let mut thread_widget_children = 0;
    let mut child = imp.thread_view_box.first_child();
    while let Some(widget) = child {
        thread_widget_children += 1;
        child = widget.next_sibling();
    }
    let _ = std::fs::write(
        path,
        serde_json::json!({
            "main_native_timeline": imp.native_timeline_view.borrow().is_some(),
            "thread_native_timeline": thread_pane.has_native_timeline(),
            "thread_native_timeline_creations": thread_pane.native_timeline_creations(),
            "thread_open": thread_pane.is_open(),
            "thread_widget_children": thread_widget_children,
            "selected_channel": window.selected_channel_id(),
        })
        .to_string(),
    );
}

fn record_test_message_edit_state(window: &ConduitWindow, state: &str) {
    let Some(path) = std::env::var_os("CONDUIT_TEST_MESSAGE_EDIT_FILE") else {
        return;
    };
    let imp = window.imp();
    let edit = imp.message_edit.borrow();
    let target = edit.as_ref().map(|edit| edit.target).unwrap_or_else(|| {
        if imp.thread_split.shows_sidebar()
            && std::env::var_os("CONDUIT_TEST_THREAD_COMPOSER").is_some()
        {
            ComposerTarget::Thread
        } else {
            ComposerTarget::Message
        }
    });
    let send_button = window.composer_send_button(target);
    let upload_button = window.composer_upload_button(target);
    let text_view = window.composer_text_view(target);
    let format_toolbar = window.composer_format_host(target);
    let (header_title, header_subtitle) = match target {
        ComposerTarget::Message => (
            imp.message_title.title().to_string(),
            imp.message_title.subtitle().to_string(),
        ),
        ComposerTarget::Thread => (
            imp.thread_title.title().to_string(),
            imp.thread_title.subtitle().to_string(),
        ),
    };
    let _ = std::fs::write(
        path,
        serde_json::json!({
            "state": state,
            "target": match target {
                ComposerTarget::Message => "message",
                ComposerTarget::Thread => "thread",
            },
            "channel_id": edit.as_ref().map(|edit| edit.channel_id.as_str()),
            "message_ts": edit.as_ref().map(|edit| edit.original.ts.as_str()),
            "header_title": header_title,
            "header_subtitle": header_subtitle,
            "send_tooltip": send_button.tooltip_text().map(|text| text.to_string()),
            "edit_class": send_button.has_css_class("message-edit-action"),
            "suggested_class": send_button.has_css_class("suggested-action"),
            "send_sensitive": send_button.is_sensitive(),
            "upload_sensitive": upload_button.is_sensitive(),
            "entry_editable": text_view.is_editable(),
            "format_sensitive": format_toolbar.is_sensitive(),
        })
        .to_string(),
    );
}

fn record_test_huddle_surface(window: &imp::ConduitWindow) {
    let Some(path) = std::env::var_os("CONDUIT_TEST_HUDDLE_UI_FILE") else {
        return;
    };
    let primary_label = window
        .huddle_primary_button
        .label()
        .map(|label| label.to_string());
    let _ = std::fs::write(
        path,
        serde_json::json!({
            "visible": window.huddle_revealer.reveals_child(),
            "title": window.huddle_title_label.label().to_string(),
            "detail": window.huddle_detail_label.label().to_string(),
            "primary_visible": window.huddle_primary_button.is_visible(),
            "primary_label": primary_label,
            "external_visible": window.huddle_external_button.is_visible(),
            "controls_visible": window.huddle_controls_box.is_visible(),
            "dismiss_visible": window.huddle_dismiss_button.is_visible(),
            "camera_sensitive": window.huddle_camera_button.is_sensitive(),
            "share_sensitive": window.huddle_share_button.is_sensitive(),
        })
        .to_string(),
    );
}

/// Test hook: stores `CONDUIT_TEST_STATUS_EMOJI_FILE` in the image asset cache
/// as if the emoji download had completed, after startup cache maintenance.
fn seed_test_status_emoji_cache(url: &str) {
    use sha2::{Digest, Sha256};

    let Some(source) = std::env::var_os("CONDUIT_TEST_STATUS_EMOJI_FILE") else {
        return;
    };
    let directory = crate::config::image_asset_cache_dir();
    let hash = format!("{:x}", Sha256::digest(url.as_bytes()));
    let _ = std::fs::create_dir_all(&directory);
    let _ = std::fs::copy(source, directory.join(format!("{hash}.gif")));
}

fn write_status_dialog_test_state(window: &ConduitWindow, state: &StatusDialogState) {
    let Some(path) = std::env::var_os("CONDUIT_TEST_STATUS_UI_FILE") else {
        return;
    };
    let imp = window.imp();
    let _ = std::fs::write(
        path,
        serde_json::json!({
            "dialog_heading": state.dialog.heading().map(|heading| heading.to_string()),
            "emoji_selected_name": state.selected_emoji.borrow().clone(),
            "emoji_preview_kind": state.emoji_preview.kind().as_str(),
            "expiration_choice_count": state.expiration_choice_count,
            "save_enabled": state.dialog.is_response_enabled("save"),
            "clear_available": state.dialog.has_response("clear"),
            "status_has_value": !state.status_entry.text().trim().is_empty()
                || !state.selected_emoji.borrow().is_empty(),
            "header_title": imp.workspace_title_label.title().to_string(),
            "header_subtitle": imp.workspace_title_label.subtitle().to_string(),
            "window_width": window.width(),
        })
        .to_string(),
    );
}

enum TestComposerCompletion<'a> {
    Emoji(&'a str),
    Mention {
        user_id: &'a str,
        serialized: &'a str,
    },
    Channel {
        channel_id: &'a str,
        serialized: &'a str,
    },
}

fn record_test_composer_completion_ready(target: ComposerTarget, completion: &ComposerCompletion) {
    let Some(path) = std::env::var_os("CONDUIT_TEST_COMPOSER_COMPLETION_FILE") else {
        return;
    };
    if !completion.popover.is_visible() {
        return;
    }
    let target = match target {
        ComposerTarget::Message => "message",
        ComposerTarget::Thread => "thread",
    };
    let selected_index = completion
        .list
        .selected_row()
        .map_or(0, |row| row.index().max(0) as usize);
    let (kind, query, selected) = match (
        completion.token.as_ref(),
        completion.entries.get(selected_index),
    ) {
        (
            Some(ComposerCompletionToken::Emoji(token)),
            Some(ComposerCompletionEntry::Emoji(entry)),
        ) => ("emoji", token.query.as_str(), entry.name.as_str()),
        (
            Some(ComposerCompletionToken::Mention(token)),
            Some(ComposerCompletionEntry::Mention(candidate)),
        ) => ("mention", token.query.as_str(), candidate.user_id.as_str()),
        _ => return,
    };
    let _ = std::fs::write(
        path,
        serde_json::json!({
            "ready": kind,
            "query": query,
            "selected": selected,
            "count": completion.entries.len(),
            "target": target,
        })
        .to_string(),
    );
}

fn record_test_composer_completion(
    _window: &imp::ConduitWindow,
    target: ComposerTarget,
    completion: TestComposerCompletion<'_>,
) {
    let Some(path) = std::env::var_os("CONDUIT_TEST_COMPOSER_COMPLETION_FILE") else {
        return;
    };
    let target = match target {
        ComposerTarget::Message => "message",
        ComposerTarget::Thread => "thread",
    };
    let mut state = serde_json::json!({
        "target": target,
    });
    match completion {
        TestComposerCompletion::Emoji(name) => state["emoji"] = name.into(),
        TestComposerCompletion::Mention {
            user_id,
            serialized,
        } => {
            state["mention"] = user_id.into();
            state["serialized"] = serialized.into();
        }
        TestComposerCompletion::Channel {
            channel_id,
            serialized,
        } => {
            state["channel"] = channel_id.into();
            state["serialized"] = serialized.into();
        }
    }
    let _ = std::fs::write(path, state.to_string());
}

fn huddle_device_row(label: &str, dropdown: &gtk::DropDown) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let label = gtk::Label::new(Some(label));
    label.set_xalign(0.0);
    label.set_hexpand(true);
    row.append(&label);
    row.append(dropdown);
    row
}

fn update_huddle_device_picker(
    picker: &HuddleDevicePicker,
    kind: HuddleDeviceKind,
    devices: &[HuddleDevice],
    selected_id: Option<&str>,
) {
    let matching = devices
        .iter()
        .filter(|device| device.kind == kind)
        .collect::<Vec<_>>();
    let labels = if matching.is_empty() {
        vec![gettext("System default")]
    } else {
        matching.iter().map(|device| device.label.clone()).collect()
    };
    let ids = matching
        .iter()
        .map(|device| device.id.clone())
        .collect::<Vec<_>>();
    let selected = matching
        .iter()
        .position(|device| selected_id == Some(device.id.as_str()))
        .or_else(|| matching.iter().position(|device| device.is_default))
        .unwrap_or_default() as u32;
    let label_refs = labels.iter().map(String::as_str).collect::<Vec<_>>();
    let model = gtk::StringList::new(&label_refs);

    picker.updating.set(true);
    *picker.ids.borrow_mut() = ids;
    picker.dropdown.set_model(Some(&model));
    picker.dropdown.set_selected(selected);
    picker.updating.set(false);
}

#[cfg(not(test))]
fn load_application_settings() -> gio::Settings {
    gio::Settings::new(config::APPLICATION_ID)
}

#[cfg(test)]
fn load_application_settings() -> gio::Settings {
    thread_local! {
        static TEST_SCHEMA: std::cell::OnceCell<gio::SettingsSchema> = const { std::cell::OnceCell::new() };
    }
    TEST_SCHEMA.with(|cell| {
        let schema = cell.get_or_init(|| {
            if let Some(schema) = gio::SettingsSchemaSource::default()
                .and_then(|s| s.lookup(config::APPLICATION_ID, true))
            {
                return schema;
            }
            let dir = std::env::temp_dir().join(format!(
                "conduit-test-schema-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).expect("create test schema dir");
            let schema_src = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("data")
                .join("eu.vanadrighem.conduit.gschema.xml");
            std::fs::copy(&schema_src, dir.join("eu.vanadrighem.conduit.gschema.xml"))
                .expect("copy gschema xml");
            let status = std::process::Command::new("glib-compile-schemas")
                .arg(&dir)
                .status()
                .expect("run glib-compile-schemas");
            assert!(status.success(), "glib-compile-schemas failed");
            let source = gio::SettingsSchemaSource::from_directory(
                &dir,
                gio::SettingsSchemaSource::default().as_ref(),
                false,
            )
            .expect("load compiled test schema source");
            let _ = std::fs::remove_dir_all(&dir);
            source
                .lookup(config::APPLICATION_ID, true)
                .expect("lookup conduit test schema")
        });
        gio::Settings::new_full(schema, Some(&gio::memory_settings_backend_new()), None)
    })
}

mod canvas_tabs;
mod media_popout;
mod media_save;

#[cfg(test)]
mod tests;
