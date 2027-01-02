use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::models::{slack_timestamp_is_after, SlackMessage};
use crate::slack_message_wire::normalize_cached_message;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct ThreadKey {
    pub(crate) channel_id: String,
    pub(crate) root_ts: String,
}

impl ThreadKey {
    pub(crate) fn new(channel_id: &str, root_ts: &str) -> Option<Self> {
        let channel_id = channel_id.trim();
        let root_ts = root_ts.trim();
        (!channel_id.is_empty() && !root_ts.is_empty()).then(|| Self {
            channel_id: channel_id.to_string(),
            root_ts: root_ts.to_string(),
        })
    }
}

/// The followed-threads summary of a `client.counts` snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServerThreadCounts {
    /// Conversations Slack says still hold unread threads; threads anywhere
    /// else are read.
    pub(crate) unread_channel_ids: HashSet<String>,
    /// When the snapshot was requested. Replies newer than this may have
    /// arrived after Slack built it, so they keep their local state.
    pub(crate) snapshot_ts: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadRecord {
    pub(crate) key: ThreadKey,
    /// Kept as a cached message: without the wire content its `document`
    /// and `author` were built from.
    #[serde(default, deserialize_with = "deserialize_cached_root")]
    pub(crate) root: Option<Arc<SlackMessage>>,
    pub(crate) reply_count: u64,
    pub(crate) latest_reply: Option<String>,
    #[serde(default)]
    latest_reply_author: Option<String>,
    #[serde(default)]
    pub(crate) last_read: Option<String>,
    /// How many of `reply_count` replies have been marked read. Paired with
    /// `last_read`: always set together via `mark_read()`. Deliberately NOT
    /// derived from `seen_reply_ts` (a realtime-only dedup cache that is
    /// empty for any thread whose replies were never streamed in this
    /// session) so the unread count is correct immediately on cold start.
    #[serde(default)]
    pub(crate) read_reply_count: u64,
    /// `None` means Slack has not supplied subscription metadata yet.
    pub(crate) subscribed: Option<bool>,
    /// Reply authors are append-only: deleting a reply does not erase the
    /// fact that its author previously participated in the thread.
    #[serde(default)]
    pub(crate) participant_user_ids: HashSet<String>,
    #[serde(default)]
    seen_reply_ts: HashSet<String>,
}

/// Reads a stored root and drops its wire content at once. Records written
/// before roots were stored without it still carry it, and dropping it only
/// after the whole catalog has loaded would leave the freed blocks scattered
/// between the records, where the allocator cannot return them.
fn deserialize_cached_root<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Arc<SlackMessage>>, D::Error> {
    Ok(Option::<SlackMessage>::deserialize(deserializer)?
        .map(|root| Arc::new(normalize_cached_message(root))))
}

impl ThreadRecord {
    pub(crate) fn placeholder(key: ThreadKey) -> Self {
        Self {
            key,
            root: None,
            reply_count: 0,
            latest_reply: None,
            latest_reply_author: None,
            last_read: None,
            read_reply_count: 0,
            subscribed: None,
            participant_user_ids: HashSet::new(),
            seen_reply_ts: HashSet::new(),
        }
    }

