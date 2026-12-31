use super::{normalize_configured_term, AttentionReason};
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Standard,
    All,
    Tags,
    Personal,
    Custom(Filter),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Filter {
    rules: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Mention {
    Me,
    Broadcast,
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    mention: Option<Mention>,
    dm: Option<bool>,
    thread: Option<bool>,
    channels: Option<Vec<String>>,
    from: Option<Vec<String>>,
    contains: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
}

impl Filter {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if text.len() > 16384 {
            return Err("Use at most 16 KiB of JSON.".into());
        }
        let mut filter: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if !(1..=64).contains(&filter.rules.len()) {
            return Err("Provide 1 to 64 rules.".into());
        }
        for rule in &mut filter.rules {
            if rule.mention.is_none()
                && rule.dm.is_none()
                && rule.thread.is_none()
                && rule.channels.is_none()
                && rule.from.is_none()
                && rule.contains.is_none()
            {
                return Err("Each rule needs a positive condition.".into());
            }
            for list in [&mut rule.contains, &mut rule.exclude]
                .into_iter()
                .flatten()
            {
                for term in list {
                    *term = normalize_configured_term(term.trim());
                }
            }
            for list in [&rule.contains, &rule.exclude, &rule.channels, &rule.from]
                .into_iter()
                .flatten()
            {
                if list.is_empty()
                    || list.len() > 64
                    || list.iter().any(|s| s.trim().is_empty() || s.len() > 128)
                {
                    return Err("Use 1–64 nonempty strings per list, up to 128 bytes each.".into());
                }
            }
        }
        Ok(filter)
    }
}

impl Mode {
    pub(crate) fn matches(
        &self,
        reasons: &[AttentionReason],
        text: &str,
        channel: &str,
        author: Option<&str>,
    ) -> Option<bool> {
        let me = reasons.contains(&AttentionReason::DirectMention);
        let broadcast = reasons.contains(&AttentionReason::BroadcastMention);
        let dm = reasons.contains(&AttentionReason::DirectMessage);
        let thread = reasons.iter().any(|r| {
            matches!(
                r,
                AttentionReason::StartedThreadReply
                    | AttentionReason::ParticipatedThreadReply
                    | AttentionReason::SubscribedThreadReply
                    | AttentionReason::OtherThreadReply
            )
        });
        Some(match self {
            Self::Standard => return None,
            Self::All => true,
            Self::Tags => me || broadcast,
            Self::Personal => me,
            Self::Custom(filter) => {
                let text = normalize_configured_term(text);
                filter.rules.iter().any(|rule| {
                    rule.dm.is_none_or(|value| value == dm)
                        && rule.thread.is_none_or(|v| v == thread)
                        && rule.mention.as_ref().is_none_or(|kind| match kind {
                            Mention::Me => me,
                            Mention::Broadcast => broadcast,
                            Mention::Any => me || broadcast,
                        })
                        && rule
                            .channels
                            .as_ref()
                            .is_none_or(|ids| ids.iter().any(|id| id == channel))
                        && rule
                            .from
                            .as_ref()
                            .is_none_or(|ids| ids.iter().any(|id| Some(id.as_str()) == author))
                        && rule
                            .contains
                            .as_ref()
                            .is_none_or(|terms| terms.iter().any(|term| text.contains(term)))
                        && rule
                            .exclude
                            .as_ref()
                            .is_none_or(|terms| !terms.iter().any(|term| text.contains(term)))
                })
            }
        })
    }
}
