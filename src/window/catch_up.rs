use super::*;
use crate::activity::ActivityKind;
use crate::attention::{contains_direct_mention, AttentionPolicy};
use crate::models::{slack_timestamp_is_after, SearchMessageLocation};
use crate::unread_ledger::counts_toward_unread;

fn priority(
    text: &str,
    personal: bool,
    direct: bool,
    policy: &AttentionPolicy,
) -> (u8, &'static str) {
    let urgent = text.split(|c: char| !c.is_alphanumeric()).any(|word| {
        [
            "p0",
            "sev0",
            "sev1",
            "outage",
            "emergency",
            "urgent",
            "incident",
            "urgence",
            "panne",
        ]
        .iter()
        .any(|term| word.eq_ignore_ascii_case(term))
    });
    let (alias, keyword) = policy.configured_matches(text);
    let reason = if personal || alias {
        (3, "mention")
    } else if direct {
        (2, "DM")
    } else if keyword {
        (1, "watched keyword")
    } else {
        (0, "channel")
    };
    (reason.0 + if urgent { 4 } else { 0 }, reason.1)
}

fn unread(message: &SlackMessage, last_read: Option<&str>, me: &str) -> bool {
    last_read.is_none_or(|ts| slack_timestamp_is_after(&message.ts, ts))
        && counts_toward_unread(message, Some(me))
}

const LIMIT: usize = 40;
struct Tail {
    channel: String,
    last_read: Option<String>,
    expected: u64,
    direct: bool,
    messages: crate::workspace_state::SharedMessages,
}

struct Snapshot {
    me: String,
    tails: Vec<Tail>,
    mentions: Vec<crate::activity::ActivityItem>,
    partial: bool,
}

struct Pick<'a> {
    text: &'a str,
    channel: &'a str,
    ts: &'a str,
    root: Option<&'a str>,
    category: &'static str,
}

#[derive(Default)]
struct Top<'a> {
    items: std::collections::BTreeMap<(u8, (u64, u64), &'a str), Pick<'a>>,
    partial: bool,
}

impl<'a> Top<'a> {
    fn offer(&mut self, rank: u8, pick: Pick<'a>) {
        let key = (rank, activity::sort_key(pick.ts), pick.channel);
        if self.items.len() == LIMIT {
            self.partial = true;
            if self
                .items
                .first_key_value()
                .is_some_and(|(first, _)| key <= *first)
            {
                return;
            }
            self.items.pop_first();
        }
        self.items.insert(key, pick);
    }
}

impl Snapshot {
    fn rank(&self, policy: &AttentionPolicy) -> Top<'_> {
        let mut top = Top {
            partial: self.partial,
            ..Default::default()
        };
        let mut seen = std::collections::HashSet::new();
        for item in &self.mentions {
            let ActivityKind::Mention {
                broadcast,
                ref group,
            } = item.kind
            else {
                continue;
            };
            let (rank, category) =
                priority(&item.text, !broadcast && group.is_none(), false, policy);
            seen.insert((item.channel_id.as_str(), item.ts.as_str()));
            top.offer(
                rank,
                Pick {
                    channel: &item.channel_id,
                    ts: &item.ts,
                    root: item.thread_ts.as_deref(),
                    text: &item.text,
                    category,
                },
            );
        }
        for tail in &self.tails {
            let mut count = 0;
            for message in tail.messages.iter().rev() {
                if !unread(message, tail.last_read.as_deref(), &self.me) {
                    continue;
                }
                count += 1;
                if seen.contains(&(tail.channel.as_str(), message.ts.as_str())) {
                    continue;
                }
                let Some(text) = message.text.as_deref().filter(|s| !s.trim().is_empty()) else {
                    top.partial = true;
                    continue;
                };
                let (rank, category) = priority(
                    text,
                    contains_direct_mention(text, Some(&self.me)),
                    tail.direct,
                    policy,
                );
                top.offer(
                    rank,
                    Pick {
                        channel: &tail.channel,
                        ts: &message.ts,
                        root: message.thread_root_ts(),
                        text,
                        category,
                    },
                );
            }
            top.partial |= count == 0 || count < tail.expected;
        }
        top
    }

    fn prepare(
        self,
        prefs: crate::attention::AttentionPreferences,
    ) -> (Vec<String>, Vec<SearchMessageLocation>, bool) {
        let top = self.rank(&AttentionPolicy::new(prefs));
        let mut partial = top.partial;
        let mut lines = Vec::new();
        let mut locations = Vec::new();
        let mut remaining = crate::local_ai::MAX_INPUT;
        let now = current_unix_seconds() as u64;
        let mention = format!("<@{}>", self.me);
        for ((_, (seconds, _), _), pick) in top.items.into_iter().rev() {
            if remaining < 128 {
                partial = true;
                break;
            }
            let Some(location) = SearchMessageLocation::new(pick.channel, pick.ts, pick.root)
            else {
                continue;
            };
            let index = lines.len() + 1;
            let age = now.saturating_sub(seconds) / 60;
            let mut line = format!("[{index}] {} · {age}m ago · ", pick.category);
            let mut end = pick.text.len().min(remaining.min(1200) - line.len());
            while !pick.text.is_char_boundary(end) {
                end -= 1;
            }
            partial |= end < pick.text.len();
            line.push_str(&pick.text[..end].replace(&mention, "@you"));
            remaining -= line.len();
            locations.push(location);
            lines.push(line);
        }
        (lines, locations, partial)
    }
}