    pub fn has_unread_replies(&self) -> bool {
        let Some(latest_reply) = self
            .latest_reply
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        match self
            .last_read
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(last_read) => slack_timestamp_is_after(latest_reply, last_read),
            None => true,
        }
    }

    /// Replies not yet marked read. Derived from `reply_count`/`read_reply_count`
    /// (not `seen_reply_ts`) so it's accurate even for a thread whose replies
    /// were only ever seen via channel history, never streamed this session.
    pub fn unread_reply_count(&self) -> u64 {
        self.reply_count.saturating_sub(self.read_reply_count)
    }

    /// Marks every reply seen so far as read; Slack learns it through
    /// `subscriptions.thread.mark`. `last_read` and `read_reply_count` are always
    /// set together; they're one "I've seen everything up to here" operation.
    pub(crate) fn mark_read(&mut self) -> bool {
        if self.last_read == self.latest_reply && self.read_reply_count == self.reply_count {
            return false;
        }
        self.last_read = self.latest_reply.clone();
        self.read_reply_count = self.reply_count;
        true
    }

    /// Adopts Slack's read position when it is ahead of the local one, so
    /// reads from other clients land even when `thread_marked` was missed.
    /// Returns whether the record changed.
    pub(crate) fn merge_server_last_read(&mut self, server_last_read: &str) -> bool {
        let server_last_read = server_last_read.trim();
        if server_last_read.is_empty()
            || self
                .last_read
                .as_deref()
                .is_some_and(|local| !slack_timestamp_is_after(server_last_read, local))
        {
            return false;
        }
        self.last_read = Some(server_last_read.to_string());
        let read_replies = if self.has_unread_replies() {
            self.seen_reply_ts
                .iter()
                .filter(|ts| !slack_timestamp_is_after(ts, server_last_read))
                .count() as u64
        } else {
            self.reply_count
        };
        self.read_reply_count = self
            .read_reply_count
            .max(read_replies)
            .min(self.reply_count);
        true
    }

    #[cfg(test)]
    pub(crate) fn is_known_subscribed(&self) -> bool {
        self.subscribed == Some(true)
    }

    #[cfg(test)]
    pub(crate) fn has_seen_reply(&self, reply_ts: &str) -> bool {
        self.seen_reply_ts.contains(reply_ts)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct ThreadCatalog {
    records: HashMap<ThreadKey, ThreadRecord>,
}

impl ThreadCatalog {
    pub(crate) fn from_records(records: Vec<ThreadRecord>) -> Self {
        let mut catalog = Self {
            records: HashMap::with_capacity(records.len()),
        };
        for record in records {
            if ThreadKey::new(&record.key.channel_id, &record.key.root_ts).is_some() {
                catalog.records.insert(record.key.clone(), record);
            }
        }
        catalog
    }

    pub(crate) fn into_records(self) -> Vec<ThreadRecord> {
        let mut records = self.records.into_values().collect::<Vec<_>>();
        records.sort_by(|left, right| {
            left.key
                .channel_id
                .cmp(&right.key.channel_id)
                .then_with(|| left.key.root_ts.cmp(&right.key.root_ts))
        });
        records
    }

    pub(crate) fn to_records(&self) -> Vec<ThreadRecord> {
        let mut records = self.records.values().cloned().collect::<Vec<_>>();
        records.sort_by(|left, right| {
            left.key
                .channel_id
                .cmp(&right.key.channel_id)
                .then_with(|| left.key.root_ts.cmp(&right.key.root_ts))
        });
        records
    }

    pub(crate) fn unread_summaries_for_user<'a>(
        &'a self,
        user_id: &'a str,
    ) -> impl Iterator<Item = (&'a str, &'a str, u64, u64)> + 'a {
        self.records.values().filter_map(move |record| {
            if record.has_unread_replies() && record.participant_user_ids.contains(user_id) {
                Some((
                    record.key.channel_id.as_str(),
                    record.key.root_ts.as_str(),
                    record.reply_count,
                    record.unread_reply_count(),
                ))
            } else {
                None
            }
        })
    }

    pub(crate) fn records(&self) -> impl Iterator<Item = &ThreadRecord> {
        self.records.values()
    }

    pub(crate) fn upsert_records(&mut self, records: impl IntoIterator<Item = ThreadRecord>) {
        for record in records {
            self.records.insert(record.key.clone(), record);
        }
    }

    pub(crate) fn get(&self, channel_id: &str, root_ts: &str) -> Option<&ThreadRecord> {
        ThreadKey::new(channel_id, root_ts).and_then(|key| self.records.get(&key))
    }

    pub(crate) fn get_mut(&mut self, key: &ThreadKey) -> Option<&mut ThreadRecord> {
        self.records.get_mut(key)
    }

    /// Marks the thread read once `seen_ts` (the newest message the user
    /// saw) covers its latest reply. Returns whether the record actually
    /// changed, so callers skip redundant Slack marks and UI refreshes.
    pub(crate) fn mark_read(&mut self, channel_id: &str, root_ts: &str, seen_ts: &str) -> bool {
        let Some(key) = ThreadKey::new(channel_id, root_ts) else {
            return false;
        };
        let Some(record) = self.records.get_mut(&key) else {
            return false;
        };
        if record
            .latest_reply
            .as_deref()
            .is_some_and(|latest| slack_timestamp_is_after(latest, seen_ts))
        {
            return false;
        }
        record.mark_read()
    }

    /// Marks read every locally unread thread `client.counts` reports as
    /// read: outside the conversations with unread threads, and with no
    /// reply newer than the snapshot. Returns the changed records.
    pub(crate) fn apply_server_thread_counts(
        &mut self,
        counts: &ServerThreadCounts,
    ) -> Vec<ThreadRecord> {
        let mut changed = Vec::new();
        for record in self.records.values_mut() {
            let covered_by_snapshot = record
                .latest_reply
                .as_deref()
                .is_some_and(|latest| !slack_timestamp_is_after(latest, &counts.snapshot_ts));
            if record.has_unread_replies()
                && covered_by_snapshot
                && !counts.unread_channel_ids.contains(&record.key.channel_id)
            {
                record.mark_read();
                changed.push(record.clone());
            }
        }
        changed
    }

    /// Thread inbox roots in Slack's followed-threads order. Before the first
    /// fetch (`order` is `None`), cached followed roots stand in, newest
    /// activity first. Threads unfollowed since are dropped either way.
    pub(crate) fn followed_roots(
        &self,
        order: Option<&[(String, String)]>,
    ) -> Vec<(String, SlackMessage)> {
        let inbox_root = |record: &ThreadRecord| {
            let mut root = record.root.as_deref()?.clone();
            root.reply_count = Some(record.reply_count);
            Some((record.key.channel_id.clone(), root))
        };
        let mut roots = self
            .followed_records(order)
            .filter_map(inbox_root)
            .collect::<Vec<_>>();
        if order.is_some() {
            return roots;
        }
        roots.sort_by(|(left_channel, left), (right_channel, right)| {
            right
                .latest_reply
                .as_deref()
                .unwrap_or(&right.ts)
                .cmp(left.latest_reply.as_deref().unwrap_or(&left.ts))
                .then_with(|| left_channel.cmp(right_channel))
                .then_with(|| left.ts.cmp(&right.ts))
        });
        roots
    }

    /// Include observed conversations even if the followed list is unavailable or paged.
    pub(crate) fn inbox_unread<'a>(
        &'a self,
        user: Option<&'a str>,
    ) -> impl Iterator<Item = &'a ThreadRecord> {
        self.records.values().filter(move |record| {
            record.has_unread_replies()
                && !user.is_some_and(|id| record.latest_reply_author.as_deref() == Some(id))
                && record.subscribed.unwrap_or_else(|| {
                    user.is_some_and(|id| {
                        record.participant_user_ids.contains(id)
                            || record.root.as_ref().and_then(|m| m.user.as_deref()) == Some(id)
                    })
                })
        })
    }

    #[cfg(test)]
    /// Number of followed threads with unread replies, counting the same
    /// threads `followed_roots` lists.
    pub(crate) fn unread_followed_count(&self, order: Option<&[(String, String)]>) -> usize {
        self.followed_records(order)
            .filter(|record| record.root.is_some() && record.has_unread_replies())
            .count()
    }

    fn followed_records<'a>(
        &'a self,
        order: Option<&'a [(String, String)]>,
    ) -> Box<dyn Iterator<Item = &'a ThreadRecord> + 'a> {
        match order {
            Some(order) => Box::new(
                order
                    .iter()
                    .filter_map(|(channel_id, root_ts)| self.get(channel_id, root_ts))
                    .filter(|record| record.subscribed != Some(false)),
            ),
            None => Box::new(
                self.records
                    .values()
                    .filter(|record| record.subscribed == Some(true)),
            ),
        }
    }

    /// Records a root from Slack's followed-threads list as subscribed.
    pub(crate) fn observe_followed_root(
        &mut self,
        channel_id: &str,
        root: &SlackMessage,
    ) -> Option<ThreadRecord> {
        let mut root = root.clone();
        root.subscribed = Some(true);
        let root_ts = root.ts.clone();
        self.observe_thread(channel_id, &root_ts, &[root], false)
    }

    /// Additively discovers roots and orphan replies in any history page.
    pub(crate) fn observe_history(
        &mut self,
        channel_id: &str,
        messages: &[SlackMessage],
    ) -> Vec<ThreadRecord> {
        let mut changed_keys = HashSet::new();
        for message in messages {
            if let Some((key, changed)) = self.observe_message(channel_id, message, false) {
                if changed {
                    changed_keys.insert(key);
                }
            }
        }
        changed_keys
            .into_iter()
            .filter_map(|key| self.records.get(&key).cloned())
            .collect()
    }

    /// Applies replies from `conversations.replies`. `complete` means every
    /// page was collected, so the observed replies are an exact reply count.
    pub(crate) fn observe_thread(
        &mut self,
        channel_id: &str,
        root_ts: &str,
        messages: &[SlackMessage],
        complete: bool,
    ) -> Option<ThreadRecord> {
        let key = ThreadKey::new(channel_id, root_ts)?;
        let previous = self.records.get(&key).cloned();
        self.records
            .entry(key.clone())
            .or_insert_with(|| ThreadRecord::placeholder(key.clone()));
        for message in messages {
            self.observe_message(channel_id, message, true);
        }

        let record = self.records.get_mut(&key)?;
        if complete {
            record.reply_count = record.reply_count.max(record.seen_reply_ts.len() as u64);
        }
        if previous.as_ref() != self.records.get(&key) {
            self.records.get(&key).cloned()
        } else {
            None
        }
    }

    /// Applies a realtime message, counting each new reply exactly once.
    pub(crate) fn observe_realtime(
        &mut self,
        channel_id: &str,
        message: &SlackMessage,
        current_user_id: Option<&str>,
    ) -> Option<ThreadRecord> {
        let Some(root_ts) = reply_root_ts(message) else {
            let (key, changed) = self.observe_message(channel_id, message, false)?;
            return changed.then(|| self.records.get(&key).cloned()).flatten();
        };
        let key = ThreadKey::new(channel_id, root_ts)?;
        let previous = self.records.get(&key).cloned();
        let (duplicate, previous_reply_count) = previous
            .as_ref()
            .map(|record| {
                (
                    record.seen_reply_ts.contains(&message.ts)
                        || (record.seen_reply_ts.is_empty()
                            && record.latest_reply.as_deref().is_some_and(|latest| {
                                !slack_timestamp_is_after(&message.ts, latest)
                            })),
                    record.reply_count,
                )
            })
            .unwrap_or((false, 0));
        self.observe_message(channel_id, message, true);
        if duplicate || message.user.as_deref() == current_user_id {
            return if previous.as_ref() != self.records.get(&key) {
                self.records.get(&key).cloned()
            } else {
                None
            };
        }
        let record = self.records.get_mut(&key)?;
        record.reply_count = record
            .reply_count
            .max(previous_reply_count.saturating_add(1));
        if previous.as_ref() != self.records.get(&key) {
            self.records.get(&key).cloned()
        } else {
            None
        }
    }

    fn observe_message(
        &mut self,
        channel_id: &str,
        message: &SlackMessage,
        thread_response: bool,
    ) -> Option<(ThreadKey, bool)> {
        let root_ts = if thread_response {
            message
                .thread_ts
                .as_deref()
                .filter(|ts| !ts.is_empty())
                .unwrap_or(message.ts.as_str())
        } else if let Some(root_ts) = reply_root_ts(message) {
            root_ts
        } else if message.has_thread() {
            message.ts.as_str()
        } else {
            return None;
        };
        let key = ThreadKey::new(channel_id, root_ts)?;
        let previous = self.records.get(&key).cloned();
        let record = self
            .records
            .entry(key.clone())
            .or_insert_with(|| ThreadRecord::placeholder(key.clone()));
        if message.ts == root_ts {
            merge_root_metadata(record, message);
        } else {
            if let Some(user_id) = message
                .user
                .as_deref()
                .map(str::trim)
                .filter(|user_id| !user_id.is_empty())
            {
                record.participant_user_ids.insert(user_id.to_string());
            }
            record.seen_reply_ts.insert(message.ts.clone());
            record.reply_count = record.reply_count.max(record.seen_reply_ts.len() as u64);
            if record
                .latest_reply
                .as_deref()
                .is_none_or(|latest| slack_timestamp_is_after(&message.ts, latest))
            {
                record.latest_reply = Some(message.ts.clone());
                record.latest_reply_author = message.user.clone();
            }
        }
        let changed = previous.as_ref() != self.records.get(&key);
        Some((key, changed))
    }
}

