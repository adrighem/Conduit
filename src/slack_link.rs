pub const MAX_SLACK_URI_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlackUri {
    team_id: Option<String>,
    target: SlackUriTarget,
}

impl SlackUri {
    pub fn team_id(&self) -> Option<&str> {
        self.team_id.as_deref()
    }

    pub fn target(&self) -> &SlackUriTarget {
        &self.target
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackUriTarget {
    Open,
    Channel(String),
    /// `slack://channel?...&message=<ts>[&thread_ts=<ts>]`, as the browser
    /// hands a permalink over to the desktop app.
    Message(crate::models::SearchMessageLocation),
    User(String),
    File {
        file_id: String,
        action: SlackFileAction,
    },
    App {
        app_id: String,
        tab: Option<SlackAppTab>,
    },
}

impl SlackUriTarget {
    fn needs_ready_workspace(&self) -> bool {
        !matches!(self, Self::Open | Self::App { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackAppTab {
    Home,
    About,
    Messages,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackFileAction {
    View,
    Share,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SlackUriParseError {
    #[error("invalid Slack URI")]
    Invalid,
    #[error("unsupported external URI")]
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlackUriResolution {
    Wait,
    Open,
    RejectWorkspace,
}

pub fn resolve_slack_uri(
    current_team_id: Option<&str>,
    workspace_ready: bool,
    uri: &SlackUri,
) -> SlackUriResolution {
    if let Some(target_team_id) = uri.team_id() {
        match current_team_id {
            None => return SlackUriResolution::Wait,
            Some(current_team_id) if current_team_id != target_team_id => {
                return SlackUriResolution::RejectWorkspace;
            }
            Some(_) => {}
        }
    }
    if uri.target().needs_ready_workspace() && !workspace_ready {
        SlackUriResolution::Wait
    } else {
        SlackUriResolution::Open
    }
}

pub fn slack_app_web_fallback(team_id: &str, app_id: &str) -> String {
    let mut url = url::Url::parse("https://slack.com/app_redirect")
        .expect("Slack app redirect base URL should be valid");
    url.query_pairs_mut()
        .append_pair("app", app_id)
        .append_pair("team", team_id);
    url.into()
}

pub fn parse_slack_uri(value: &str) -> Result<SlackUri, SlackUriParseError> {
    if value.len() > MAX_SLACK_URI_BYTES {
        return Err(SlackUriParseError::Invalid);
    }
    if value.is_empty() || value.trim() != value || value.chars().any(char::is_control) {
        return Err(
            if value
                .get(..value.len().min("slack:".len()))
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("slack:"))
            {
                SlackUriParseError::Invalid
            } else {
                SlackUriParseError::Unsupported
            },
        );
    }

    let url = url::Url::parse(value).map_err(|_| {
        if value
            .get(..value.len().min("slack:".len()))
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("slack:"))
        {
            SlackUriParseError::Invalid
        } else {
            SlackUriParseError::Unsupported
        }
    })?;
    if url.scheme() != "slack" {
        return Err(SlackUriParseError::Unsupported);
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !matches!(url.path(), "" | "/")
        || url.fragment().is_some()
    {
        return Err(SlackUriParseError::Invalid);
    }

    let action = url.host_str().ok_or(SlackUriParseError::Invalid)?;
    let team_id = single_query_parameter(&url, "team")?;
    let id = single_query_parameter(&url, "id")?;
    let tab = single_query_parameter(&url, "tab")?;
    if let Some(team_id) = team_id.as_deref() {
        validate_id(team_id, &['T'])?;
    }

    let target = match action {
        "open" => SlackUriTarget::Open,
        "channel" => {
            require_team(&team_id)?;
            let id = require_id(id, &['C', 'G', 'D'])?;
            // Undocumented: seen as `message=<ts>` and as `ts=p<digits>`.
            let message = match single_query_parameter(&url, "message")? {
                Some(message) => Some(message),
                None => single_query_parameter(&url, "ts")?,
            };
            let message = optional_ts(message)?;
            let thread_ts = optional_ts(single_query_parameter(&url, "thread_ts")?)?;
            match message {
                Some(message) => {
                    crate::models::SearchMessageLocation::new(&id, &message, thread_ts.as_deref())
                        .map(SlackUriTarget::Message)
                        .ok_or(SlackUriParseError::Invalid)?
                }
                None => SlackUriTarget::Channel(id),
            }
        }
        "user" => {
            require_team(&team_id)?;
            let id = require_id(id, &['U', 'W'])?;
            SlackUriTarget::User(id)
        }
        "file" | "share-file" => {
            require_team(&team_id)?;
            let file_id = require_id(id, &['F'])?;
            SlackUriTarget::File {
                file_id,
                action: if action == "file" {
                    SlackFileAction::View
                } else {
                    SlackFileAction::Share
                },
            }
        }
        "app" => {
            require_team(&team_id)?;
            let app_id = require_id(id, &['A'])?;
            let tab = tab
                .as_deref()
                .map(|tab| match tab {
                    "home" => Ok(SlackAppTab::Home),
                    "about" => Ok(SlackAppTab::About),
                    "messages" => Ok(SlackAppTab::Messages),
                    _ => Err(SlackUriParseError::Invalid),
                })
                .transpose()?;
            SlackUriTarget::App { app_id, tab }
        }
        _ => SlackUriTarget::Open,
    };

    Ok(SlackUri { team_id, target })
}

fn single_query_parameter(
    url: &url::Url,
    name: &str,
) -> Result<Option<String>, SlackUriParseError> {
    let mut values = url
        .query_pairs()
        .filter_map(|(key, value)| (key == name).then(|| value.into_owned()));
    let value = values.next();
    if values.next().is_some() || value.as_deref().is_some_and(str::is_empty) {
        return Err(SlackUriParseError::Invalid);
    }
    Ok(value)
}

fn optional_ts(value: Option<String>) -> Result<Option<String>, SlackUriParseError> {
    value
        .map(|ts| crate::models::slack_ts_from_link(&ts).ok_or(SlackUriParseError::Invalid))
        .transpose()
}

fn require_team(team_id: &Option<String>) -> Result<(), SlackUriParseError> {
    team_id
        .as_ref()
        .map(|_| ())
        .ok_or(SlackUriParseError::Invalid)
}

/// Keep command arguments out of URLs, logs and browser history.
pub(crate) fn command_channel_url(team: &str, channel: &str) -> Option<String> {
    validate_id(team, &['T']).ok()?;
    validate_id(channel, &['C', 'G', 'D']).ok()?;
    Some(format!("https://app.slack.com/client/{team}/{channel}"))
}

fn require_id(value: Option<String>, prefixes: &[char]) -> Result<String, SlackUriParseError> {
    let value = value.ok_or(SlackUriParseError::Invalid)?;
    validate_id(&value, prefixes)?;
    Ok(value)
}

fn validate_id(value: &str, prefixes: &[char]) -> Result<(), SlackUriParseError> {
    if value.len() < 2
        || value.len() > 64
        || !value.is_ascii()
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
        || !value
            .chars()
            .next()
            .is_some_and(|prefix| prefixes.contains(&prefix))
    {
        return Err(SlackUriParseError::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &str) -> SlackUri {
        parse_slack_uri(value).unwrap_or_else(|error| panic!("{value}: {error}"))
    }

    #[test]
    fn parses_every_documented_slack_uri_target() {
        let cases = [
            ("slack://open", SlackUriTarget::Open),
            ("slack://open?team=T123", SlackUriTarget::Open),
            (
                "slack://channel?team=T123&id=C456",
                SlackUriTarget::Channel("C456".into()),
            ),
            (
                "slack://channel?id=G456&team=T123",
                SlackUriTarget::Channel("G456".into()),
            ),
            (
                "slack://channel?team=T123&id=D456",
                SlackUriTarget::Channel("D456".into()),
            ),
            (
                "slack://channel?team=T123&id=C456&message=1700000002.000200&thread_ts=1700000001.000100",
                SlackUriTarget::Message(
                    crate::models::SearchMessageLocation::new(
                        "C456",
                        "1700000002.000200",
                        Some("1700000001.000100"),
                    )
                    .unwrap(),
                ),
            ),
            (
                "slack://channel?team=T123&id=D456&ts=p1700000002000200",
                SlackUriTarget::Message(
                    crate::models::SearchMessageLocation::new("D456", "1700000002.000200", None)
                        .unwrap(),
                ),
            ),
            (
                "slack://channel?team=T123&id=C456&message=1700000002.000200",
                SlackUriTarget::Message(
                    crate::models::SearchMessageLocation::new("C456", "1700000002.000200", None)
                        .unwrap(),
                ),
            ),
            (
                "slack://user?team=T123&id=U456",
                SlackUriTarget::User("U456".into()),
            ),
            (
                "slack://user?team=T123&id=W456",
                SlackUriTarget::User("W456".into()),
            ),
            (
                "slack://file?team=T123&id=F456",
                SlackUriTarget::File {
                    file_id: "F456".into(),
                    action: SlackFileAction::View,
                },
            ),
            (
                "slack://share-file?team=T123&id=F456",
                SlackUriTarget::File {
                    file_id: "F456".into(),
                    action: SlackFileAction::Share,
                },
            ),
            (
                "slack://app?team=T123&id=A456",
                SlackUriTarget::App {
                    app_id: "A456".into(),
                    tab: None,
                },
            ),
            (
                "slack://app?id=A456&tab=home&team=T123",
                SlackUriTarget::App {
                    app_id: "A456".into(),
                    tab: Some(SlackAppTab::Home),
                },
            ),
            (
                "slack://app?tab=about&team=T123&id=A456",
                SlackUriTarget::App {
                    app_id: "A456".into(),
                    tab: Some(SlackAppTab::About),
                },
            ),
            (
                "slack://app?team=T123&id=A456&tab=messages",
                SlackUriTarget::App {
                    app_id: "A456".into(),
                    tab: Some(SlackAppTab::Messages),
                },
            ),
        ];

        for (value, expected) in cases {
            let uri = parse(value);
            assert_eq!(uri.target(), &expected, "{value}");
        }
        assert_eq!(parse("slack://open").team_id(), None);
        assert_eq!(parse("slack://open?team=T123").team_id(), Some("T123"));
    }

    #[test]
    fn ignores_unknown_parameters_for_forward_compatibility() {
        let uri = parse("slack://channel?future=value&id=C456&team=T123");

        assert_eq!(uri.team_id(), Some("T123"));
        assert_eq!(uri.target(), &SlackUriTarget::Channel("C456".into()));
    }

    #[test]
    fn unknown_actions_follow_slacks_open_fallback() {
        let uri = parse("slack://future-action?team=T123&id=C456");

        assert_eq!(uri.team_id(), Some("T123"));
        assert_eq!(uri.target(), &SlackUriTarget::Open);
    }

    #[test]
    fn rejects_non_slack_malformed_and_unsafe_uris() {
        let invalid = [
            "slack:open",
            "slack:///open",
            "slack://user:secret@channel?team=T123&id=C456",
            "slack://channel:42?team=T123&id=C456",
            "slack://channel/path?team=T123&id=C456",
            "slack://channel?team=T123&id=C456#fragment",
            "slack://channel?team=T123&id=C%2F456",
            "slack://channel?team=T123&id=C456&id=C789",
            "slack://channel?team=T123&team=T789&id=C456",
        ];

        for value in invalid {
            assert_eq!(
                parse_slack_uri(value),
                Err(SlackUriParseError::Invalid),
                "{value}"
            );
        }

        for value in ["", "not a URI", "https://slack.com/", "file:///tmp/link"] {
            assert_eq!(
                parse_slack_uri(value),
                Err(SlackUriParseError::Unsupported),
                "{value}"
            );
        }
    }

    #[test]
    fn validates_required_parameters_and_identifier_types() {
        let invalid = [
            "slack://open?team=X123",
            "slack://channel?id=C456",
            "slack://channel?team=T123",
            "slack://channel?team=T123&id=U456",
            "slack://channel?team=T123&id=C-456",
            "slack://user?team=T123&id=C456",
            "slack://file?team=T123&id=A456",
            "slack://share-file?team=T123&id=F-456",
            "slack://app?team=T123&id=F456",
            "slack://app?team=T123&id=A456&tab=invalid",
        ];

        for value in invalid {
            assert_eq!(
                parse_slack_uri(value),
                Err(SlackUriParseError::Invalid),
                "{value}"
            );
        }
    }

    #[test]
    fn rejects_oversized_uris() {
        let oversized = format!("slack://open?padding={}", "a".repeat(MAX_SLACK_URI_BYTES));

        assert_eq!(
            parse_slack_uri(&oversized),
            Err(SlackUriParseError::Invalid)
        );
    }

    #[test]
    fn resolution_waits_for_workspace_and_rejects_the_wrong_team() {
        let channel = parse("slack://channel?team=T123&id=C456");

        assert_eq!(
            resolve_slack_uri(None, false, &channel),
            SlackUriResolution::Wait
        );
        assert_eq!(
            resolve_slack_uri(Some("T123"), false, &channel),
            SlackUriResolution::Wait
        );
        assert_eq!(
            resolve_slack_uri(Some("T999"), true, &channel),
            SlackUriResolution::RejectWorkspace
        );
        assert_eq!(
            resolve_slack_uri(Some("T123"), true, &channel),
            SlackUriResolution::Open
        );
    }

    #[test]
    fn open_and_app_targets_do_not_wait_for_conversation_loading() {
        assert_eq!(
            resolve_slack_uri(None, false, &parse("slack://open")),
            SlackUriResolution::Open
        );
        assert_eq!(
            resolve_slack_uri(Some("T123"), false, &parse("slack://app?team=T123&id=A456")),
            SlackUriResolution::Open
        );
        assert_eq!(
            resolve_slack_uri(None, false, &parse("slack://app?team=T123&id=A456")),
            SlackUriResolution::Wait
        );
    }

    #[test]
    fn app_fallback_uses_https_and_preserves_validated_ids() {
        assert_eq!(
            slack_app_web_fallback("T123", "A456"),
            "https://slack.com/app_redirect?app=A456&team=T123"
        );
    }
}
