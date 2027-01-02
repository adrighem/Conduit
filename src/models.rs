use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::huddles::model::{SlackHuddleRoom, SlackHuddleState};
use crate::rich_message::{MessageAuthor, MessageDocument, MessageNode, MESSAGE_CONTENT_VERSION};

const CONVERSATION_MEMBER_KEYS: [&str; 2] = ["members", "users"];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredToken {
    pub access_token: String,
    pub token_type: Option<String>,
    pub scope: Option<String>,
    pub refresh_token: Option<String>,
    pub expires_in: Option<u64>,
    pub expires_at: Option<u64>,
    pub team_id: Option<String>,
    pub team_name: Option<String>,
    pub user_id: Option<String>,
    pub client_id: Option<String>,
    pub browser_cookie_d: Option<String>,
    pub user_agent: Option<String>,
}

impl StoredToken {
    pub fn expires_at_from_now(expires_in: u64) -> u64 {
        now_unix().saturating_add(expires_in)
    }

    pub fn should_refresh(&self) -> bool {
        let Some(expires_at) = self.expires_at else {
            return false;
        };
        expires_at <= now_unix().saturating_add(300)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AuthInfo {
    pub team: Option<String>,
    pub team_id: Option<String>,
    pub user: Option<String>,
    pub user_id: Option<String>,
    pub url: Option<String>,
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackConversation {
    pub id: String,
    pub name: Option<String>,
    pub user: Option<String>,
    pub is_channel: Option<bool>,
    pub is_group: Option<bool>,
    pub is_im: Option<bool>,
    pub is_mpim: Option<bool>,
    pub is_private: Option<bool>,
    pub is_archived: Option<bool>,
    pub is_starred: Option<bool>,
    /// Unknown payload fields. Read state (`last_read`, unread counts and
    /// legacy cached `unread_mentions`) lands here harmlessly; the
    /// authoritative copy lives in `crate::unread_ledger`.
    #[serde(flatten)]
    pub extra: ConversationMetadata,
}

/// Slack's unmodeled conversation metadata, shared across workspace snapshots.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ConversationMetadata(Arc<HashMap<String, Value>>);

impl Deref for ConversationMetadata {
    type Target = HashMap<String, Value>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for ConversationMetadata {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Arc::make_mut(&mut self.0)
    }
}

impl ConversationMetadata {
    pub(crate) fn merge_from(&mut self, incoming: &Self) {
        for (key, value) in incoming.iter() {
            if self.get(key) != Some(value) {
                self.insert(key.clone(), value.clone());
            }
        }
    }
}

/// One canvas tab of a conversation, derived from Slack's `properties`.
///
/// `label` is empty when Slack sent none (and for the `properties.canvas`
/// fallback); the UI then shows its own localized "Canvas" label, which keeps
/// this module free of gettext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasTab {
    /// Slack's tab id (`Tab...`); `"canvas"` for the `properties.canvas` fallback.
    pub tab_id: String,
    pub label: String,
    /// File id of the canvas to load with `files.info`.
    pub file_id: String,
}

impl SlackConversation {
    pub fn has_huddle_metadata(&self) -> bool {
        self.extra
            .get("properties")
            .and_then(|properties| properties.get("huddles"))
            .is_some_and(|huddles| !huddles.is_null())
    }

    /// Canvas tabs in Slack's order, derived per call and never persisted.
    ///
    /// Walks `properties.tabs`: `canvas` tabs take `data.file_id`,
    /// `channel_canvas` tabs take `properties.canvas.file_id` and are skipped
    /// when that canvas is missing or empty. Disabled tabs, other tab types
    /// and malformed entries are ignored. Without a `properties.tabs` list
    /// (absent, null or not an array) a non-empty `properties.canvas` becomes
    /// the only tab.
    pub fn canvas_tabs(&self) -> Vec<CanvasTab> {
        let Some(properties) = self.extra.get("properties") else {
            return Vec::new();
        };
        let channel_canvas = channel_canvas_file_id(properties);
        match properties.get("tabs").and_then(Value::as_array) {
            Some(tabs) => tabs
                .iter()
                .filter_map(|tab| canvas_tab_from_entry(tab, channel_canvas))
                .collect(),
            None => channel_canvas
                .map(|file_id| CanvasTab {
                    tab_id: "canvas".to_string(),
                    label: String::new(),
                    file_id: file_id.to_string(),
                })
                .into_iter()
                .collect(),
        }
    }

    pub fn is_user_deleted(&self) -> bool {
        self.extra_bool("is_user_deleted")
    }

    pub fn is_direct_message(&self) -> bool {
        self.is_im.unwrap_or(false) || self.is_mpim.unwrap_or(false)
    }

    pub fn is_starred(&self) -> bool {
        self.is_starred.unwrap_or(false)
    }

    pub fn set_starred(&mut self, starred: bool) {
        self.is_starred = Some(starred);
    }

    pub fn is_dormant(&self) -> bool {
        self.extra_bool("is_dormant")
    }

    pub fn priority_hint(&self) -> f64 {
        self.extra_value("priority")
            .and_then(|value| match value {
                Value::Number(number) => number.as_f64(),
                Value::String(value) => value.trim().parse::<f64>().ok(),
                _ => None,
            })
            .filter(|priority| priority.is_finite())
            .unwrap_or_default()
    }

    pub fn has_active_direct_message_hint(&self) -> bool {
        self.is_direct_message() && (self.extra_bool("is_open") || self.priority_hint() > 0.0)
    }

    pub fn latest_message_ts(&self) -> Option<&str> {
        self.extra.get("latest").and_then(|latest| {
            latest
                .as_str()
                .or_else(|| latest.get("ts").and_then(Value::as_str))
        })
    }

    pub fn display_name(&self) -> String {
        self.display_name_with_users(&HashMap::new(), None)
    }

    pub fn display_user_ids(&self) -> Vec<String> {
        let mut user_ids = Vec::new();

        if self.is_im.unwrap_or(false) {
            if let Some(user_id) = self
                .user
                .as_deref()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            {
                user_ids.push(user_id.to_string());
            }
        } else if self.is_mpim.unwrap_or(false) {
            user_ids.extend(self.group_direct_message_user_ids());
        }

        user_ids.sort();
        user_ids.dedup();
        user_ids
    }

    pub fn is_muted_conversation(&self) -> bool {
        self.extra_bool("is_muted") || self.extra_bool("muted")
    }

    pub fn is_external_conversation(&self) -> bool {
        self.extra_bool("is_ext_shared")
            || self.extra_bool("is_org_shared")
            || self.extra_bool("is_pending_ext_shared")
            || self.extra_bool("is_shared")
    }

    pub fn display_name_with_users(
        &self,
        user_names: &HashMap<String, String>,
        current_user_id: Option<&str>,
    ) -> String {
        if self.is_im.unwrap_or(false) {
            if let Some(user) = &self.user {
                if let Some(name) = user_names.get(user) {
                    return name.clone();
                }
                return format!("DM {user}");
            }
        }

        if self.is_mpim.unwrap_or(false) {
            if let Some(name) = self.group_direct_message_display_name(user_names, current_user_id)
            {
                return name;
            }
            // Slack's legacy MPIM `name` can contain the current user's handle.
            // Until member metadata is available, use a neutral fallback.
            return format!("Group DM {}", self.id);
        }

        if let Some(name) = &self.name {
            if self.is_channel.unwrap_or(false) || self.is_group.unwrap_or(false) {
                return format!("#{name}");
            }
            return name.clone();
        }

        if let Some(user) = &self.user {
            return format!("DM {user}");
        }

        self.id.clone()
    }

    pub fn navigation_name_with_users(
        &self,
        user_names: &HashMap<String, String>,
        user_full_names: &HashMap<String, String>,
        current_user_id: Option<&str>,
    ) -> String {
        let members = if self.is_mpim.unwrap_or(false) {
            self.group_direct_message_user_ids()
        } else {
            Vec::new()
        };
        self.navigation_name_with_members(&members, user_names, user_full_names, current_user_id)
    }

    /// [`Self::navigation_name_with_users`] for callers that already hold the
    /// group DM member ids (`group_direct_message_user_ids`), so the member
    /// JSON is not parsed again. `members` is only read for group DMs.
    pub fn navigation_name_with_members(
        &self,
        members: &[String],
        user_names: &HashMap<String, String>,
        user_full_names: &HashMap<String, String>,
        current_user_id: Option<&str>,
    ) -> String {
        if self.is_im.unwrap_or(false) {
            if let Some(user_id) = self.user.as_deref() {
                return direct_message_user_name(
                    user_id,
                    user_names.get(user_id).map(String::as_str),
                    user_full_names.get(user_id).map(String::as_str),
                );
            }
        }

        if self.is_mpim.unwrap_or(false) {
            let mut names = members
                .iter()
                .filter(|user_id| Some(user_id.as_str()) != current_user_id)
                .map(|user_id| {
                    user_full_names
                        .get(user_id)
                        .or_else(|| user_names.get(user_id))
                        .map(|name| name.trim())
                        .filter(|name| !name.is_empty())
                        .unwrap_or(user_id.as_str())
                        .to_string()
                })
                .collect::<Vec<_>>();
            names.sort_by_cached_key(|name| name.to_lowercase());
            if !names.is_empty() {
                return names.join(", ");
            }
        }

        self.display_name_with_users(user_names, current_user_id)
    }

    fn extra_bool(&self, key: &str) -> bool {
        self.extra_value(key)
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn group_direct_message_display_name(
        &self,
        user_names: &HashMap<String, String>,
        current_user_id: Option<&str>,
    ) -> Option<String> {
        let names = self.group_direct_message_participant_names(user_names, current_user_id);

        (!names.is_empty()).then(|| names.join(", "))
    }

    pub fn group_direct_message_participant_names(
        &self,
        user_names: &HashMap<String, String>,
        excluded_user_id: Option<&str>,
    ) -> Vec<String> {
        let mut names = self
            .group_direct_message_user_ids()
            .into_iter()
            .filter(|user_id| Some(user_id.as_str()) != excluded_user_id)
            .map(|user_id| {
                user_names
                    .get(&user_id)
                    .map(|name| name.trim())
                    .filter(|name| !name.is_empty())
                    .unwrap_or(user_id.as_str())
                    .to_string()
            })
            .collect::<Vec<_>>();

        names.sort_by_cached_key(|name| name.to_lowercase());
        names
    }

    /// The raw JSON values `group_direct_message_user_ids` is parsed from, for
    /// callers that cache the parsed ids and revalidate them cheaply.
    pub fn group_direct_message_member_sources(&self) -> impl Iterator<Item = &Value> {
        CONVERSATION_MEMBER_KEYS
            .iter()
            .filter_map(|key| self.extra_value(key))
    }

    pub fn group_direct_message_user_ids(&self) -> Vec<String> {
        #[cfg(test)]
        MEMBER_ID_PARSES.with(|count| count.set(count.get() + 1));
        let mut user_ids = Vec::new();

        for key in CONVERSATION_MEMBER_KEYS {
            if let Some(value) = self.extra_value(key) {
                user_ids.extend(user_ids_from_value(value));
            }
        }

        user_ids.sort();
        user_ids.dedup();
        user_ids
    }

    fn extra_value(&self, key: &str) -> Option<&Value> {
        self.extra.get(key).or_else(|| {
            self.extra
                .get("properties")
                .and_then(|properties| properties.get(key))
        })
    }
}

/// File id of `properties.canvas` unless it is missing, null, empty or
/// lacks a file id.
fn channel_canvas_file_id(properties: &Value) -> Option<&str> {
    let canvas = properties.get("canvas")?;
    if canvas.get("is_empty").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    non_empty_str(canvas.get("file_id"))
}

/// One `properties.tabs` entry as a canvas tab, or `None` for disabled tabs,
/// other tab types and malformed entries.
fn canvas_tab_from_entry(tab: &Value, channel_canvas: Option<&str>) -> Option<CanvasTab> {
    if tab.get("is_disabled").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let file_id = match tab.get("type").and_then(Value::as_str)? {
        "canvas" => non_empty_str(tab.get("data")?.get("file_id"))?,
        "channel_canvas" => channel_canvas?,
        _ => return None,
    };
    Some(CanvasTab {
        tab_id: non_empty_str(tab.get("id"))?.to_string(),
        label: tab
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        file_id: file_id.to_string(),
    })
}

fn non_empty_str(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
thread_local! {
    /// Member-id JSON parses on this thread, for the sidebar perf guards.
    pub(crate) static MEMBER_ID_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn user_ids_from_value(value: &Value) -> Vec<String> {
    match value {
        Value::Array(values) => values.iter().filter_map(user_id_from_value).collect(),
        Value::String(value) => value
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToString::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

fn user_id_from_value(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => non_empty_string(value),
        Value::Object(object) => ["id", "user", "user_id"]
            .into_iter()
            .filter_map(|key| object.get(key).and_then(Value::as_str))
            .find_map(non_empty_string),
        _ => None,
    }
}

fn non_empty_string(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

pub(crate) fn slack_timestamp_is_after(candidate: &str, current: &str) -> bool {
    compare_slack_timestamps(candidate, current)
        .unwrap_or_else(|| candidate.cmp(current))
        .is_gt()
}

fn compare_slack_timestamps(left: &str, right: &str) -> Option<Ordering> {
    let (left_seconds, left_fraction) = slack_timestamp_parts(left)?;
    let (right_seconds, right_fraction) = slack_timestamp_parts(right)?;
    match left_seconds.cmp(&right_seconds) {
        Ordering::Equal => {
            let width = left_fraction.len().max(right_fraction.len());
            for index in 0..width {
                let left_digit = left_fraction.as_bytes().get(index).copied().unwrap_or(b'0');
                let right_digit = right_fraction
                    .as_bytes()
                    .get(index)
                    .copied()
                    .unwrap_or(b'0');
                match left_digit.cmp(&right_digit) {
                    Ordering::Equal => {}
                    ordering => return Some(ordering),
                }
            }
            Some(Ordering::Equal)
        }
        ordering => Some(ordering),
    }
}

fn slack_timestamp_parts(value: &str) -> Option<(u64, &str)> {
    let value = value.trim();
    let (seconds, fraction) = value.split_once('.').unwrap_or((value, ""));
    if seconds.is_empty()
        || !seconds.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    Some((seconds.parse().ok()?, fraction))
}

/// The Slack timestamp one microsecond before `ts`. A read watermark there
/// leaves `ts` itself unread, without needing the previous message loaded.
pub(crate) fn slack_timestamp_just_before(ts: &str) -> Option<String> {
    let (seconds, fraction) = slack_timestamp_parts(ts)?;
    if fraction.len() > 6 {
        return None;
    }
    let micros = seconds
        .checked_mul(1_000_000)?
        .checked_add(format!("{fraction:0<6}").parse::<u64>().ok()?)?;
    let before = micros.checked_sub(1)?;
    Some(format!("{}.{:06}", before / 1_000_000, before % 1_000_000))
}

pub(crate) fn is_slack_timestamp(value: &str) -> bool {
    slack_timestamp_parts(value).is_some()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackFile {
    pub id: Option<String>,
    pub name: Option<String>,
    pub title: Option<String>,
    pub user: Option<String>,
    pub created: Option<u64>,
    pub timestamp: Option<u64>,
    pub mimetype: Option<String>,
    pub filetype: Option<String>,
    pub pretty_type: Option<String>,
    pub size: Option<u64>,
    pub url_private: Option<String>,
    pub url_private_download: Option<String>,
    pub thumb_64: Option<String>,
    pub thumb_80: Option<String>,
    pub thumb_160: Option<String>,
    pub thumb_360: Option<String>,
    pub thumb_360_gif: Option<String>,
    pub thumb_480: Option<String>,
    pub thumb_480_gif: Option<String>,
    pub thumb_720: Option<String>,
    pub thumb_1024: Option<String>,
    pub thumb_video: Option<String>,
    pub url_static_preview: Option<String>,
    pub permalink: Option<String>,
    pub channels: Option<Vec<String>>,
    pub groups: Option<Vec<String>>,
    pub ims: Option<Vec<String>>,
}

impl SlackFile {
    pub fn display_title(&self) -> &str {
        self.title
            .as_deref()
            .or(self.name.as_deref())
            .or(self.id.as_deref())
            .unwrap_or("File")
    }

    pub fn is_image(&self) -> bool {
        self.is_declared_image() || self.preview_url().is_some()
    }

    pub(crate) fn is_video(&self) -> bool {
        if self.is_declared_image() || self.is_gif() {
            return false;
        }
        self.supported_media_kind() == Some("video")
            || self
                .mimetype
                .as_deref()
                .is_some_and(|mimetype| mimetype.starts_with("video/"))
            || self.thumb_video.is_some()
    }

    pub(crate) fn preview_candidates(&self) -> impl Iterator<Item = &str> {
        let slots: [Option<&str>; 10] = if self.is_video() {
            [
                self.url_static_preview.as_deref(),
                self.thumb_480.as_deref(),
                self.thumb_360.as_deref(),
                self.thumb_720.as_deref(),
                self.thumb_1024.as_deref(),
                self.thumb_160.as_deref(),
                self.thumb_80.as_deref(),
                self.thumb_64.as_deref(),
                self.thumb_video.as_deref(),
                None,
            ]
        } else if self.is_image() {
            [
                self.preview_url(),
                self.url_static_preview.as_deref(),
                self.thumb_1024.as_deref(),
                self.thumb_720.as_deref(),
                self.thumb_480.as_deref(),
                self.thumb_360.as_deref(),
                self.thumb_160.as_deref(),
                self.thumb_80.as_deref(),
                self.thumb_64.as_deref(),
                self.url_private.as_deref(),
            ]
        } else {
            [None; 10]
        };
        slots.into_iter().flatten()
    }

    pub fn preview_url(&self) -> Option<&str> {
        if self.is_gif() {
            return self
                .thumb_480_gif
                .as_deref()
                .or(self.thumb_360_gif.as_deref())
                .or(self.url_private.as_deref())
                .or(self.url_private_download.as_deref())
                .or(self.thumb_480.as_deref())
                .or(self.thumb_360.as_deref())
                .or(self.thumb_160.as_deref())
                .or(self.thumb_80.as_deref())
                .or(self.thumb_64.as_deref());
        }
        self.url_static_preview
            .as_deref()
            .or(self.thumb_480.as_deref())
            .or(self.thumb_360.as_deref())
            .or(self.thumb_720.as_deref())
            .or(self.thumb_1024.as_deref())
            .or(self.thumb_160.as_deref())
            .or(self.thumb_80.as_deref())
            .or(self.thumb_64.as_deref())
            .or_else(|| {
                self.is_declared_image()
                    .then_some(self.url_private.as_deref())
                    .flatten()
            })
    }

    pub fn video_preview_url(&self) -> Option<&str> {
        self.preview_url()
            .or(self.thumb_video.as_deref())
            .or(self.url_private.as_deref())
    }

    fn is_declared_image(&self) -> bool {
        self.mimetype
            .as_deref()
            .is_some_and(|mimetype| mimetype.starts_with("image/"))
            || self.filetype.as_deref().map(str::trim).is_some_and(|ft| {
                ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "svg"]
                    .iter()
                    .any(|candidate| ft.eq_ignore_ascii_case(candidate))
            })
    }

    fn is_declared_video_filetype(&self) -> bool {
        self.filetype.as_deref().map(str::trim).is_some_and(|ft| {
            ["mp4", "webm", "ogv", "ogg", "mov", "mkv"]
                .iter()
                .any(|candidate| ft.eq_ignore_ascii_case(candidate))
        })
    }

    fn is_gif(&self) -> bool {
        self.mimetype
            .as_deref()
            .is_some_and(|mimetype| mimetype.eq_ignore_ascii_case("image/gif"))
            || self
                .filetype
                .as_deref()
                .is_some_and(|filetype| filetype.eq_ignore_ascii_case("gif"))
    }

    pub fn detail_label(&self) -> String {
        let mut parts = Vec::new();

        if let Some(kind) = self
            .pretty_type
            .as_deref()
            .or(self.filetype.as_deref())
            .filter(|kind| !kind.trim().is_empty())
        {
            parts.push(kind.to_string());
        }

        if let Some(size) = self.size {
            parts.push(file_size_label(size));
        }

        parts.join(" - ")
    }

    pub fn link_url(&self) -> Option<&str> {
        self.permalink
            .as_deref()
            .or(self.url_private.as_deref())
            .or(self.url_private_download.as_deref())
    }

    pub fn download_url(&self) -> Option<&str> {
        self.url_private_download
            .as_deref()
            .or(self.url_private.as_deref())
    }

    pub fn supported_media_kind(&self) -> Option<&'static str> {
        if let Some(mime) = self.mimetype.as_deref() {
            if mime.starts_with("image/") {
                Some("image")
            } else if matches!(
                mime,
                "video/mp4" | "video/webm" | "video/ogg" | "video/quicktime" | "video/x-matroska"
            ) {
                Some("video")
            } else {
                None
            }
        } else if self.is_declared_image() {
            Some("image")
        } else if self.is_declared_video_filetype() {
            Some("video")
        } else {
            None
        }
    }

    pub fn media_url(&self) -> Option<&str> {
        match self.supported_media_kind()? {
            "image" => self
                .url_private_download
                .as_deref()
                .or(self.url_private.as_deref())
                .or_else(|| self.preview_url()),
            "video" => self
                .url_private_download
                .as_deref()
                .or(self.url_private.as_deref()),
            _ => None,
        }
    }
}

fn file_size_label(size: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;

    let size = size as f64;
    if size >= GIB {
        format!("{:.1} GB", size / GIB)
    } else if size >= MIB {
        format!("{:.1} MB", size / MIB)
    } else if size >= KIB {
        format!("{:.1} KB", size / KIB)
    } else {
        format!("{} B", size as u64)
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn slack_value_has_content(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(value) => !value.trim().is_empty(),
        Value::Array(values) => !values.is_empty(),
        Value::Object(values) => !values.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackIcons {
    pub emoji: Option<String>,
    pub image_36: Option<String>,
    pub image_48: Option<String>,
    pub image_72: Option<String>,
}

impl SlackIcons {
    pub fn image_url(&self) -> Option<&str> {
        non_empty(self.image_72.as_deref())
            .or_else(|| non_empty(self.image_48.as_deref()))
            .or_else(|| non_empty(self.image_36.as_deref()))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackBotProfile {
    pub id: Option<String>,
    pub app_id: Option<String>,
    pub user_id: Option<String>,
    pub name: Option<String>,
    pub deleted: Option<bool>,
    pub updated: Option<u64>,
    pub team_id: Option<String>,
    pub icons: Option<SlackIcons>,
}

/// Slackbot's user id, the same in every workspace. Its picture stands in
/// for an app message that has none of its own.
pub(crate) const SLACKBOT_USER_ID: &str = "USLACKBOT";

pub(crate) fn valid_bot_id(id: &str) -> bool {
    id.starts_with('B')
        && (2..=64).contains(&id.len())
        && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

impl SlackBotProfile {
    pub fn display_name(&self) -> Option<&str> {
        non_empty(self.name.as_deref())
    }

    pub fn avatar_url(&self) -> Option<&str> {
        self.icons.as_ref().and_then(SlackIcons::image_url)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackAttachmentField {
    pub title: Option<String>,
    pub value: Option<String>,
    pub short: Option<bool>,
}

impl SlackAttachmentField {
    fn visible_text(&self) -> Option<String> {
        let title = non_empty(self.title.as_deref());
        let value = non_empty(self.value.as_deref());
        match (title, value) {
            (Some(title), Some(value)) => Some(format!("{title}: {value}")),
            (Some(title), None) => Some(title.to_string()),
            (None, Some(value)) => Some(value.to_string()),
            (None, None) => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackAttachmentActionOption {
    pub text: Option<String>,
    pub value: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackAttachmentActionConfirm {
    pub title: Option<String>,
    pub text: Option<String>,
    pub ok_text: Option<String>,
    pub dismiss_text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackAttachmentAction {
    pub id: Option<String>,
    pub name: Option<String>,
    pub text: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub style: Option<String>,
    pub value: Option<String>,
    pub url: Option<String>,
    pub data_source: Option<String>,
    pub options: Option<Vec<SlackAttachmentActionOption>>,
    pub selected_options: Option<Vec<SlackAttachmentActionOption>>,
    pub min_query_length: Option<u64>,
    pub confirm: Option<SlackAttachmentActionConfirm>,
}

impl SlackAttachmentAction {
    pub fn label(&self) -> Option<&str> {
        non_empty(self.text.as_deref()).or_else(|| non_empty(self.name.as_deref()))
    }
}

fn deserialize_flexible_slack_ts<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum FlexibleTs {
        String(String),
        Integer(i64),
        Float(f64),
    }

    match Option::<FlexibleTs>::deserialize(deserializer)? {
        Some(FlexibleTs::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(FlexibleTs::Integer(n)) => Ok(Some(n.to_string())),
        Some(FlexibleTs::Float(f)) => Ok(Some(f.to_string())),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackAttachment {
    pub id: Option<u64>,
    pub blocks: Option<Value>,
    pub fallback: Option<String>,
    pub color: Option<String>,
    pub pretext: Option<String>,
    pub author_name: Option<String>,
    pub author_link: Option<String>,
    pub author_icon: Option<String>,
    pub author_id: Option<String>,
    pub author_subname: Option<String>,
    pub channel_id: Option<String>,
    pub channel_team: Option<String>,
    #[serde(default)]
    pub is_msg_unfurl: Option<bool>,
    #[serde(default)]
    pub is_reply_unfurl: Option<bool>,
    #[serde(default)]
    pub is_share: Option<bool>,
    #[serde(default)]
    pub files: Option<Vec<SlackFile>>,
    pub from_url: Option<String>,
    pub original_url: Option<String>,
    pub title: Option<String>,
    pub title_link: Option<String>,
    pub text: Option<String>,
    pub fields: Option<Vec<SlackAttachmentField>>,
    pub image_url: Option<String>,
    pub thumb_url: Option<String>,
    #[serde(default)]
    pub image_width: Option<u32>,
    #[serde(default)]
    pub image_height: Option<u32>,
    #[serde(default)]
    pub is_animated: Option<bool>,
    pub footer: Option<String>,
    pub footer_icon: Option<String>,
    #[serde(default, deserialize_with = "deserialize_flexible_slack_ts")]
    pub ts: Option<String>,
    pub callback_id: Option<String>,
    pub actions: Option<Vec<SlackAttachmentAction>>,
}

impl SlackAttachment {
    pub fn is_quote_unfurl(&self) -> bool {
        self.is_msg_unfurl == Some(true)
            || self.is_reply_unfurl == Some(true)
            || self.is_share == Some(true)
            || (self.channel_id.is_some() && self.ts.is_some())
    }

    /// Text represented by the attachment's non-interactive visual content.
    ///
    /// Slack's `fallback` is used only when no structured text is available,
    /// avoiding duplicate content for assistive technology and notifications.
    pub fn visible_text(&self) -> String {
        let mut parts = [
            self.pretext.as_deref(),
            self.author_name.as_deref(),
            self.title.as_deref(),
            self.text.as_deref(),
        ]
        .into_iter()
        .filter_map(non_empty)
        .map(ToString::to_string)
        .collect::<Vec<_>>();

        parts.extend(
            self.fields
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter_map(SlackAttachmentField::visible_text),
        );
        if let Some(footer) = non_empty(self.footer.as_deref()) {
            parts.push(footer.to_string());
        }
        if parts.is_empty() {
            if self.is_quote_unfurl() && self.files.as_ref().is_some_and(|files| !files.is_empty())
            {
                String::new()
            } else {
                non_empty(self.fallback.as_deref())
                    .unwrap_or_default()
                    .to_string()
            }
        } else {
            parts.join("\n")
        }
    }

    pub fn accessible_text(&self) -> String {
        let mut parts = Vec::new();
        let visible = self.visible_text();
        if !visible.is_empty() {
            parts.push(visible);
        }
        if self.is_quote_unfurl() {
            parts.extend(
                self.files
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|file| non_empty(Some(file.display_title())))
                    .map(ToString::to_string),
            );
        }
        parts.extend(
            self.actions
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter_map(SlackAttachmentAction::label)
                .map(ToString::to_string),
        );
        parts.join("\n")
    }

    fn has_quote_content(&self) -> bool {
        self.files.as_ref().is_some_and(|files| !files.is_empty())
            || self.blocks.as_ref().is_some_and(slack_value_has_content)
            || non_empty(self.author_name.as_deref()).is_some()
            || non_empty(self.author_subname.as_deref()).is_some()
            || non_empty(self.author_id.as_deref()).is_some()
            || non_empty(self.channel_id.as_deref()).is_some()
            || non_empty(self.original_url.as_deref()).is_some()
            || non_empty(self.from_url.as_deref()).is_some()
            || non_empty(self.footer.as_deref()).is_some()
    }

    pub fn has_visible_content(&self) -> bool {
        !self.visible_text().is_empty()
            || non_empty(self.image_url.as_deref()).is_some()
            || non_empty(self.thumb_url.as_deref()).is_some()
            || (self.is_quote_unfurl() && self.has_quote_content())
            || self.actions.as_ref().is_some_and(|actions| {
                actions.iter().any(|action| {
                    action.label().is_some() || non_empty(action.url.as_deref()).is_some()
                })
            })
    }
}

#[derive(Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(not(test), derive(Clone))]
pub struct SlackMessage {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub subtype: Option<String>,
    pub user: Option<String>,
    pub username: Option<String>,
    pub text: Option<String>,
    pub ts: String,
    #[serde(default)]
    pub client_msg_id: Option<String>,
    pub thread_ts: Option<String>,
    pub reply_count: Option<u64>,
    #[serde(default)]
    pub reply_users: Option<Vec<String>>,
    #[serde(default)]
    pub latest_reply: Option<String>,
    #[serde(default)]
    pub subscribed: Option<bool>,
    /// Thread roots only: the user's server-side read position in the thread.
    #[serde(default)]
    pub last_read: Option<String>,
    pub is_starred: Option<bool>,
    #[serde(default)]
    pub is_thread_broadcast: Option<bool>,
    pub edited: Option<SlackMessageEdit>,
    pub reactions: Option<Vec<SlackReaction>>,
    pub files: Option<Vec<SlackFile>>,
    pub blocks: Option<Value>,
    pub attachments: Option<Vec<SlackAttachment>>,
    pub bot_id: Option<String>,
    pub app_id: Option<String>,
    pub bot_profile: Option<SlackBotProfile>,
    pub icons: Option<SlackIcons>,
    #[serde(default)]
    pub is_ephemeral: Option<bool>,
    #[serde(default)]
    pub author: MessageAuthor,
    #[serde(default)]
    pub document: MessageDocument,
    #[serde(default)]
    pub content_version: u16,
    #[serde(default)]
    pub no_notifications: Option<bool>,
    #[serde(default, skip_serializing)]
    pub room: Option<Box<SlackHuddleRoom>>,
    #[serde(default)]
    pub call: Option<Value>,
    #[serde(default)]
    pub call_id: Option<String>,
}

impl std::fmt::Debug for SlackMessage {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SlackMessage")
            .field("kind", &self.kind)
            .field("subtype", &self.subtype)
            .field("ts", &self.ts)
            .field("thread_ts", &self.thread_ts)
            .field("content_version", &self.content_version)
            .field("author_kind", &self.author_key())
            .field("message_node_count", &self.document.nodes().len())
            .field("file_count", &self.files.as_ref().map(Vec::len))
            .field("reaction_count", &self.reactions.as_ref().map(Vec::len))
            .finish_non_exhaustive()
    }
}

impl SlackMessage {
    fn synthesize_call_node(&self) -> Option<MessageNode> {
        let call_join_url = self.call.as_ref().and_then(|call| {
            call.get("v1")
                .and_then(|v1| v1.get("join_url"))
                .and_then(Value::as_str)
                .or_else(|| call.get("join_url").and_then(Value::as_str))
                .or_else(|| {
                    call.get("v1")
                        .and_then(|v1| v1.get("desktop_app_join_url"))
                        .and_then(Value::as_str)
                })
                .or_else(|| call.get("desktop_app_join_url").and_then(Value::as_str))
        });

        let room_join_url = self.room.as_ref().and_then(|room| {
            room.huddle_link
                .as_deref()
                .or_else(|| room.extra.get("join_url").and_then(Value::as_str))
                .or_else(|| {
                    room.extra
                        .get("desktop_app_join_url")
                        .and_then(Value::as_str)
                })
                .or_else(|| {
                    room.extra
                        .get("v1")
                        .and_then(|v1| v1.get("join_url"))
                        .and_then(Value::as_str)
                })
        });

        let join_url = call_join_url.or(room_join_url)?;

        let call_name = self
            .call
            .as_ref()
            .and_then(|c| {
                c.get("v1")
                    .and_then(|v1| v1.get("name"))
                    .and_then(Value::as_str)
                    .or_else(|| c.get("name").and_then(Value::as_str))
            })
            .or_else(|| self.room.as_ref().and_then(|r| r.name.as_deref()))
            .filter(|n| !n.trim().is_empty());

        let is_teams = call_name.is_some_and(|n| n.to_lowercase().contains("teams"))
            || self
                .username
                .as_deref()
                .is_some_and(|u| u.to_lowercase().contains("teams"))
            || join_url.contains("teams.microsoft.com")
            || join_url.starts_with("msteams:");

        let default_name = if is_teams {
            "Microsoft Teams Meeting"
        } else {
            "Call"
        };
        let name = call_name.unwrap_or(default_name);

        Some(MessageNode::Section {
            text: Some(format!("*{name}*")),
            fields: Vec::new(),
            accessory: Some(crate::rich_message::MessageAccessory::Control(
                crate::rich_message::MessageControl::presentation(
                    "Join".to_string(),
                    Some(join_url.to_string()),
                    false,
                ),
            )),
        })
    }

    pub(crate) fn refresh_canonical_content(&mut self) {
        self.author =
            if self.bot_id.is_some() || self.app_id.is_some() || self.bot_profile.is_some() {
                MessageAuthor::App {
                    app_id: self.app_id.clone().or_else(|| {
                        self.bot_profile
                            .as_ref()
                            .and_then(|profile| profile.app_id.clone())
                    }),
                    bot_id: self.bot_id.clone().or_else(|| {
                        self.bot_profile
                            .as_ref()
                            .and_then(|profile| profile.id.clone())
                    }),
                    display_name: non_empty(self.username.as_deref())
                        .or_else(|| {
                            self.bot_profile
                                .as_ref()
                                .and_then(SlackBotProfile::display_name)
                        })
                        .unwrap_or("Slack app")
                        .to_string(),
                    avatar_url: self.avatar_url().map(ToString::to_string),
                    icon_emoji: self.icon_emoji().map(ToString::to_string),
                }
            } else if let Some(user_id) = non_empty(self.user.as_deref()) {
                MessageAuthor::User {
                    user_id: user_id.to_string(),
                }
            } else if let Some(display_name) = non_empty(self.username.as_deref()) {
                MessageAuthor::Unknown {
                    display_name: display_name.to_string(),
                }
            } else {
                MessageAuthor::default()
            };

        let mut nodes = Vec::new();
        if let Some(blocks) = self.blocks.as_ref() {
            nodes.extend(
                crate::rich_message_normalize::normalize_blocks_with_files(
                    blocks,
                    "Choose an option",
                    "More actions",
                    self.files.as_deref().unwrap_or_default(),
                )
                .into_nodes(),
            );
        }
        nodes.extend(
            crate::rich_message_normalize::normalize_attachments(
                self.attachments.as_deref().unwrap_or_default(),
                self.files.as_deref().unwrap_or_default(),
            )
            .into_nodes(),
        );
        if !nodes.iter().any(|node| {
            matches!(
                node,
                MessageNode::Control(_)
                    | MessageNode::Actions(_)
                    | MessageNode::Section {
                        accessory: Some(_),
                        ..
                    }
            )
        }) {
            if let Some(call_node) = self.synthesize_call_node() {
                if nodes.is_empty() {
                    if let Some(text) = non_empty(self.text.as_deref()) {
                        nodes.push(MessageNode::Text(text.to_string()));
                    }
                }
                nodes.push(call_node);
            }
        }
        self.document = MessageDocument::new(
            nodes,
            non_empty(self.text.as_deref()).map(ToString::to_string),
        );
        self.content_version = MESSAGE_CONTENT_VERSION;
    }

    pub(crate) fn discard_wire_content(&mut self) {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            self.blocks = None;
            self.attachments = None;
            self.bot_id = None;
            self.app_id = None;
            self.bot_profile = None;
            self.icons = None;
            self.username = None;
        }
    }

    /// Whether both messages render the same: equal apart from the wire
    /// content `discard_wire_content` drops, which current `author` and
    /// `document` already capture. Cached copies lack it, fresh ones do not.
    pub(crate) fn renders_same(&self, other: &Self) -> bool {
        if self.content_version != MESSAGE_CONTENT_VERSION
            || other.content_version != MESSAGE_CONTENT_VERSION
        {
            return self == other;
        }
        let Self {
            kind,
            subtype,
            user,
            username: _,
            text,
            ts,
            client_msg_id,
            thread_ts,
            reply_count,
            reply_users,
            latest_reply,
            subscribed,
            last_read,
            is_starred,
            is_thread_broadcast,
            edited,
            reactions,
            files,
            blocks: _,
            attachments: _,
            bot_id: _,
            app_id: _,
            bot_profile: _,
            icons: _,
            is_ephemeral,
            author,
            document,
            content_version: _,
            no_notifications,
            room,
            call,
            call_id,
        } = self;
        *kind == other.kind
            && *subtype == other.subtype
            && *user == other.user
            && *text == other.text
            && *ts == other.ts
            && *client_msg_id == other.client_msg_id
            && *thread_ts == other.thread_ts
            && *reply_count == other.reply_count
            && *reply_users == other.reply_users
            && *latest_reply == other.latest_reply
            && *subscribed == other.subscribed
            && *last_read == other.last_read
            && *is_starred == other.is_starred
            && *is_thread_broadcast == other.is_thread_broadcast
            && *edited == other.edited
            && *reactions == other.reactions
            && *files == other.files
            && *is_ephemeral == other.is_ephemeral
            && *author == other.author
            && *document == other.document
            && *no_notifications == other.no_notifications
            && *room == other.room
            && *call == other.call
            && *call_id == other.call_id
    }

    /// Returns the root timestamp when this message is a reply in a thread.
    ///
    /// Slack may set `thread_ts` to the message's own timestamp for a thread
    /// root, so only a different non-empty timestamp identifies a reply.
    pub fn thread_root_ts(&self) -> Option<&str> {
        self.thread_ts
            .as_deref()
            .filter(|thread_ts| !thread_ts.is_empty() && *thread_ts != self.ts)
    }

    pub fn is_thread_reply(&self) -> bool {
        self.thread_root_ts().is_some()
    }

    /// Normal replies stay in their thread. Slack's explicit
    /// `thread_broadcast` subtype is the exception and is also shown in the
    /// channel timeline.
    pub fn belongs_in_channel_timeline(&self) -> bool {
        !self.is_thread_reply()
            || matches!(
                self.subtype.as_deref(),
                Some("thread_broadcast" | "reply_broadcast")
            )
    }

    pub fn belongs_to_thread(&self, thread_ts: &str) -> bool {
        self.ts == thread_ts || self.thread_root_ts() == Some(thread_ts)
    }

    /// Older cached messages retain the canonical bot ID but no wire profile.
    pub(crate) fn missing_bot_name_id(&self) -> Option<&str> {
        match &self.author {
            MessageAuthor::App {
                bot_id: Some(id),
                display_name,
                ..
            } if (display_name.trim().is_empty() || display_name == "Slack app")
                && valid_bot_id(id) =>
            {
                Some(id)
            }
            _ => None,
        }
    }

    pub fn author_label(&self) -> String {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return self.author.display_name().to_string();
        }
        non_empty(self.username.as_deref())
            .or_else(|| {
                self.bot_profile
                    .as_ref()
                    .and_then(SlackBotProfile::display_name)
            })
            .or_else(|| non_empty(self.user.as_deref()))
            .map(ToString::to_string)
            .unwrap_or_else(|| "Slack".to_string())
    }

    pub fn author_user_id(&self) -> Option<&str> {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return self.author.user_id();
        }
        if self.bot_id.is_some() || self.app_id.is_some() || self.bot_profile.is_some() {
            return None;
        }
        non_empty(self.user.as_deref())
    }

    /// Whether `user_id` wrote this message and may edit its text.
    pub(crate) fn editable_by(&self, user_id: Option<&str>) -> bool {
        self.deletable_by(user_id)
            && matches!(self.subtype.as_deref(), None | Some("me_message"))
            && !self.body_text().trim().is_empty()
    }

    /// Whether `user_id` wrote this message and may delete it. Joins, topic
    /// changes and other system messages name a user but are not theirs, and
    /// ephemeral ones do not exist on the server.
    pub(crate) fn deletable_by(&self, user_id: Option<&str>) -> bool {
        user_id.is_some()
            && self.author_user_id() == user_id
            && self.is_ephemeral != Some(true)
            && !self.ts.trim().is_empty()
            && matches!(
                self.subtype.as_deref(),
                None | Some("me_message" | "file_share" | "thread_broadcast" | "reply_broadcast")
            )
    }

    /// What replaces this message once deleted: a root with replies stays as
    /// a placeholder that keeps its thread, anything else disappears.
    pub(crate) fn deleted_placeholder(&self) -> Option<Self> {
        if self.is_thread_reply() || self.reply_count.unwrap_or_default() == 0 {
            return None;
        }
        let mut placeholder = Self {
            kind: self.kind.clone(),
            subtype: Some("tombstone".to_string()),
            user: Some(SLACKBOT_USER_ID.to_string()),
            text: Some("This message was deleted.".to_string()),
            ts: self.ts.clone(),
            thread_ts: self.thread_ts.clone(),
            reply_count: self.reply_count,
            reply_users: self.reply_users.clone(),
            latest_reply: self.latest_reply.clone(),
            subscribed: self.subscribed,
            last_read: self.last_read.clone(),
            ..Self::default()
        };
        placeholder.refresh_canonical_content();
        Some(placeholder)
    }

    /// The `user` carried by an app-authored message.
    ///
    /// Slash-command integrations such as `/giphy` post through a bot but
    /// keep the invoking person in `user`, and Slack heads those messages
    /// with that person. Modern bots put their own bot user there instead,
    /// so only a renderer that knows which users are people may promote this
    /// id to the displayed author.
    pub fn app_invoking_user_id(&self) -> Option<&str> {
        match self.author {
            MessageAuthor::App { .. } => non_empty(self.user.as_deref()),
            MessageAuthor::User { .. } | MessageAuthor::Unknown { .. } => None,
        }
    }

    /// The canonical content document for rendering.
    ///
    /// Current messages carry it already; legacy-version messages (built
    /// in-process from raw wire fields) are normalized on demand.
    pub(crate) fn rendered_document(&self) -> std::borrow::Cow<'_, MessageDocument> {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return std::borrow::Cow::Borrowed(&self.document);
        }
        let mut normalized = self.clone();
        normalized.refresh_canonical_content();
        std::borrow::Cow::Owned(normalized.document)
    }

    /// True when `file` is already shown as a direct image node of `nodes`
    /// (without descending into nested quotes), so renderers can skip the
    /// duplicate file card within that scope.
    pub(crate) fn nodes_render_file(nodes: &[MessageNode], file: &SlackFile) -> bool {
        crate::rich_message::any_scope_image_url(nodes, |node_url| {
            [
                file.url_private.as_deref(),
                file.url_private_download.as_deref(),
                file.url_static_preview.as_deref(),
                file.thumb_480_gif.as_deref(),
                file.thumb_360_gif.as_deref(),
                file.thumb_480.as_deref(),
                file.thumb_360.as_deref(),
                file.thumb_720.as_deref(),
                file.thumb_1024.as_deref(),
                file.thumb_160.as_deref(),
                file.thumb_80.as_deref(),
                file.thumb_64.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|file_url| file_url == node_url)
        })
    }

    /// True when `file` is already shown as a top-level image node of
    /// `document`, so renderers can skip the duplicate file card.
    pub(crate) fn document_renders_file(document: &MessageDocument, file: &SlackFile) -> bool {
        Self::nodes_render_file(document.nodes(), file)
    }

    /// All files displayed on this message: top-level files followed by files
    /// carried on quoted or forwarded message attachments.
    pub(crate) fn display_files(&self) -> impl Iterator<Item = &SlackFile> + '_ {
        let canonical_quotes = (self.content_version == MESSAGE_CONTENT_VERSION)
            .then(|| self.document.quote_files())
            .into_iter()
            .flatten();
        let wire_quotes = (self.content_version != MESSAGE_CONTENT_VERSION)
            .then(|| {
                self.attachments
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter(|attachment| attachment.is_quote_unfurl())
                    .flat_map(|attachment| attachment.files.as_deref().unwrap_or_default())
            })
            .into_iter()
            .flatten();
        self.files
            .as_deref()
            .unwrap_or_default()
            .iter()
            .chain(canonical_quotes)
            .chain(wire_quotes)
    }

    pub fn author_key(&self) -> String {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return match &self.author {
                MessageAuthor::User { user_id } => format!("user:{user_id}"),
                MessageAuthor::App {
                    app_id,
                    bot_id,
                    display_name,
                    ..
                } => app_id
                    .as_deref()
                    .map(|id| format!("app:{id}"))
                    .or_else(|| bot_id.as_deref().map(|id| format!("bot:{id}")))
                    .unwrap_or_else(|| format!("app-label:{display_name}")),
                MessageAuthor::Unknown { display_name } => {
                    format!("unknown:{display_name}")
                }
            };
        }
        self.bot_id
            .as_deref()
            .map(|id| format!("bot:{id}"))
            .or_else(|| self.app_id.as_deref().map(|id| format!("app:{id}")))
            .or_else(|| {
                self.user
                    .as_deref()
                    .filter(|id| !id.is_empty())
                    .map(|id| format!("user:{id}"))
            })
            .unwrap_or_else(|| format!("label:{}", self.author_label()))
    }

    pub fn avatar_url(&self) -> Option<&str> {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return self.author.avatar_url();
        }
        self.icons
            .as_ref()
            .and_then(SlackIcons::image_url)
            .or_else(|| {
                self.bot_profile
                    .as_ref()
                    .and_then(SlackBotProfile::avatar_url)
            })
    }

    /// Slack sometimes sends only a bot ID, especially for app replies.
    /// Keep a stable cache key even when no profile was embedded.
    pub(crate) fn bot_avatar_key(&self) -> Option<String> {
        if self.avatar_url().is_some() || self.icon_emoji().is_some() {
            return None;
        }
        let id = self.author.bot_id().or(self.bot_id.as_deref())?;
        valid_bot_id(id).then(|| format!("bot-avatar:{id}"))
    }

    /// An app or bot message without a picture of its own. Its row shows
    /// the looked-up bot icon when there is one, else Slackbot's picture.
    pub(crate) fn lacks_app_avatar(&self) -> bool {
        self.avatar_url().is_none()
            && (matches!(self.author, MessageAuthor::App { .. }) || self.bot_id.is_some())
    }

    pub fn icon_emoji(&self) -> Option<&str> {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return self.author.icon_emoji();
        }
        self.icons
            .as_ref()
            .and_then(|icons| non_empty(icons.emoji.as_deref()))
            .or_else(|| {
                self.bot_profile
                    .as_ref()
                    .and_then(|profile| profile.icons.as_ref())
                    .and_then(|icons| non_empty(icons.emoji.as_deref()))
            })
    }

    pub fn body_text(&self) -> String {
        self.text.clone().unwrap_or_default()
    }

    /// Text that can be presented without interpreting Block Kit.
    ///
    /// Renderers may provide richer Block Kit output, while this helper keeps
    /// cache consumers, notifications, and accessibility fallbacks consistent.
    pub fn visible_text(&self) -> String {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return self.document.visible_text();
        }
        let mut parts = non_empty(self.text.as_deref())
            .map(ToString::to_string)
            .into_iter()
            .collect::<Vec<_>>();
        parts.extend(
            self.attachments
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(SlackAttachment::visible_text)
                .filter(|text| !text.is_empty()),
        );
        parts.join("\n")
    }

    pub fn accessible_text(&self) -> String {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            let mut parts = Vec::new();
            let doc_text = self.document.accessible_text();
            if !doc_text.is_empty() {
                parts.push(doc_text);
            }
            parts.extend(
                self.files
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter(|file| !Self::document_renders_file(&self.document, file))
                    .filter_map(|file| non_empty(Some(file.display_title())))
                    .map(ToString::to_string),
            );
            return parts.join("\n");
        }
        let mut parts = non_empty(self.text.as_deref())
            .map(ToString::to_string)
            .into_iter()
            .collect::<Vec<_>>();
        parts.extend(
            self.attachments
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(SlackAttachment::accessible_text)
                .filter(|text| !text.is_empty()),
        );
        parts.extend(
            self.files
                .as_deref()
                .unwrap_or_default()
                .iter()
                .filter_map(|file| non_empty(Some(file.display_title())))
                .map(ToString::to_string),
        );
        parts.join("\n")
    }

    pub fn has_visible_content(&self) -> bool {
        if self.content_version == MESSAGE_CONTENT_VERSION {
            return self.document.has_visible_content()
                || self.files.as_ref().is_some_and(|files| !files.is_empty());
        }
        non_empty(self.text.as_deref()).is_some()
            || self.files.as_ref().is_some_and(|files| !files.is_empty())
            || self.blocks.as_ref().is_some_and(slack_value_has_content)
            || self.attachments.as_ref().is_some_and(|attachments| {
                attachments.iter().any(SlackAttachment::has_visible_content)
            })
    }

    pub fn has_thread(&self) -> bool {
        self.reply_count.unwrap_or_default() > 0
    }

    pub fn is_notification_worthy(&self) -> bool {
        if self.no_notifications.unwrap_or(false)
            || matches!(
                self.subtype.as_deref(),
                Some(
                    "channel_archive"
                        | "channel_join"
                        | "channel_leave"
                        | "channel_name"
                        | "channel_purpose"
                        | "channel_topic"
                        | "channel_unarchive"
                        | "group_archive"
                        | "group_join"
                        | "group_leave"
                        | "group_name"
                        | "group_purpose"
                        | "group_topic"
                        | "group_unarchive"
                        | "huddle_thread"
                )
            )
        {
            return false;
        }

        self.has_visible_content()
    }

    pub fn latest_ts<'a>(messages: impl Iterator<Item = &'a SlackMessage>) -> Option<String> {
        messages
            .filter(|message| !message.ts.is_empty())
            .map(|message| message.ts.clone())
            .max()
    }

    pub fn user_reacted(&self, reaction_name: &str, user_id: Option<&str>) -> bool {
        let Some(user_id) = user_id else {
            return false;
        };

        let is_same_reaction = |name: &str| {
            name == reaction_name
                || matches!(
                    (name, reaction_name),
                    ("thumbsup", "+1")
                        | ("+1", "thumbsup")
                        | ("thumbsdown", "-1")
                        | ("-1", "thumbsdown")
                )
        };

        self.reactions
            .as_ref()
            .into_iter()
            .flatten()
            .any(|reaction| {
                reaction.name.as_deref().is_some_and(is_same_reaction)
                    && reaction
                        .users
                        .as_ref()
                        .is_some_and(|users| users.iter().any(|user| user == user_id))
            })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackMessageEdit {
    pub user: Option<String>,
    pub ts: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackReaction {
    pub name: Option<String>,
    pub count: Option<u64>,
    pub users: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchMatch {
    pub channel: Option<SlackSearchChannel>,
    pub user: Option<String>,
    pub username: Option<String>,
    pub text: Option<String>,
    pub ts: Option<String>,
    pub thread_ts: Option<String>,
    pub permalink: Option<String>,
}

impl SearchMatch {
    pub fn message_location(&self) -> Option<SearchMessageLocation> {
        let permalink_thread_ts = self.permalink.as_deref().and_then(permalink_thread_ts);
        SearchMessageLocation::new(
            self.channel.as_ref()?.id.as_deref()?,
            self.ts.as_deref()?,
            self.thread_ts.as_deref().or(permalink_thread_ts.as_deref()),
        )
    }
}

/// Slack timestamp from a link: `1700000002.000200`, or the permalink form
/// with the dot dropped (`1700000002000200`, optionally `p`-prefixed).
pub(crate) fn slack_ts_from_link(value: &str) -> Option<String> {
    let value = value.strip_prefix('p').unwrap_or(value);
    let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    if let Some((seconds, fraction)) = value.split_once('.') {
        return (digits(seconds) && digits(fraction)).then(|| value.to_string());
    }
    if value.len() <= 6 || !digits(value) {
        return None;
    }
    let (seconds, fraction) = value.split_at(value.len() - 6);
    Some(format!("{seconds}.{fraction}"))
}

/// `search.messages` matches omit `thread_ts`; a reply's permalink carries
/// it as the `thread_ts` query parameter instead.
fn permalink_thread_ts(permalink: &str) -> Option<String> {
    url::Url::parse(permalink)
        .ok()?
        .query_pairs()
        .find(|(key, _)| key == "thread_ts")
        .map(|(_, value)| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMessageLocation {
    channel_id: String,
    message_ts: String,
    thread_ts: Option<String>,
}

impl SearchMessageLocation {
    pub fn new(channel_id: &str, message_ts: &str, thread_ts: Option<&str>) -> Option<Self> {
        let channel_id = channel_id.trim();
        let message_ts = message_ts.trim();
        if channel_id.is_empty() || message_ts.is_empty() {
            return None;
        }
        let thread_ts = thread_ts
            .map(str::trim)
            .filter(|thread_ts| !thread_ts.is_empty() && *thread_ts != message_ts)
            .map(ToString::to_string);

        Some(Self {
            channel_id: channel_id.to_string(),
            message_ts: message_ts.to_string(),
            thread_ts,
        })
    }

    /// Message a Slack permalink points at, e.g.
    /// `https://acme.slack.com/archives/C1/p1700000002000200?thread_ts=1700000001.000100`.
    /// Non-Slack hosts and links to anything but a message yield `None`; the
    /// caller decides whether the conversation belongs to this workspace.
    pub fn from_permalink(permalink: &str) -> Option<Self> {
        let link = url::Url::parse(permalink).ok()?;
        let host = link.host_str()?.to_ascii_lowercase();
        if link.scheme() != "https" || !host.ends_with(".slack.com") {
            return None;
        }
        let mut segments = link.path_segments()?.filter(|segment| !segment.is_empty());
        let (Some("archives"), Some(channel_id), Some(message), None) = (
            segments.next(),
            segments.next(),
            segments.next(),
            segments.next(),
        ) else {
            return None;
        };
        if !channel_id.starts_with(['C', 'G', 'D'])
            || !channel_id.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return None;
        }
        let message_ts = slack_ts_from_link(message.strip_prefix('p')?)?;
        Self::new(
            channel_id,
            &message_ts,
            permalink_thread_ts(permalink).as_deref(),
        )
    }

    /// Message a `conduit://message?channel=..&ts=..[&thread_ts=..]` link
    /// points at, as rich text message mentions render.
    pub fn from_message_target_url(url: &str) -> Option<Self> {
        let link = url::Url::parse(url).ok()?;
        if link.scheme() != "conduit" || link.host_str() != Some("message") {
            return None;
        }
        let param = |name: &str| {
            link.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
        };
        Self::new(
            &param("channel")?,
            &param("ts")?,
            param("thread_ts").as_deref(),
        )
    }

    pub fn channel_id(&self) -> &str {
        &self.channel_id
    }

    pub fn message_ts(&self) -> &str {
        &self.message_ts
    }

    pub fn thread_ts(&self) -> Option<&str> {
        self.thread_ts.as_deref()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlackSearchChannel {
    pub id: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedItem {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub channel: Option<String>,
    pub group: Option<String>,
    pub message: Option<SlackMessage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackUser {
    pub id: Option<String>,
    pub name: Option<String>,
    pub real_name: Option<String>,
    pub deleted: Option<bool>,
    pub is_bot: Option<bool>,
    pub tz: Option<String>,
    pub tz_label: Option<String>,
    pub tz_offset: Option<i64>,
    pub profile: Option<SlackUserProfile>,
}

impl SlackUser {
    pub fn avatar_url(&self) -> Option<String> {
        let profile = self.profile.as_ref()?;
        profile
            .image_72
            .as_ref()
            .or(profile.image_192.as_ref())
            .or(profile.image_512.as_ref())
            .or(profile.image_original.as_ref())
            .filter(|url| !url.trim().is_empty())
            .cloned()
    }

    pub fn display_name(&self) -> Option<String> {
        self.profile
            .as_ref()
            .and_then(SlackUserProfile::display_name)
            .or_else(|| self.real_name.clone())
            .or_else(|| self.name.clone())
    }

    pub fn full_name(&self) -> Option<String> {
        self.profile
            .as_ref()
            .and_then(|profile| profile.real_name.clone())
            .or_else(|| self.real_name.clone())
            .filter(|name| !name.trim().is_empty())
    }

    pub fn direct_message_name(&self) -> Option<String> {
        let display_name = self.display_name();
        let full_name = self.full_name();
        match (display_name.as_deref(), full_name.as_deref()) {
            (None, None) => None,
            (display_name, full_name) => Some(direct_message_user_name(
                self.id.as_deref().unwrap_or_default(),
                display_name,
                full_name,
            )),
        }
    }

    /// Every human-readable identity Slack exposes for this user.
    ///
    /// The preferred display name remains the presentation label, while the
    /// other values allow people to be found by real name, normalized name,
    /// or Slack username.
    pub fn search_aliases(&self) -> Vec<String> {
        let profile = self.profile.as_ref();
        let candidates = [
            profile.and_then(|profile| profile.display_name.as_deref()),
            profile.and_then(|profile| profile.display_name_normalized.as_deref()),
            profile.and_then(|profile| profile.real_name.as_deref()),
            profile.and_then(|profile| profile.real_name_normalized.as_deref()),
            self.real_name.as_deref(),
            self.name.as_deref(),
        ];
        let mut aliases = Vec::new();
        for candidate in candidates.into_iter().flatten() {
            let candidate = candidate.trim();
            if !candidate.is_empty()
                && !aliases
                    .iter()
                    .any(|alias: &String| alias.eq_ignore_ascii_case(candidate))
            {
                aliases.push(candidate.to_string());
            }
        }
        aliases
    }

    pub fn status(&self) -> Option<SlackUserStatus> {
        self.profile.as_ref().and_then(SlackUserProfile::status)
    }
}

fn direct_message_user_name(
    user_id: &str,
    display_name: Option<&str>,
    full_name: Option<&str>,
) -> String {
    let display_name = display_name.map(str::trim).filter(|name| !name.is_empty());
    let full_name = full_name.map(str::trim).filter(|name| !name.is_empty());

    match (full_name, display_name) {
        (Some(full_name), Some(display_name)) if !full_name.eq_ignore_ascii_case(display_name) => {
            format!("{full_name} ({display_name})")
        }
        (Some(full_name), _) => full_name.to_string(),
        (None, Some(display_name)) => display_name.to_string(),
        (None, None) => format!("DM {user_id}"),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlackUserStatus {
    pub text: String,
    pub emoji: String,
    pub expiration: i64,
}

impl SlackUserStatus {
    pub fn active_at(&self, unix_seconds: i64) -> bool {
        (!self.text.trim().is_empty() || !self.emoji_name().is_empty())
            && (self.expiration <= 0 || self.expiration > unix_seconds)
    }

    pub fn emoji_name(&self) -> &str {
        self.emoji.trim().trim_matches(':')
    }

    pub fn accessible_text(&self) -> String {
        let text = self.text.trim();
        if text.is_empty() {
            self.emoji_name().replace(['_', '-'], " ")
        } else {
            text.to_string()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SlackUserGroup {
    pub id: String,
    pub handle: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub users: Vec<String>,
}

impl SlackUserGroup {
    pub fn mention_label(&self) -> String {
        self.handle
            .as_deref()
            .filter(|label| !label.trim().is_empty())
            .or(self.name.as_deref())
            .filter(|label| !label.trim().is_empty())
            .unwrap_or(&self.id)
            .trim()
            .trim_start_matches('@')
            .to_string()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackUserProfile {
    pub display_name: Option<String>,
    pub display_name_normalized: Option<String>,
    pub real_name: Option<String>,
    pub real_name_normalized: Option<String>,
    pub status_text: Option<String>,
    pub status_emoji: Option<String>,
    pub status_expiration: Option<i64>,
    pub title: Option<String>,
    pub phone: Option<String>,
    pub email: Option<String>,
    pub skype: Option<String>,
    pub pronouns: Option<String>,
    pub about: Option<String>,
    pub location: Option<String>,
    pub image_72: Option<String>,
    pub image_192: Option<String>,
    pub image_512: Option<String>,
    pub image_original: Option<String>,
    #[serde(default)]
    pub huddle_state: SlackHuddleState,
    pub huddle_state_call_id: Option<String>,
    pub huddle_state_channel_id: Option<String>,
    pub huddle_state_expiration_ts: Option<i64>,
    #[serde(default)]
    pub fields: HashMap<String, SlackProfileField>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SlackProfileField {
    pub value: Option<String>,
    pub alt: Option<String>,
    pub label: Option<String>,
}

impl SlackProfileField {
    /// The field text for display: `alt`, else `value`. A `value` Slack sent
    /// as a `rich_text` block array is flattened to plain text, and one with
    /// no text yields `None`.
    pub fn display_value(&self) -> Option<Cow<'_, str>> {
        let non_blank = |value: &&str| !value.trim().is_empty();
        if let Some(alt) = self.alt.as_deref().filter(non_blank) {
            return Some(Cow::Borrowed(alt));
        }
        let value = self.value.as_deref().filter(non_blank)?;
        match rich_text_blocks_plain_text(value) {
            Some(text) => Some(text)
                .filter(|text| !text.trim().is_empty())
                .map(Cow::Owned),
            None => Some(Cow::Borrowed(value)),
        }
    }
}

/// Plain text of a JSON array of `rich_text` blocks, or `None` when `value`
/// is not one.
fn rich_text_blocks_plain_text(value: &str) -> Option<String> {
    if !value.trim_start().starts_with('[') {
        return None;
    }
    let blocks = serde_json::from_str::<Vec<Value>>(value).ok()?;
    if blocks.is_empty()
        || !blocks
            .iter()
            .all(|block| block.get("type").and_then(Value::as_str) == Some("rich_text"))
    {
        return None;
    }
    let mut lines = Vec::new();
    for block in &blocks {
        collect_rich_text_lines(block, &mut lines);
    }
    Some(lines.join("\n"))
}

fn collect_rich_text_lines(node: &Value, lines: &mut Vec<String>) {
    let Some(elements) = node.get("elements").and_then(Value::as_array) else {
        return;
    };
    let is_container = elements
        .iter()
        .any(|element| element.get("elements").is_some());
    if is_container {
        for element in elements {
            collect_rich_text_lines(element, lines);
        }
        return;
    }
    let line = elements
        .iter()
        .map(
            |element| match element.get("type").and_then(Value::as_str) {
                Some("emoji") => element
                    .get("name")
                    .and_then(Value::as_str)
                    .map(|name| format!(":{name}:"))
                    .unwrap_or_default(),
                _ => element
                    .get("text")
                    .or_else(|| element.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
        )
        .collect::<String>();
    lines.push(line);
}

impl SlackUserProfile {
    pub fn display_name(&self) -> Option<String> {
        self.display_name
            .as_ref()
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .or_else(|| self.real_name.clone())
    }

    pub fn status(&self) -> Option<SlackUserStatus> {
        let status = SlackUserStatus {
            text: self.status_text.clone().unwrap_or_default(),
            emoji: self.status_emoji.clone().unwrap_or_default(),
            expiration: self.status_expiration.unwrap_or_default(),
        };
        (!status.text.trim().is_empty() || !status.emoji_name().is_empty()).then_some(status)
    }

    pub fn contains_status_fields(&self) -> bool {
        self.status_text.is_some()
            || self.status_emoji.is_some()
            || self.status_expiration.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_guard_conversation_metadata_shares_clones_until_changed() {
        let original: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "C1",
            "topic": {"value": "Before"},
            "unknown": [1, 2, 3]
        }))
        .unwrap();
        let mut snapshot = original.clone();
        snapshot.extra.merge_from(&original.extra);
        assert!(Arc::ptr_eq(&original.extra.0, &snapshot.extra.0));

        snapshot
            .extra
            .insert("topic".to_string(), serde_json::json!({"value": "After"}));
        assert!(!Arc::ptr_eq(&original.extra.0, &snapshot.extra.0));
        assert_eq!(original.extra["topic"]["value"], "Before");

        let serialized = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(serialized["topic"]["value"], "After");
        assert_eq!(serialized["unknown"], serde_json::json!([1, 2, 3]));
        assert!(serialized.get("extra").is_none());
    }

    #[test]
    fn slack_timestamp_just_before_steps_back_one_microsecond() {
        assert_eq!(
            slack_timestamp_just_before("1700000000.000200").as_deref(),
            Some("1700000000.000199")
        );
        assert_eq!(
            slack_timestamp_just_before("1700000000.000000").as_deref(),
            Some("1699999999.999999")
        );
        assert_eq!(
            slack_timestamp_just_before("1700000000.5").as_deref(),
            Some("1700000000.499999")
        );
        assert_eq!(
            slack_timestamp_just_before("1700000000").as_deref(),
            Some("1699999999.999999")
        );
        for invalid in ["", "abc", "0.000000", "1.0000001"] {
            assert_eq!(slack_timestamp_just_before(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn message_target_url_location_reads_channel_message_and_thread() {
        let location = SearchMessageLocation::from_message_target_url(
            "conduit://message?channel=C1&ts=1700000002.000200&thread_ts=1700000001.000100",
        )
        .expect("message target should parse");
        assert_eq!(location.channel_id(), "C1");
        assert_eq!(location.message_ts(), "1700000002.000200");
        assert_eq!(location.thread_ts(), Some("1700000001.000100"));
        assert_eq!(
            SearchMessageLocation::from_message_target_url("conduit://channel?channel=C1"),
            None
        );
        assert_eq!(
            SearchMessageLocation::from_message_target_url("https://acme.slack.com/archives/C1"),
            None
        );
    }

    #[test]
    fn permalink_location_reads_message_and_thread_from_slack_hosts_only() {
        let reply = SearchMessageLocation::from_permalink(
            "https://ACME.slack.com/archives/C032HRKUBHQ/p1791894081258499?thread_ts=1791383959.911829&cid=C032HRKUBHQ",
        )
        .expect("reply permalink should parse");
        assert_eq!(reply.channel_id(), "C032HRKUBHQ");
        assert_eq!(reply.message_ts(), "1791894081.258499");
        assert_eq!(reply.thread_ts(), Some("1791383959.911829"));

        let top_level = SearchMessageLocation::from_permalink(
            "https://acme.slack.com/archives/D1/p1700000002000200",
        )
        .expect("top-level permalink should parse");
        assert_eq!(top_level.message_ts(), "1700000002.000200");
        assert_eq!(top_level.thread_ts(), None);

        for other in [
            "https://evil.example/archives/C1/p1700000002000200",
            "https://slack.com.evil.example/archives/C1/p1700000002000200",
            "http://acme.slack.com/archives/C1/p1700000002000200",
            "https://acme.slack.com/archives/C1",
            "https://acme.slack.com/archives/U1/p1700000002000200",
            "https://acme.slack.com/archives/C1/p123456",
            "https://acme.slack.com/archives/C1/p1700000002000200/extra",
            "https://acme.slack.com/files/U1/F1/report.pdf",
        ] {
            assert_eq!(
                SearchMessageLocation::from_permalink(other),
                None,
                "{other}"
            );
        }
    }

    #[test]
    fn search_reply_location_takes_thread_from_permalink() {
        let reply = SearchMatch {
            channel: Some(SlackSearchChannel {
                id: Some("C1".to_string()),
                name: None,
            }),
            ts: Some("1700000002.000200".to_string()),
            permalink: Some(
                "https://example.slack.com/archives/C1/p1700000002000200?thread_ts=1700000001.000100&cid=C1"
                    .to_string(),
            ),
            ..Default::default()
        };
        let location = reply.message_location().expect("location");
        assert_eq!(location.thread_ts(), Some("1700000001.000100"));
        assert_eq!(location.message_ts(), "1700000002.000200");

        let top_level = SearchMatch {
            permalink: Some("https://example.slack.com/archives/C1/p1700000002000200".to_string()),
            ..reply
        };
        assert_eq!(top_level.message_location().unwrap().thread_ts(), None);
    }

    #[test]
    fn slack_message_preserves_client_message_identity() {
        let message: SlackMessage = serde_json::from_value(serde_json::json!({
            "ts": "1710000000.000100",
            "client_msg_id": "5dbb1f7d-cb70-4f65-b0f7-458c98ec2f24"
        }))
        .unwrap();

        assert_eq!(
            message.client_msg_id.as_deref(),
            Some("5dbb1f7d-cb70-4f65-b0f7-458c98ec2f24")
        );
    }

    #[test]
    fn slack_message_round_trips_legacy_attachments_and_bot_identity() {
        let message: SlackMessage = serde_json::from_value(serde_json::json!({
            "ts": "1710000000.000200",
            "bot_id": "B123",
            "app_id": "A123",
            "bot_profile": {
                "id": "B123",
                "app_id": "A123",
                "name": "People assistant",
                "icons": {
                    "image_36": "https://cdn.example/bot-36.png",
                    "image_72": "https://cdn.example/bot-72.png"
                }
            },
            "icons": {
                "emoji": ":office:",
                "image_48": "https://cdn.example/message-48.png"
            },
            "attachments": [{
                "id": 1,
                "color": "#4a154b",
                "pretext": "A request needs review",
                "author_name": "People team",
                "author_link": "https://example.com/people",
                "author_icon": "https://cdn.example/author.png",
                "title": "Review request",
                "title_link": "https://example.com/request",
                "text": "Choose an outcome",
                "fallback": "Review the request in Slack",
                "fields": [{
                    "title": "Owner",
                    "value": "People operations",
                    "short": true
                }],
                "image_url": "https://cdn.example/request.png",
                "thumb_url": "https://cdn.example/request-thumb.png",
                "footer": "People assistant",
                "footer_icon": "https://cdn.example/footer.png",
                "ts": 1710000000,
                "callback_id": "request_review",
                "actions": [{
                    "id": "approve",
                    "name": "decision",
                    "text": "Approve",
                    "type": "button",
                    "style": "primary",
                    "value": "approved",
                    "url": "https://example.com/approve",
                    "confirm": {
                        "title": "Confirm",
                        "text": "Continue?",
                        "ok_text": "Continue",
                        "dismiss_text": "Cancel"
                    }
                }, {
                    "name": "assignee",
                    "text": "Choose assignee",
                    "type": "select",
                    "data_source": "static",
                    "options": [{
                        "text": "People operations",
                        "value": "people_ops"
                    }],
                    "selected_options": [{
                        "text": "People operations",
                        "value": "people_ops"
                    }],
                    "min_query_length": 2
                }]
            }]
        }))
        .expect("rich bot message should deserialize");

        let restored: SlackMessage = serde_json::from_value(
            serde_json::to_value(&message).expect("rich bot message should serialize"),
        )
        .expect("serialized rich bot message should deserialize");

        assert_eq!(restored, message);
        assert_eq!(restored.author_label(), "People assistant");
        assert_eq!(
            restored.avatar_url(),
            Some("https://cdn.example/message-48.png")
        );
        let attachment = &restored.attachments.as_ref().unwrap()[0];
        assert_eq!(attachment.actions.as_ref().unwrap().len(), 2);
        assert_eq!(
            attachment.actions.as_ref().unwrap()[1]
                .options
                .as_ref()
                .unwrap()[0]
                .value,
            Some("people_ops".to_string())
        );
    }

    #[test]
    fn giphy_unfurl_attachment_preserves_is_animated() {
        let message: SlackMessage = serde_json::from_value(serde_json::json!({
            "ts": "1710000000.000400",
            "attachments": [{
                "fallback": "giphy.gif",
                "image_url": "https://media.giphy.com/media/test123/giphy.gif",
                "image_width": 480,
                "image_height": 270,
                "is_animated": true,
                "from_url": "https://giphy.com/gifs/test123",
                "service_name": "giphy"
            }]
        }))
        .expect("giphy-shaped attachment should deserialize");

        let attachment = &message.attachments.as_ref().unwrap()[0];
        assert_eq!(attachment.is_animated, Some(true));
        assert_eq!(
            attachment.image_url.as_deref(),
            Some("https://media.giphy.com/media/test123/giphy.gif")
        );
    }

    #[test]
    fn slack_message_helpers_keep_attachment_only_messages_visible_and_accessible() {
        let message: SlackMessage = serde_json::from_value(serde_json::json!({
            "ts": "1710000000.000300",
            "attachments": [{
                "pretext": "A request needs review",
                "author_name": "People team",
                "title": "Review request",
                "text": "Choose an outcome",
                "fallback": "Review the request in Slack",
                "fields": [{
                    "title": "Owner",
                    "value": "People operations"
                }],
                "actions": [{
                    "name": "decision",
                    "text": "Approve",
                    "type": "button",
                    "value": "approved"
                }]
            }]
        }))
        .expect("attachment-only message should deserialize");

        assert!(message.has_visible_content());
        assert_eq!(
            message.visible_text(),
            "A request needs review\nPeople team\nReview request\nChoose an outcome\nOwner: People operations"
        );
        assert_eq!(
            message.accessible_text(),
            "A request needs review\nPeople team\nReview request\nChoose an outcome\nOwner: People operations\nApprove"
        );
        assert!(message.is_notification_worthy());
    }

    #[test]
    fn profile_field_flattens_rich_text_values() {
        let field = |value: &str| SlackProfileField {
            value: Some(value.to_string()),
            ..Default::default()
        };
        let rich = r#"[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"UX Designer"}]}],"block_id":"8vceX"}]"#;
        assert_eq!(field(rich).display_value().as_deref(), Some("UX Designer"));

        let empty =
            r#"[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[]}]}]"#;
        assert_eq!(field(empty).display_value(), None);

        assert_eq!(
            field("[not json").display_value().as_deref(),
            Some("[not json")
        );
        assert_eq!(field("plain").display_value().as_deref(), Some("plain"));

        let with_alt = SlackProfileField {
            value: Some(rich.to_string()),
            alt: Some("Alt".to_string()),
            label: None,
        };
        assert_eq!(with_alt.display_value().as_deref(), Some("Alt"));
    }

    #[test]
    fn attachment_fallback_is_used_only_when_structured_content_is_empty() {
        let fallback_only: SlackAttachment = serde_json::from_value(serde_json::json!({
            "fallback": "Open this update in Slack"
        }))
        .unwrap();
        let structured: SlackAttachment = serde_json::from_value(serde_json::json!({
            "title": "Visible title",
            "fallback": "Duplicated fallback"
        }))
        .unwrap();

        assert_eq!(fallback_only.visible_text(), "Open this update in Slack");
        assert_eq!(structured.visible_text(), "Visible title");
    }

    #[test]
    fn old_cached_message_shape_remains_compatible() {
        let message: SlackMessage = serde_json::from_value(serde_json::json!({
            "type": "message",
            "user": "U123",
            "text": "Existing cached text",
            "ts": "1710000000.000400"
        }))
        .expect("legacy cached message should deserialize");

        assert!(message.attachments.is_none());
        assert!(message.bot_profile.is_none());
        assert!(message.icons.is_none());
        assert_eq!(message.visible_text(), "Existing cached text");
    }

    #[test]
    fn user_search_aliases_preserve_display_real_normalized_and_username_names() {
        let user = SlackUser {
            name: Some("zilvinas.kuusas".to_string()),
            real_name: Some("Žilvinas Kuusas".to_string()),
            profile: Some(SlackUserProfile {
                display_name: Some("Žilvinas".to_string()),
                display_name_normalized: Some("Zilvinas".to_string()),
                real_name: Some("Žilvinas Kuusas".to_string()),
                real_name_normalized: Some("Zilvinas Kuusas".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };

        assert_eq!(user.display_name().as_deref(), Some("Žilvinas"));
        assert_eq!(
            user.search_aliases(),
            vec![
                "Žilvinas",
                "Zilvinas",
                "Žilvinas Kuusas",
                "Zilvinas Kuusas",
                "zilvinas.kuusas",
            ]
        );
    }

    #[test]
    fn user_prefers_small_avatar_and_conversation_exposes_deleted_user_state() {
        let user = SlackUser {
            profile: Some(SlackUserProfile {
                image_72: Some("https://example.com/72.png".to_string()),
                image_192: Some("https://example.com/192.png".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            user.avatar_url().as_deref(),
            Some("https://example.com/72.png")
        );

        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "D123",
            "is_im": true,
            "is_user_deleted": true
        }))
        .unwrap();
        assert!(conversation.is_user_deleted());
    }

    #[test]
    fn conversation_star_state_round_trips_and_can_be_updated() {
        let mut conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "D123",
            "is_im": true,
            "is_starred": true
        }))
        .expect("starred conversation should deserialize");

        assert!(conversation.is_starred());
        conversation.set_starred(false);
        assert!(!conversation.is_starred());

        let serialized = serde_json::to_value(conversation).expect("conversation should serialize");
        assert_eq!(
            serialized.get("is_starred").and_then(Value::as_bool),
            Some(false)
        );
    }

    #[test]
    fn user_status_normalizes_emoji_and_honors_expiration() {
        let status = SlackUserStatus {
            text: "In a meeting".to_string(),
            emoji: ":spiral_calendar_pad:".to_string(),
            expiration: 200,
        };

        assert_eq!(status.emoji_name(), "spiral_calendar_pad");
        assert!(status.active_at(199));
        assert!(!status.active_at(200));

        let permanent = SlackUserStatus {
            expiration: 0,
            ..status
        };
        assert!(permanent.active_at(i64::MAX));
    }

    #[test]
    fn profile_exposes_text_only_status_but_ignores_empty_status() {
        let profile = SlackUserProfile {
            status_text: Some("Heads down".to_string()),
            ..Default::default()
        };
        assert_eq!(
            profile.status().map(|status| status.accessible_text()),
            Some("Heads down".to_string())
        );
        assert!(SlackUserProfile::default().status().is_none());
    }

    #[test]
    fn profile_distinguishes_sparse_updates_from_explicit_status_clears() {
        assert!(!SlackUserProfile::default().contains_status_fields());
        assert!(SlackUserProfile {
            status_text: Some(String::new()),
            status_emoji: Some(String::new()),
            status_expiration: Some(0),
            ..Default::default()
        }
        .contains_status_fields());
    }

    #[test]
    fn dm_display_name_uses_loaded_user_name() {
        let conversation = SlackConversation {
            id: "D123".to_string(),
            user: Some("U123".to_string()),
            is_im: Some(true),
            ..Default::default()
        };
        let names = HashMap::from([("U123".to_string(), "Ada Lovelace".to_string())]);

        assert_eq!(
            conversation.display_name_with_users(&names, None),
            "Ada Lovelace"
        );
    }

    #[test]
    fn navigation_names_prefer_full_names_without_changing_display_names() {
        let dm = SlackConversation {
            id: "D123".to_string(),
            user: Some("U1".to_string()),
            is_im: Some(true),
            ..Default::default()
        };
        let group: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "M123",
            "is_mpim": true,
            "members": ["U_SELF", "U1", "U2"]
        }))
        .expect("valid group DM");
        let display_names = HashMap::from([
            ("U1".to_string(), "ada".to_string()),
            ("U2".to_string(), "Grace".to_string()),
        ]);
        let full_names = HashMap::from([
            ("U1".to_string(), "Ada Lovelace".to_string()),
            ("U2".to_string(), "Grace Hopper".to_string()),
        ]);

        assert_eq!(dm.display_name_with_users(&display_names, None), "ada");
        assert_eq!(
            dm.navigation_name_with_users(&display_names, &full_names, None),
            "Ada Lovelace (ada)"
        );
        assert_eq!(
            group.navigation_name_with_users(&display_names, &full_names, Some("U_SELF")),
            "Ada Lovelace, Grace Hopper"
        );
    }

    #[test]
    fn group_dm_display_name_uses_alphabetized_member_names() {
        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "G123",
            "name": "mpdm-old-slack-name",
            "is_mpim": true,
            "members": ["U2", "U1", "U3"]
        }))
        .expect("failed to parse group direct message");
        let names = HashMap::from([
            ("U1".to_string(), "Zoe".to_string()),
            ("U2".to_string(), "Ada".to_string()),
            ("U3".to_string(), "Grace".to_string()),
        ]);

        assert_eq!(conversation.display_user_ids(), vec!["U1", "U2", "U3"]);
        assert_eq!(
            conversation.display_name_with_users(&names, None),
            "Ada, Grace, Zoe"
        );
    }

    #[test]
    fn group_dm_display_name_excludes_current_user() {
        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "G123",
            "is_mpim": true,
            "members": ["U_SELF", "U2", "U1"]
        }))
        .expect("failed to parse group direct message");
        let names = HashMap::from([
            ("U_SELF".to_string(), "Vincent".to_string()),
            ("U1".to_string(), "Robey".to_string()),
            ("U2".to_string(), "Fatima".to_string()),
        ]);

        assert_eq!(
            conversation.display_name_with_users(&names, Some("U_SELF")),
            "Fatima, Robey"
        );
        assert_eq!(
            conversation.group_direct_message_participant_names(&names, Some("U_SELF")),
            vec!["Fatima", "Robey"]
        );
    }

    #[test]
    fn group_dm_display_name_falls_back_to_member_ids_or_neutral_label() {
        let with_members: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "G123",
            "name": "mpdm-old-slack-name",
            "is_mpim": true,
            "properties": {
                "users": [
                    {"id": "U3"},
                    {"user": "U1"},
                    "U2"
                ]
            }
        }))
        .expect("failed to parse group direct message");
        let without_members = SlackConversation {
            id: "G456".to_string(),
            name: Some("fallback-name".to_string()),
            is_mpim: Some(true),
            ..Default::default()
        };

        assert_eq!(
            with_members.display_name_with_users(&HashMap::new(), None),
            "U1, U2, U3"
        );
        assert_eq!(
            without_members.display_name_with_users(&HashMap::new(), None),
            "Group DM G456"
        );
    }

    #[test]
    fn user_group_mention_label_prefers_handle_without_at_prefix() {
        let group = SlackUserGroup {
            id: "S123".to_string(),
            handle: Some("@platform".to_string()),
            name: Some("Platform team".to_string()),
            users: Vec::new(),
        };

        assert_eq!(group.mention_label(), "platform");
    }

    #[test]
    fn conversation_preserves_unknown_slack_properties() {
        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "C123",
            "name": "general",
            "is_channel": true,
            "is_ext_shared": true,
            "purpose": {"value": "team chat"}
        }))
        .expect("failed to parse conversation");

        assert_eq!(
            conversation.extra.get("is_ext_shared"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            conversation.extra.get("purpose"),
            Some(&serde_json::json!({"value": "team chat"}))
        );

        let serialized = serde_json::to_value(&conversation).expect("failed to serialize");
        assert_eq!(serialized["is_ext_shared"], serde_json::json!(true));
        assert_eq!(
            serialized["purpose"],
            serde_json::json!({"value": "team chat"})
        );
    }

    #[test]
    fn conversation_state_helpers_use_extra_slack_properties() {
        let mut conversation = SlackConversation {
            id: "C1".to_string(),
            ..Default::default()
        };
        conversation
            .extra
            .insert("is_muted".to_string(), serde_json::json!(true));
        conversation
            .extra
            .insert("is_ext_shared".to_string(), serde_json::json!(true));

        assert!(conversation.is_muted_conversation());
        assert!(conversation.is_external_conversation());
    }

    #[test]
    fn canvas_tabs_follow_slack_order_and_labels() {
        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "C1",
            "properties": {
                "canvas": {"file_id": "FCHAN", "is_empty": false},
                "tabs": [
                    {"id": "Tab1", "type": "files", "label": ""},
                    {"id": "Tab2", "type": "channel_canvas", "label": "Canvas"},
                    {"id": "Tab3", "type": "canvas", "label": "Plan",
                     "data": {"file_id": "FPLAN", "shared_ts": "1"}},
                    {"id": "Tab4", "type": "bookmarks", "label": "Bookmarks"},
                    {"id": "Tab5", "type": "folder"},
                    {"id": "Tab6", "type": "workflows"},
                    {"id": "Tab7", "type": "mystery"}
                ]
            }
        }))
        .expect("failed to parse conversation");

        assert_eq!(
            conversation.canvas_tabs(),
            vec![
                CanvasTab {
                    tab_id: "Tab2".to_string(),
                    label: "Canvas".to_string(),
                    file_id: "FCHAN".to_string(),
                },
                CanvasTab {
                    tab_id: "Tab3".to_string(),
                    label: "Plan".to_string(),
                    file_id: "FPLAN".to_string(),
                },
            ]
        );
    }

    #[test]
    fn canvas_tabs_skip_empty_missing_and_disabled_canvases() {
        let tabs_for = |properties: serde_json::Value| {
            let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
                "id": "C1",
                "properties": properties
            }))
            .expect("failed to parse conversation");
            conversation.canvas_tabs()
        };
        let channel_tab = serde_json::json!({"id": "T1", "type": "channel_canvas", "label": "C"});

        assert!(tabs_for(serde_json::json!({
            "canvas": {"file_id": "F1", "is_empty": true},
            "tabs": [channel_tab]
        }))
        .is_empty());
        assert!(tabs_for(serde_json::json!({"tabs": [channel_tab]})).is_empty());
        assert!(tabs_for(serde_json::json!({"canvas": null, "tabs": [channel_tab]})).is_empty());
        assert!(tabs_for(serde_json::json!({
            "canvas": {"file_id": "F1", "is_empty": false},
            "tabs": [{"id": "T1", "type": "channel_canvas", "is_disabled": true}]
        }))
        .is_empty());
        assert!(tabs_for(serde_json::json!({
            "tabs": [{"id": "T2", "type": "canvas", "is_disabled": true,
                      "data": {"file_id": "F2"}}]
        }))
        .is_empty());
    }

    #[test]
    fn canvas_tabs_fall_back_to_the_channel_canvas_without_a_tab_list() {
        let conversation_with = |properties: serde_json::Value| -> SlackConversation {
            serde_json::from_value(serde_json::json!({"id": "C1", "properties": properties}))
                .expect("failed to parse conversation")
        };

        let tabs = conversation_with(serde_json::json!({
            "canvas": {"file_id": "FCHAN", "is_empty": false}
        }))
        .canvas_tabs();
        assert_eq!(
            tabs,
            vec![CanvasTab {
                tab_id: "canvas".to_string(),
                label: String::new(),
                file_id: "FCHAN".to_string(),
            }]
        );
        let null_tabs = conversation_with(serde_json::json!({
            "tabs": null,
            "canvas": {"file_id": "FCHAN"}
        }))
        .canvas_tabs();
        assert_eq!(null_tabs, tabs_with_file("FCHAN"));
        assert!(conversation_with(serde_json::json!({
            "canvas": {"file_id": "FCHAN", "is_empty": true}
        }))
        .canvas_tabs()
        .is_empty());
        assert!(conversation_with(serde_json::json!({"canvas": null}))
            .canvas_tabs()
            .is_empty());
        // A present tab list is authoritative: no fallback next to it.
        assert!(conversation_with(serde_json::json!({
            "tabs": [],
            "canvas": {"file_id": "FCHAN"}
        }))
        .canvas_tabs()
        .is_empty());

        fn tabs_with_file(file_id: &str) -> Vec<CanvasTab> {
            vec![CanvasTab {
                tab_id: "canvas".to_string(),
                label: String::new(),
                file_id: file_id.to_string(),
            }]
        }
    }

    #[test]
    fn canvas_tabs_ignore_malformed_entries() {
        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "C1",
            "properties": {
                "tabs": [
                    null,
                    "canvas",
                    42,
                    {"type": "canvas", "id": "T0"},
                    {"type": "canvas", "id": "T1", "data": null},
                    {"type": "canvas", "id": "T2", "data": {"file_id": ""}},
                    {"type": "canvas", "id": "T3", "data": {"file_id": 7}},
                    {"type": "canvas", "data": {"file_id": "FNOID"}},
                    {"type": 5, "id": "T4"},
                    {"id": "T5"},
                    {"type": "canvas", "id": "T6", "data": {"file_id": "FOK"}}
                ]
            }
        }))
        .expect("failed to parse conversation");

        assert_eq!(
            conversation.canvas_tabs(),
            vec![CanvasTab {
                tab_id: "T6".to_string(),
                label: String::new(),
                file_id: "FOK".to_string(),
            }]
        );
        assert!(SlackConversation::default().canvas_tabs().is_empty());
    }

    #[test]
    fn conversation_direct_message_hints_share_nested_slack_metadata() {
        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "D1",
            "is_im": true,
            "properties": {
                "is_open": true,
                "is_dormant": true,
                "is_user_deleted": true,
                "priority": "0.75"
            }
        }))
        .expect("failed to parse conversation");

        assert!(conversation.is_direct_message());
        assert!(conversation.is_dormant());
        assert!(conversation.is_user_deleted());
        assert_eq!(conversation.priority_hint(), 0.75);
        assert!(conversation.has_active_direct_message_hint());
    }

    #[test]
    fn image_file_prefers_medium_thumbnail() {
        let file = SlackFile {
            mimetype: Some("image/png".to_string()),
            url_private: Some("https://files.example/original.png".to_string()),
            thumb_160: Some("https://files.example/160.png".to_string()),
            thumb_480: Some("https://files.example/480.png".to_string()),
            ..Default::default()
        };

        assert_eq!(file.preview_url(), Some("https://files.example/480.png"));
    }

    #[test]
    fn gif_file_prefers_animated_thumbnail_then_original() {
        let animated: SlackFile = serde_json::from_value(serde_json::json!({
            "mimetype": "image/gif",
            "url_private": "https://files.example/original.gif",
            "thumb_480": "https://files.example/static-480.png",
            "thumb_360": "https://files.example/static-360.png",
            "thumb_480_gif": "https://files.example/animated-480.gif",
            "thumb_360_gif": "https://files.example/animated-360.gif"
        }))
        .unwrap();
        assert_eq!(
            animated.preview_url(),
            Some("https://files.example/animated-480.gif")
        );

        let original: SlackFile = serde_json::from_value(serde_json::json!({
            "mimetype": "image/gif",
            "url_private": "https://files.example/original.gif",
            "thumb_480": "https://files.example/static-480.png"
        }))
        .unwrap();
        assert_eq!(
            original.preview_url(),
            Some("https://files.example/original.gif")
        );
    }

    #[test]
    fn file_download_prefers_private_download_and_never_permalink() {
        let mut file = SlackFile {
            permalink: Some("https://workspace.slack.com/files/U1/F1".to_string()),
            url_private: Some("https://files.slack.com/files-pri/F1/file.pdf".to_string()),
            url_private_download: Some(
                "https://files.slack.com/files-pri/F1/download/file.pdf".to_string(),
            ),
            ..Default::default()
        };

        assert_eq!(
            file.download_url(),
            Some("https://files.slack.com/files-pri/F1/download/file.pdf")
        );
        file.url_private_download = None;
        assert_eq!(
            file.download_url(),
            Some("https://files.slack.com/files-pri/F1/file.pdf")
        );
        file.url_private = None;
        assert_eq!(file.download_url(), None);
    }

    #[test]
    fn media_file_uses_original_download_and_supports_common_video_types() {
        let image = SlackFile {
            mimetype: Some("image/png".to_string()),
            url_private_download: Some("https://files.example/original.png".to_string()),
            thumb_480: Some("https://files.example/preview.png".to_string()),
            ..Default::default()
        };
        let video = SlackFile {
            mimetype: Some("video/x-matroska".to_string()),
            url_private: Some("https://files.example/video.mkv".to_string()),
            ..Default::default()
        };

        assert_eq!(image.supported_media_kind(), Some("image"));
        assert_eq!(
            image.media_url(),
            Some("https://files.example/original.png")
        );
        assert_eq!(video.supported_media_kind(), Some("video"));
        assert_eq!(video.media_url(), Some("https://files.example/video.mkv"));
    }

    #[test]
    fn video_file_prefers_slack_static_preview_and_preserves_motion_thumbnail() {
        let file: SlackFile = serde_json::from_value(serde_json::json!({
            "mimetype": "video/mp4",
            "thumb_480": "https://files.example/legacy-preview.png",
            "thumb_video": "https://files.example/motion-preview.mp4",
            "url_static_preview": "https://files.example/static-preview.png"
        }))
        .unwrap();

        assert_eq!(
            file.preview_url(),
            Some("https://files.example/static-preview.png")
        );
        assert_eq!(
            file.thumb_video.as_deref(),
            Some("https://files.example/motion-preview.mp4")
        );
        assert_eq!(
            file.video_preview_url(),
            Some("https://files.example/static-preview.png")
        );

        let fallback = SlackFile {
            mimetype: Some("video/mp4".to_string()),
            url_private: Some("https://files.example/video-preview.mp4".to_string()),
            ..Default::default()
        };
        assert_eq!(
            fallback.video_preview_url(),
            Some("https://files.example/video-preview.mp4")
        );
    }

    #[test]
    fn file_detail_label_uses_type_and_size() {
        let file = SlackFile {
            pretty_type: Some("PDF".to_string()),
            size: Some(1_572_864),
            ..Default::default()
        };

        assert_eq!(file.detail_label(), "PDF - 1.5 MB");
    }

    #[test]
    fn search_message_location_requires_channel_and_timestamp() {
        let result = SearchMatch {
            channel: Some(SlackSearchChannel {
                id: Some(" C123 ".to_string()),
                name: Some("general".to_string()),
            }),
            ts: Some(" 1710000000.000100 ".to_string()),
            ..Default::default()
        };

        assert_eq!(
            result.message_location(),
            SearchMessageLocation::new("C123", "1710000000.000100", None)
        );
        assert!(SearchMatch::default().message_location().is_none());
        assert!(SearchMatch {
            channel: result.channel.clone(),
            ts: Some("  ".to_string()),
            ..Default::default()
        }
        .message_location()
        .is_none());
    }

    #[test]
    fn search_message_location_normalizes_thread_parents_and_replies() {
        let reply: SearchMatch = serde_json::from_value(serde_json::json!({
            "channel": { "id": "C123" },
            "ts": "1710000001.000100",
            "thread_ts": "1710000000.000100"
        }))
        .expect("search reply should parse");
        assert_eq!(
            reply.message_location().unwrap().thread_ts(),
            Some("1710000000.000100")
        );

        let parent = SearchMatch {
            thread_ts: Some("1710000001.000100".to_string()),
            ..reply
        };
        assert_eq!(parent.message_location().unwrap().thread_ts(), None);
    }

    #[test]
    fn message_thread_membership_distinguishes_roots_replies_and_broadcasts() {
        let root = SlackMessage {
            ts: "1".into(),
            thread_ts: Some("1".into()),
            ..Default::default()
        };
        let reply = SlackMessage {
            ts: "2".into(),
            thread_ts: Some("1".into()),
            ..Default::default()
        };
        let mut broadcast = reply.clone();
        broadcast.subtype = Some("thread_broadcast".into());
        let mut legacy_broadcast = reply.clone();
        legacy_broadcast.subtype = Some("reply_broadcast".into());

        assert!(!root.is_thread_reply());
        assert!(root.belongs_in_channel_timeline());
        assert!(root.belongs_to_thread("1"));
        assert!(reply.is_thread_reply());
        assert_eq!(reply.thread_root_ts(), Some("1"));
        assert!(!reply.belongs_in_channel_timeline());
        assert!(reply.belongs_to_thread("1"));
        assert!(broadcast.belongs_in_channel_timeline());
        assert!(legacy_broadcast.belongs_in_channel_timeline());
    }

    #[test]
    fn slack_attachment_deserializes_flexible_ts_and_detects_quotes() {
        let string_ts: SlackAttachment = serde_json::from_value(serde_json::json!({
            "is_msg_unfurl": true,
            "ts": "1785770122.389189",
            "channel_id": "C0123"
        }))
        .expect("attachment with string ts deserializes");
        assert_eq!(string_ts.ts.as_deref(), Some("1785770122.389189"));
        assert!(string_ts.is_quote_unfurl());
        assert!(string_ts.has_visible_content());

        let int_ts: SlackAttachment = serde_json::from_value(serde_json::json!({
            "ts": 1785770122,
            "channel_id": "C0123"
        }))
        .expect("attachment with int ts deserializes");
        assert_eq!(int_ts.ts.as_deref(), Some("1785770122"));
        assert!(int_ts.is_quote_unfurl());

        let empty_ts: SlackAttachment = serde_json::from_value(serde_json::json!({
            "ts": "  "
        }))
        .expect("attachment with empty ts deserializes");
        assert_eq!(empty_ts.ts, None);

        let shared_dm: SlackAttachment = serde_json::from_value(serde_json::json!({
            "is_share": true,
            "fallback": "[no preview available]",
            "files": [{
                "id": "F_SHARE",
                "name": "report.pdf",
                "mimetype": "application/pdf"
            }]
        }))
        .expect("shared DM attachment deserializes");
        assert!(shared_dm.is_quote_unfurl());
        assert!(shared_dm.has_visible_content());
        assert_eq!(shared_dm.visible_text(), "");
        assert_eq!(shared_dm.files.as_ref().map(Vec::len), Some(1));
    }

    #[test]
    fn scoped_file_dedup_and_display_files_do_not_cross_quote_boundary() {
        let outer_file = SlackFile {
            id: Some("F_OUTER".to_string()),
            mimetype: Some("image/png".to_string()),
            thumb_480: Some("https://files.slack.com/outer-480.png".to_string()),
            ..Default::default()
        };
        let quote_file = SlackFile {
            id: Some("F_QUOTE".to_string()),
            mimetype: Some("image/png".to_string()),
            thumb_480: Some("https://files.slack.com/quote-480.png".to_string()),
            ..Default::default()
        };

        let mut message = SlackMessage {
            ts: "1710000000.000100".to_string(),
            files: Some(vec![outer_file.clone()]),
            attachments: Some(vec![SlackAttachment {
                is_share: Some(true),
                blocks: Some(serde_json::json!([{
                    "type": "image",
                    "slack_file": { "id": "F_QUOTE" },
                    "alt_text": "Quoted chart"
                }])),
                files: Some(vec![quote_file.clone()]),
                ..Default::default()
            }]),
            ..Default::default()
        };

        assert_eq!(
            message
                .display_files()
                .filter_map(|file| file.id.as_deref())
                .collect::<Vec<_>>(),
            vec!["F_OUTER", "F_QUOTE"]
        );

        message.refresh_canonical_content();
        message.discard_wire_content();
        assert!(message.attachments.is_none());
        assert_eq!(
            message
                .display_files()
                .filter_map(|file| file.id.as_deref())
                .collect::<Vec<_>>(),
            vec!["F_OUTER", "F_QUOTE"]
        );

        let [MessageNode::Quote(quote)] = message.document.nodes() else {
            panic!("expected canonical quote node");
        };
        assert!(SlackMessage::nodes_render_file(&quote.body, &quote_file));
        assert!(!SlackMessage::nodes_render_file(&quote.body, &outer_file));
        assert!(!SlackMessage::document_renders_file(
            &message.document,
            &quote_file
        ));
        assert!(!SlackMessage::document_renders_file(
            &message.document,
            &outer_file
        ));
        assert_eq!(message.visible_text(), "Quoted chart");
        assert_eq!(message.accessible_text(), "Quoted chart\nF_OUTER");
    }

    #[test]
    fn slack_file_media_classification_and_preview_candidates_cover_gifs_videos_and_filetypes() {
        let gif_with_thumb_video = SlackFile {
            id: Some("F_GIF".to_string()),
            mimetype: Some("image/gif".to_string()),
            thumb_480_gif: Some("https://files.slack.com/anim_480.gif".to_string()),
            thumb_480: Some("https://files.slack.com/static_480.png".to_string()),
            thumb_video: Some("https://files.slack.com/gif.mp4".to_string()),
            ..Default::default()
        };
        assert!(gif_with_thumb_video.is_gif());
        assert!(gif_with_thumb_video.is_image());
        assert!(!gif_with_thumb_video.is_video());
        assert_eq!(gif_with_thumb_video.supported_media_kind(), Some("image"));
        assert_eq!(
            gif_with_thumb_video.preview_candidates().next(),
            Some("https://files.slack.com/anim_480.gif")
        );

        let video = SlackFile {
            id: Some("F_VID".to_string()),
            mimetype: Some("video/mp4".to_string()),
            url_private: Some("https://files.slack.com/full.mp4".to_string()),
            url_static_preview: Some("https://files.slack.com/poster.png".to_string()),
            thumb_360: Some("https://files.slack.com/thumb_360.jpg".to_string()),
            thumb_video: Some("https://files.slack.com/motion.mp4".to_string()),
            ..Default::default()
        };
        assert!(video.is_video());
        assert_eq!(video.supported_media_kind(), Some("video"));
        assert_eq!(
            video.preview_candidates().collect::<Vec<_>>(),
            vec![
                "https://files.slack.com/poster.png",
                "https://files.slack.com/thumb_360.jpg",
                "https://files.slack.com/motion.mp4",
            ]
        );

        let ext_png = SlackFile {
            id: Some("F_PNG".to_string()),
            filetype: Some("PNG".to_string()),
            url_private: Some("https://files.slack.com/raw.png".to_string()),
            ..Default::default()
        };
        assert!(ext_png.is_declared_image());
        assert!(ext_png.is_image());
        assert!(!ext_png.is_video());
        assert_eq!(ext_png.supported_media_kind(), Some("image"));

        let ext_mp4 = SlackFile {
            id: Some("F_MP4".to_string()),
            filetype: Some("MP4".to_string()),
            url_private: Some("https://files.slack.com/clip.mp4".to_string()),
            ..Default::default()
        };
        assert!(!ext_mp4.is_declared_image());
        assert!(ext_mp4.is_video());
        assert_eq!(ext_mp4.supported_media_kind(), Some("video"));
    }

    #[test]
    fn empty_share_attachment_has_no_visible_content_and_accessible_text_includes_file_titles() {
        let empty_share: SlackAttachment = serde_json::from_value(serde_json::json!({
            "is_share": true
        }))
        .expect("empty share deserializes");
        assert!(empty_share.is_quote_unfurl());
        assert!(!empty_share.has_visible_content());

        let mut empty_msg = SlackMessage {
            ts: "1710000001.000100".to_string(),
            attachments: Some(vec![empty_share]),
            ..Default::default()
        };
        assert!(!empty_msg.has_visible_content());
        empty_msg.refresh_canonical_content();
        assert!(!empty_msg.has_visible_content());

        let mut file_forward = SlackMessage {
            ts: "1710000001.000200".to_string(),
            attachments: Some(vec![SlackAttachment {
                is_share: Some(true),
                fallback: Some("[no preview available]".to_string()),
                files: Some(vec![SlackFile {
                    id: Some("F_SPEC".to_string()),
                    title: Some("Design Spec.pdf".to_string()),
                    mimetype: Some("application/pdf".to_string()),
                    ..Default::default()
                }]),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert_eq!(file_forward.visible_text(), "");
        assert_eq!(file_forward.accessible_text(), "Design Spec.pdf");
        file_forward.refresh_canonical_content();
        file_forward.discard_wire_content();
        assert_eq!(file_forward.visible_text(), "");
        assert_eq!(file_forward.accessible_text(), "Design Spec.pdf");
    }

    #[test]
    fn cached_conversation_read_fields_are_tolerated_as_extra_payload() {
        let conversation: SlackConversation = serde_json::from_value(serde_json::json!({
            "id": "C123",
            "last_read": "1710000000.000100",
            "unread_count": 5,
            "unread_mentions": ["1710000000.000200"]
        }))
        .expect("legacy cached conversation deserializes");

        assert_eq!(conversation.id, "C123");
        assert!(conversation.extra.contains_key("last_read"));
        assert!(conversation.extra.contains_key("unread_mentions"));
    }
}

#[cfg(test)]
thread_local! {
    static SLACK_MESSAGE_CLONE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn count_slack_message_clones<R>(f: impl FnOnce() -> R) -> (usize, R) {
    let start = SLACK_MESSAGE_CLONE_COUNT.with(|c| c.get());
    let r = f();
    let end = SLACK_MESSAGE_CLONE_COUNT.with(|c| c.get());
    (end - start, r)
}

#[cfg(test)]
impl Clone for SlackMessage {
    fn clone(&self) -> Self {
        SLACK_MESSAGE_CLONE_COUNT.with(|c| c.set(c.get() + 1));
        Self {
            kind: self.kind.clone(),
            subtype: self.subtype.clone(),
            user: self.user.clone(),
            username: self.username.clone(),
            text: self.text.clone(),
            ts: self.ts.clone(),
            client_msg_id: self.client_msg_id.clone(),
            thread_ts: self.thread_ts.clone(),
            reply_count: self.reply_count,
            reply_users: self.reply_users.clone(),
            latest_reply: self.latest_reply.clone(),
            subscribed: self.subscribed,
            last_read: self.last_read.clone(),
            is_starred: self.is_starred,
            is_thread_broadcast: self.is_thread_broadcast,
            edited: self.edited.clone(),
            reactions: self.reactions.clone(),
            files: self.files.clone(),
            blocks: self.blocks.clone(),
            attachments: self.attachments.clone(),
            bot_id: self.bot_id.clone(),
            app_id: self.app_id.clone(),
            bot_profile: self.bot_profile.clone(),
            icons: self.icons.clone(),
            is_ephemeral: self.is_ephemeral,
            author: self.author.clone(),
            document: self.document.clone(),
            content_version: self.content_version,
            no_notifications: self.no_notifications,
            room: self.room.clone(),
            call: self.call.clone(),
            call_id: self.call_id.clone(),
        }
    }
}

#[cfg(test)]
#[test]
fn slack_message_clone_preserves_all_fields() {
    let msg = SlackMessage {
        kind: Some("message".to_string()),
        subtype: Some("bot_message".to_string()),
        user: Some("U123".to_string()),
        username: Some("bot".to_string()),
        text: Some("text".to_string()),
        ts: "123.456".to_string(),
        client_msg_id: Some("UUID".to_string()),
        thread_ts: Some("123.000".to_string()),
        reply_count: Some(1),
        reply_users: Some(vec!["U123".to_string()]),
        latest_reply: Some("123.456".to_string()),
        subscribed: Some(false),
        last_read: Some("123.000".to_string()),
        is_starred: Some(true),
        is_thread_broadcast: Some(false),
        edited: Some(crate::models::SlackMessageEdit {
            user: Some("U1".to_string()),
            ts: Some("1.0".to_string()),
        }),
        reactions: Some(vec![]),
        files: Some(vec![]),
        blocks: Some(serde_json::Value::Null),
        attachments: Some(vec![]),
        bot_id: Some("B123".to_string()),
        app_id: Some("A123".to_string()),
        bot_profile: Some(crate::models::SlackBotProfile {
            id: Some("B123".to_string()),
            name: Some("bot".to_string()),
            app_id: Some("A123".to_string()),
            icons: Some(crate::models::SlackIcons {
                image_36: Some("url".to_string()),
                image_48: None,
                image_72: None,
                emoji: None,
            }),
            updated: Some(123),
            deleted: Some(false),
            team_id: Some("T123".to_string()),
            user_id: Some("U123".to_string()),
        }),
        icons: Some(crate::models::SlackIcons {
            image_36: Some("url".to_string()),
            image_48: None,
            image_72: None,
            emoji: None,
        }),
        is_ephemeral: Some(true),
        author: crate::models::MessageAuthor::User {
            user_id: "U123".to_string(),
        },
        document: Default::default(),
        content_version: 1,
        no_notifications: Some(true),
        room: None,
        call: None,
        call_id: None,
    };
    assert_eq!(msg.clone(), msg);
}