fn reply_root_ts(message: &SlackMessage) -> Option<&str> {
    message
        .thread_ts
        .as_deref()
        .filter(|thread_ts| !thread_ts.is_empty() && *thread_ts != message.ts)
}

fn merge_root_metadata(record: &mut ThreadRecord, root: &SlackMessage) {
    record.reply_count = record.reply_count.max(root.reply_count.unwrap_or_default());
    let incoming_latest_is_newer =
        match (record.latest_reply.as_deref(), root.latest_reply.as_deref()) {
            (None, Some(_)) => true,
            (Some(current), Some(incoming)) => slack_timestamp_is_after(incoming, current),
            _ => false,
        };
    if incoming_latest_is_newer {
        record.latest_reply = root.latest_reply.clone();
        record.latest_reply_author = None;
    }
    if root.subscribed.is_some() {
        record.subscribed = root.subscribed;
    }
    record.participant_user_ids.extend(
        root.reply_users
            .iter()
            .flatten()
            .filter(|user_id| !user_id.trim().is_empty())
            .cloned(),
    );
    // The record keeps the root as a cached message: `document` and `author`
    // without the wire content they were built from. A root that only
    // differs in that content is the one already held.
    if !record
        .root
        .as_deref()
        .is_some_and(|current| current.renders_same(root))
    {
        record.root = Some(Arc::new(normalize_cached_message(root.clone())));
    }
    if let Some(server_last_read) = root.last_read.as_deref() {
        record.merge_server_last_read(server_last_read);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(ts: &str, reply_count: u64) -> SlackMessage {
        SlackMessage {
            ts: ts.into(),
            reply_count: Some(reply_count),
            ..Default::default()
        }
    }

    fn reply(ts: &str, root_ts: &str, user: &str) -> SlackMessage {
        SlackMessage {
            ts: ts.into(),
            thread_ts: Some(root_ts.into()),
            user: Some(user.into()),
            ..Default::default()
        }
    }

    #[test]
    fn perf_guard_catalog_roots_drop_wire_content_and_keep_their_allocation() {
        let mut fresh = root("1.0", 2);
        fresh.text = Some("deploy done".into());
        fresh.blocks = Some(serde_json::json!([{
            "type": "rich_text",
            "elements": [{
                "type": "rich_text_section",
                "elements": [{"type": "text", "text": "deploy done"}]
            }]
        }]));
        fresh.refresh_canonical_content();
        assert!(fresh.document.has_visible_content());

        let mut catalog = ThreadCatalog::default();
        assert!(catalog
            .observe_thread("C1", "1.0", &[fresh.clone()], false)
            .is_some());
        let stored = catalog.get("C1", "1.0").unwrap().root.clone().unwrap();
        assert!(stored.blocks.is_none(), "the document stands in for blocks");
        assert_eq!(stored.document, fresh.document);

        // The same root from Slack again, wire content included, is no change.
        assert!(catalog
            .observe_thread("C1", "1.0", &[fresh.clone()], false)
            .is_none());
        let kept = catalog.get("C1", "1.0").unwrap().root.as_ref().unwrap();
        assert!(Arc::ptr_eq(&stored, kept));

        // A record cached before roots were stored this way loses it on load.
        let mut cached = ThreadRecord::placeholder(ThreadKey::new("C1", "2.0").unwrap());
        cached.root = Some(Arc::new(fresh));
        let restored: ThreadRecord =
            serde_json::from_str(&serde_json::to_string(&cached).unwrap()).unwrap();
        assert!(cached.root.as_ref().unwrap().blocks.is_some());
        assert!(restored.root.as_ref().unwrap().blocks.is_none());
        assert!(restored.root.unwrap().renders_same(&cached.root.unwrap()));
    }

    #[test]
    fn history_additively_discovers_roots_and_orphan_replies() {
        let mut catalog = ThreadCatalog::default();
        catalog.observe_history("C1", &[root("1.0", 2), reply("3.0", "2.0", "U2")]);
        assert_eq!(catalog.get("C1", "1.0").unwrap().reply_count, 2);
        assert_eq!(
            catalog.get("C1", "2.0").unwrap().latest_reply.as_deref(),
            Some("3.0")
        );
        catalog.observe_history("C1", &[]);
        assert!(catalog.get("C1", "1.0").is_some());
    }

    #[test]
    fn explicit_metadata_supplies_subscription_and_latest_reply() {
        let mut catalog = ThreadCatalog::default();
        let mut root = root("1.0", 2);
        root.subscribed = Some(true);
        root.latest_reply = Some("3.0".into());
        catalog.observe_thread("C1", "1.0", &[root], false);
        let record = catalog.get("C1", "1.0").unwrap();
        assert!(record.is_known_subscribed());
        assert_eq!(record.latest_reply.as_deref(), Some("3.0"));
        assert_eq!(record.reply_count, 2);
    }

    #[test]
    fn realtime_replies_count_each_reply_once() {
        let mut catalog = ThreadCatalog::default();
        let mut root = root("1.0", 1);
        root.subscribed = Some(true);
        catalog.observe_thread("C1", "1.0", &[root], false);
        let reply = reply("2.0", "1.0", "U2");
        catalog.observe_realtime("C1", &reply, Some("ME"));
        catalog.observe_realtime("C1", &reply, Some("ME"));
        assert_eq!(catalog.get("C1", "1.0").unwrap().reply_count, 2);
    }

    #[test]
    fn realtime_deduplication_does_not_drop_out_of_order_replies() {
        let mut catalog = ThreadCatalog::default();
        let mut root = root("1.0", 0);
        root.subscribed = Some(true);
        catalog.observe_thread("C1", "1.0", &[root], false);

        catalog.observe_realtime("C1", &reply("3.0", "1.0", "U2"), Some("ME"));
        catalog.observe_realtime("C1", &reply("2.0", "1.0", "U3"), Some("ME"));

        let record = catalog.get("C1", "1.0").unwrap();
        assert_eq!(record.reply_count, 2);
        assert!(record.has_seen_reply("2.0"));
        assert!(record.has_seen_reply("3.0"));
    }

    #[test]
    fn complete_pagination_counts_replies_observed_across_pages() {
        let mut catalog = ThreadCatalog::default();
        let mut root = root("1.0", 3);
        root.subscribed = Some(true);
        catalog.observe_thread("C1", "1.0", &[root, reply("3.0", "1.0", "U2")], false);
        catalog.observe_thread(
            "C1",
            "1.0",
            &[reply("2.0", "1.0", "U3"), reply("1.4", "1.0", "U4")],
            true,
        );
        assert_eq!(catalog.get("C1", "1.0").unwrap().reply_count, 3);
    }

    #[test]
    fn unread_reply_count_is_accurate_on_cold_start_even_though_seen_reply_ts_is_empty() {
        // A thread seen only via channel history (never streamed over realtime
        // this session) has an empty `seen_reply_ts`: deriving unread count
        // from that set would wrongly report 0 unread here. reply_count minus
        // read_reply_count must still report all 20 as unread.
        let mut catalog = ThreadCatalog::default();
        catalog.observe_history("C1", &[root("1.0", 20)]);
        let record = catalog.get("C1", "1.0").unwrap();
        assert!(!record.has_seen_reply("x"));
        assert_eq!(record.unread_reply_count(), 20);
    }

    #[test]
    fn mark_read_zeroes_unread_count_and_a_later_reply_shows_one_unread() {
        let mut record = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        record.reply_count = 5;
        record.latest_reply = Some("5.0".into());
        assert_eq!(record.unread_reply_count(), 5);

        record.mark_read();
        assert_eq!(record.unread_reply_count(), 0);
        assert_eq!(record.last_read.as_deref(), Some("5.0"));
        assert_eq!(record.read_reply_count, 5);

        // A new reply arrives without another mark_read() call.
        record.reply_count = 6;
        record.latest_reply = Some("6.0".into());
        assert_eq!(record.unread_reply_count(), 1);
    }

    #[test]
    fn followed_root_with_server_last_read_clears_unread_from_another_client() {
        let mut catalog = ThreadCatalog::default();
        let mut followed = root("1.0", 3);
        followed.latest_reply = Some("3.0".into());
        followed.last_read = Some("3.0".into());

        let record = catalog.observe_followed_root("C1", &followed).unwrap();

        assert!(!record.has_unread_replies());
        assert_eq!(record.unread_reply_count(), 0);
        assert_eq!(record.last_read.as_deref(), Some("3.0"));
    }

    #[test]
    fn server_last_read_only_moves_the_local_mark_forward() {
        let mut record = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        record.reply_count = 5;
        record.latest_reply = Some("5.0".into());
        record.mark_read();

        assert!(!record.merge_server_last_read("2.0"));
        assert!(!record.merge_server_last_read("5.0"));
        assert!(!record.merge_server_last_read(" "));
        assert_eq!(record.last_read.as_deref(), Some("5.0"));
        assert_eq!(record.unread_reply_count(), 0);
    }

    #[test]
    fn partial_server_last_read_counts_only_seen_replies_it_covers() {
        let mut catalog = ThreadCatalog::default();
        catalog.observe_thread(
            "C1",
            "1.0",
            &[
                root("1.0", 3),
                reply("2.0", "1.0", "U1"),
                reply("3.0", "1.0", "U2"),
                reply("4.0", "1.0", "U1"),
            ],
            true,
        );
        let mut record = catalog.get("C1", "1.0").unwrap().clone();

        assert!(record.merge_server_last_read("3.0"));

        assert!(record.has_unread_replies());
        assert_eq!(record.unread_reply_count(), 1);
    }

    #[test]
    fn server_thread_counts_clear_threads_slack_reports_read() {
        let mut catalog = ThreadCatalog::default();
        for (channel_id, root_ts, latest) in [
            ("C1", "1.0", "5.0"),  // read on Slack: cleared
            ("C2", "1.0", "5.0"),  // C2 still has unread threads: kept
            ("C1", "2.0", "50.0"), // reply after the snapshot: kept
        ] {
            let mut record =
                ThreadRecord::placeholder(ThreadKey::new(channel_id, root_ts).unwrap());
            record.reply_count = 1;
            record.latest_reply = Some(latest.into());
            catalog.upsert_records([record]);
        }

        let changed = catalog.apply_server_thread_counts(&ServerThreadCounts {
            unread_channel_ids: HashSet::from(["C2".to_string()]),
            snapshot_ts: "10.0".into(),
        });

        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].key, ThreadKey::new("C1", "1.0").unwrap());
        assert!(!catalog.get("C1", "1.0").unwrap().has_unread_replies());
        assert!(catalog.get("C2", "1.0").unwrap().has_unread_replies());
        assert!(catalog.get("C1", "2.0").unwrap().has_unread_replies());
    }

    #[test]
    fn server_thread_counts_skip_threads_already_read() {
        let mut catalog = ThreadCatalog::default();
        let mut record = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        record.reply_count = 1;
        record.latest_reply = Some("5.0".into());
        record.mark_read();
        catalog.upsert_records([record]);

        let changed = catalog.apply_server_thread_counts(&ServerThreadCounts {
            unread_channel_ids: HashSet::new(),
            snapshot_ts: "10.0".into(),
        });

        assert!(changed.is_empty());
    }

    #[test]
    fn catalog_mark_read_reports_only_real_changes() {
        let mut catalog = ThreadCatalog::default();
        let mut record = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        record.reply_count = 2;
        record.latest_reply = Some("3.0".into());
        catalog.upsert_records([record]);

        assert!(catalog.mark_read("C1", "1.0", "3.0"));
        // Already read: nothing changed, so nothing to send or refresh.
        assert!(!catalog.mark_read("C1", "1.0", "3.0"));
        assert!(!catalog.mark_read("C9", "1.0", "3.0"));
    }

    #[test]
    fn catalog_mark_read_skips_replies_newer_than_what_was_seen() {
        let mut catalog = ThreadCatalog::default();
        let mut record = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        record.reply_count = 2;
        record.latest_reply = Some("3.0".into());
        catalog.upsert_records([record]);

        // The pane only rendered up to 2.0; reply 3.0 has not been seen.
        assert!(!catalog.mark_read("C1", "1.0", "2.0"));
        assert_eq!(catalog.get("C1", "1.0").unwrap().unread_reply_count(), 2);

        assert!(catalog.mark_read("C1", "1.0", "3.0"));
        assert_eq!(catalog.get("C1", "1.0").unwrap().unread_reply_count(), 0);
    }

    #[test]
    fn inbox_counts_personal_replies_without_followed_page() {
        let mut catalog = ThreadCatalog::default();
        for (id, sub, user) in [
            ("1", None, "me"),
            ("2", Some(false), "me"),
            ("3", None, "other"),
            ("4", Some(true), "other"),
        ] {
            let mut r = ThreadRecord::placeholder(ThreadKey::new("C1", id).unwrap());
            r.latest_reply = Some("10.0".into());
            r.participant_user_ids.insert(user.to_owned());
            r.subscribed = sub;
            catalog.upsert_records([r]);
        }
        assert_eq!(catalog.inbox_unread(Some("me")).count(), 2);
        assert_eq!(catalog.inbox_unread(None).count(), 1);
        for record in catalog.records.values_mut() {
            record.mark_read();
        }
        assert_eq!(catalog.inbox_unread(Some("me")).count(), 0);
    }

    #[test]
    fn unread_summaries_for_user_filters_correctly() {
        let mut catalog = ThreadCatalog::default();
        let mut rec1 = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        rec1.reply_count = 2;
        rec1.latest_reply = Some("2.0".into());
        rec1.participant_user_ids.insert("U1".into());

        let mut rec2 = ThreadRecord::placeholder(ThreadKey::new("C1", "2.0").unwrap());
        rec2.reply_count = 3;
        rec2.latest_reply = Some("3.0".into());
        rec2.participant_user_ids.insert("U2".into()); // not U1

        let mut rec3 = ThreadRecord::placeholder(ThreadKey::new("C2", "3.0").unwrap());
        rec3.reply_count = 4;
        rec3.latest_reply = Some("4.0".into());
        rec3.participant_user_ids.insert("U1".into());
        rec3.mark_read(); // read

        catalog.upsert_records([rec1, rec2, rec3]);

        let summaries: Vec<_> = catalog.unread_summaries_for_user("U1").collect();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0], ("C1", "1.0", 2, 2));
    }

    #[test]
    fn records_round_trip_with_stable_composite_keys() {
        let mut catalog = ThreadCatalog::default();
        catalog.observe_history("C2", &[root("2.0", 1)]);
        catalog.observe_history("C1", &[root("1.0", 1)]);
        catalog.observe_realtime("C1", &reply("2.0", "1.0", "U_SELF"), Some("U_SELF"));
        let records = catalog.into_records();
        assert_eq!(records[0].key, ThreadKey::new("C1", "1.0").unwrap());
        assert!(records[0].participant_user_ids.contains("U_SELF"));
        assert!(ThreadCatalog::from_records(records)
            .get("C2", "2.0")
            .is_some());
    }

    #[test]
    fn legacy_records_default_missing_thread_participants() {
        let mut catalog = ThreadCatalog::default();
        catalog.observe_history("C1", &[root("1.0", 1)]);
        let record = catalog.into_records().pop().unwrap();
        let mut value = serde_json::to_value(record).unwrap();
        value
            .as_object_mut()
            .unwrap()
            .remove("participant_user_ids");

        let restored: ThreadRecord = serde_json::from_value(value).unwrap();
        assert!(restored.participant_user_ids.is_empty());
    }

    #[test]
    fn followed_roots_and_unread_count_follow_server_order_and_drop_unfollowed() {
        let mut catalog = ThreadCatalog::default();
        let mut followed = root("1.0", 3);
        followed.latest_reply = Some("4.0".into());
        catalog.observe_followed_root("C1", &followed);
        catalog.observe_followed_root("C2", &root("2.0", 1));
        let mut unfollowed = root("3.0", 1);
        unfollowed.subscribed = Some(false);
        unfollowed.latest_reply = Some("6.0".into());
        catalog.observe_thread("C3", "3.0", &[unfollowed], false);
        catalog.observe_thread("C4", "5.0", &[root("5.0", 1)], false);

        let order = [
            ("C2".to_string(), "2.0".to_string()),
            ("C3".to_string(), "3.0".to_string()),
            ("C1".to_string(), "1.0".to_string()),
        ];
        let keys = |roots: Vec<(String, SlackMessage)>| {
            roots
                .into_iter()
                .map(|(channel_id, root)| (channel_id, root.ts))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(catalog.followed_roots(Some(&order))),
            [("C2".into(), "2.0".into()), ("C1".into(), "1.0".into())]
        );
        assert_eq!(catalog.unread_followed_count(Some(&order)), 1);
        assert_eq!(catalog.unread_followed_count(None), 1);
        let cached = catalog.followed_roots(None);
        assert_eq!(cached[0].1.reply_count, Some(3));
        assert_eq!(
            keys(cached),
            [("C1".into(), "1.0".into()), ("C2".into(), "2.0".into())]
        );
    }

    #[test]
    fn canonical_timestamp_comparison_realtime_duplicate() {
        let mut catalog = ThreadCatalog::default();
        let mut root_msg = root("1.0", 1);
        root_msg.subscribed = Some(true);
        root_msg.latest_reply = Some("10.000000".into());
        catalog.observe_thread("C1", "1.0", &[root_msg], false);

        catalog.observe_realtime("C1", &reply("9.999999", "1.0", "U2"), Some("ME"));
        assert_eq!(catalog.get("C1", "1.0").unwrap().reply_count, 1);
    }

    #[test]
    fn canonical_timestamp_comparison_observe_message_latest() {
        let mut catalog = ThreadCatalog::default();
        let mut root_msg = root("1.0", 1);
        root_msg.latest_reply = Some("10.000000".into());
        catalog.observe_thread("C1", "1.0", &[root_msg], false);

        catalog.observe_message("C1", &reply("9.999999", "1.0", "U2"), true);

        assert_eq!(
            catalog.get("C1", "1.0").unwrap().latest_reply.as_deref(),
            Some("10.000000")
        );
    }

    #[test]
    fn canonical_timestamp_comparison_merge_root_metadata_latest() {
        let mut catalog = ThreadCatalog::default();
        let mut root_msg = root("1.0", 1);
        root_msg.latest_reply = Some("10.000000".into());
        catalog.observe_thread("C1", "1.0", &[root_msg], false);

        let mut root_msg_new = root("1.0", 1);
        root_msg_new.latest_reply = Some("9.999999".into());
        catalog.observe_thread("C1", "1.0", &[root_msg_new], false);

        assert_eq!(
            catalog.get("C1", "1.0").unwrap().latest_reply.as_deref(),
            Some("10.000000")
        );
    }

    #[test]
    fn thread_record_unread_replies_check() {
        let mut record = ThreadRecord::placeholder(ThreadKey::new("C1", "1.0").unwrap());
        assert!(!record.has_unread_replies());

        record.latest_reply = Some("10.000000".to_string());
        assert!(record.has_unread_replies());

        record.last_read = Some("9.000000".to_string());
        assert!(record.has_unread_replies());

        record.last_read = Some("10.000000".to_string());
        assert!(!record.has_unread_replies());

        record.last_read = Some("11.000000".to_string());
        assert!(!record.has_unread_replies());
    }
}