impl ConduitWindow {
    fn unread_snapshot(&self, me: String) -> Snapshot {
        let workspace = &self.imp().workspace;
        let states = workspace.read_states.borrow();
        let view = workspace.view.borrow();
        let conversations = workspace.conversations.borrow();
        // Activity is capped at 200 items. Do not materialize the thread
        // catalog: its roots are not the unread reply bodies.
        let mentions = workspace
            .activity
            .borrow()
            .items()
            .iter()
            .filter(|item| {
                matches!(item.kind, ActivityKind::Mention { .. })
                    && item.author_id.as_deref() != Some(&me)
                    && !item.text.trim().is_empty()
                    && activity::is_unread(item, &states)
            })
            .cloned()
            .collect();
        let mut partial = false;
        let tails = states
            .unread_entries()
            .filter_map(|(id, state)| {
                let Some(messages) = view.shared_channel_tail(id) else {
                    partial = true;
                    return None;
                };
                let direct = id.starts_with('D')
                    || conversations
                        .get(id)
                        .map(sidebar::conversation_kind)
                        .is_some_and(|kind| {
                            matches!(
                                kind,
                                ConversationKind::DirectMessage
                                    | ConversationKind::GroupDirectMessage
                            )
                        });
                Some(Tail {
                    channel: id.to_owned(),
                    direct,
                    last_read: state.last_read.clone(),
                    expected: state.server_unread_count,
                    messages,
                })
            })
            .collect();
        Snapshot {
            me,
            tails,
            mentions,
            partial,
        }
    }

    pub(super) fn catch_up(&self) {
        let imp = self.imp();
        if !imp.catch_up_button.is_sensitive() {
            return;
        }
        let Some(settings) = imp.settings.borrow().clone() else {
            return;
        };
        let Some(me) = imp.current_user_id.borrow().clone() else {
            self.set_status(&gettext(
                "Wait for your workspace to load before catching up.",
            ));
            return;
        };
        let session = imp.request_coordinator.borrow().session;
        let snapshot = self.unread_snapshot(me);
        let prefs = crate::attention_settings::load(&settings);
        let weak = self.downgrade();
        imp.catch_up_button.set_sensitive(false);
        glib::spawn_future_local(async move {
            let result = gio::spawn_blocking(move || snapshot.prepare(prefs)).await;
            let Some(window) = weak.upgrade() else {
                return;
            };
            window.imp().catch_up_button.set_sensitive(true);
            if window.imp().request_coordinator.borrow().session != session {
                return;
            }
            let Ok((lines, locations, partial)) = result else {
                window.set_status(&gettext("Could not prepare unread messages."));
                return;
            };
            let sources = locations
                .into_iter()
                .zip(&lines)
                .enumerate()
                .map(|(i, (location, line))| {
                    let title = window.conversation_title(location.channel_id());
                    let snippet = line
                        .splitn(3, " · ")
                        .last()
                        .unwrap_or("")
                        .chars()
                        .take(90)
                        .collect::<String>();
                    (format!("[{}] {title} · {snippet}", i + 1), location)
                })
                .collect();
            crate::local_ai::brief(&window, &settings, lines, sources, partial);
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incidents_then_personal_requests_then_background() {
        let prefs = AttentionPolicy::new(crate::attention::AttentionPreferences {
            names_and_aliases: vec!["Sam".into()],
            keywords: vec!["release".into()],
            ..Default::default()
        });
        let score = |text: &str, dm| priority(text, false, dm, &prefs).0;
        assert!(score("SEV1 outage", false) > score("Sam please approve", false));
        assert!(score("Sam please approve", false) > score("hello", true));
        assert!(score("hello", true) > score("release", false));
        assert!(score("release", false) > score("unrelated", false));
    }
    #[test]
    fn catch_up_excludes_self_and_read_history() {
        let mut m = SlackMessage {
            ts: "2.0".into(),
            user: Some("other".into()),
            text: Some("hello".into()),
            ..Default::default()
        };
        assert!(!unread(&m, Some("2.0"), "me"));
        m.ts = "3.0".into();
        assert!(unread(&m, Some("2.0"), "me"));
        m.user = Some("me".into());
        assert!(!unread(&m, Some("2.0"), "me"));
    }

    #[test]
    fn perf_guard_catch_up_shares_tails_and_bounds_shortlist() {
        let mut view = crate::workspace_state::WorkspaceViewState::default();
        let data = (1..=1000)
            .map(|i| SlackMessage {
                ts: format!("{i}.0"),
                text: Some(if i == 1 {
                    "outage".to_owned()
                } else {
                    "normal".to_owned()
                }),
                user: Some("U2".into()),
                ..Default::default()
            })
            .collect();
        view.apply_history("C1", data, false, None, false, true);
        let messages = view.shared_channel_tail("C1").unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &messages,
            &view.shared_channel_tail("C1").unwrap()
        ));
        let snapshot = Snapshot {
            me: "U1".into(),
            mentions: vec![],
            partial: false,
            tails: vec![Tail {
                channel: "C1".into(),
                last_read: None,
                expected: 1000,
                direct: false,
                messages,
            }],
        };
        let top = snapshot.rank(&AttentionPolicy::default());
        assert_eq!(top.items.len(), LIMIT);
        assert!(top.partial);
        let (lines, sources, partial) = snapshot.prepare(Default::default());
        assert!(partial);
        assert_eq!(lines.len(), LIMIT);
        assert_eq!(sources[0].message_ts(), "1.0");
        assert_eq!(sources[1].message_ts(), "1000.0");
        assert!(lines.iter().map(String::len).sum::<usize>() <= crate::local_ai::MAX_INPUT);
    }
}
