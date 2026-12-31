use std::future::Future;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use futures_util::{Sink, SinkExt, StreamExt};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use serde_json::Value;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::auth::browser_session_cookie_header;
use crate::http_client;
use crate::models::{SlackMessage, SlackUser};
use crate::realtime::RealtimeTransport;
use crate::slack_message_wire::SlackMessageWire;

const CONNECTIONS_OPEN_URL: &str = "https://slack.com/api/apps.connections.open";
const CLIENT_WEBSOCKET_URL: &str = "https://slack.com/api/client.getWebSocketURL";
const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const WEBSOCKET_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const WEBSOCKET_IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Browser RTM connections carry nothing while the workspace is quiet, so
/// Slack asks clients to ping. The pong counts as traffic for the idle check.
const BROWSER_PING_INTERVAL: Duration = Duration::from_secs(10);
const WEBSOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketModeDisconnect {
    ConnectionClosed,
    RefreshRequested,
    Warning,
    LinkDisabled,
    Unknown,
}

impl SocketModeDisconnect {
    fn from_reason(reason: Option<&str>) -> Self {
        match reason {
            Some("refresh_requested") => Self::RefreshRequested,
            Some("warning") => Self::Warning,
            Some("link_disabled") => Self::LinkDisabled,
            Some(_) => Self::Unknown,
            None => Self::ConnectionClosed,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SocketModeEvent {
    Message(Box<SocketModeMessageEvent>),
    Reaction(SocketModeReactionEvent),
    UserChanged(Box<SlackUser>),
    UserHuddleChanged(Box<SlackUser>),
    RefreshConversations,
    /// `channel_marked`, `group_marked`, `im_marked` or `mpim_marked`: the
    /// read watermark moved, usually from another client.
    ConversationMarked {
        channel_id: String,
        ts: String,
    },
    /// `file_change` or `file_deleted`: a file, possibly a canvas, changed.
    FileChanged {
        file_id: String,
    },
    /// `thread_marked`: a thread was read from another client.
    ThreadMarked {
        channel_id: String,
        thread_ts: String,
        last_read: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RealtimeProtocol {
    SocketMode,
    BrowserRtm,
}

impl RealtimeProtocol {
    fn from_credentials(credentials: &SocketModeCredentials) -> Self {
        match credentials {
            SocketModeCredentials::AppToken(_) => Self::SocketMode,
            SocketModeCredentials::BrowserSession { .. } => Self::BrowserRtm,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketModeMessageKind {
    Posted,
    Changed,
    Deleted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SocketModeMessageEvent {
    pub channel_id: String,
    pub message: SlackMessage,
    pub kind: SocketModeMessageKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SocketModeReactionEvent {
    pub channel_id: String,
    pub ts: String,
    pub name: String,
    pub user_id: String,
    /// Author of the reacted message (`item_user`), when Slack names it.
    /// Boxed so `SocketModeEvent` stays within the size the realtime queue
    /// is tuned for.
    pub item_user: Option<Box<str>>,
    pub added: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocketModeCredentials {
    AppToken(String),
    BrowserSession {
        xoxc_token: String,
        xoxd_token: String,
        user_agent: Option<String>,
    },
}

impl SocketModeCredentials {
    pub(crate) fn transport(&self) -> RealtimeTransport {
        match self {
            Self::AppToken(_) => RealtimeTransport::SocketMode,
            Self::BrowserSession { .. } => RealtimeTransport::BrowserSession,
        }
    }
}

fn build_websocket_request(
    url: &str,
    credentials: &SocketModeCredentials,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let request = match credentials {
        SocketModeCredentials::AppToken(_) => url
            .into_client_request()
            .context("failed to build WebSocket request")?,
        SocketModeCredentials::BrowserSession {
            xoxc_token: _,
            xoxd_token,
            user_agent,
        } => {
            let mut req = url
                .into_client_request()
                .context("failed to build WebSocket request")?;
            let headers = req.headers_mut();

            headers.insert(
                "Cookie",
                tokio_tungstenite::tungstenite::http::HeaderValue::from_str(
                    &browser_session_cookie_header(xoxd_token),
                )
                .context("invalid Cookie header value")?,
            );

            headers.insert(
                "Origin",
                tokio_tungstenite::tungstenite::http::HeaderValue::from_static(
                    "https://app.slack.com",
                ),
            );

            if let Some(ua) = user_agent {
                if let Ok(value) = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(ua) {
                    headers.insert("User-Agent", value);
                }
            }
            req
        }
    };
    Ok(request)
}

pub async fn run_once<F, Fut>(
    credentials: &SocketModeCredentials,
    on_connected: impl FnOnce(),
    mut handle_event: F,
) -> Result<SocketModeDisconnect>
where
    F: FnMut(SocketModeEvent) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let protocol = RealtimeProtocol::from_credentials(credentials);
    let api = SocketModeApi::new(credentials.clone());
    let url = api.open_connection().await?;
    let request = build_websocket_request(&url, credentials)?;

    let (mut socket, _) = tokio::time::timeout(WEBSOCKET_CONNECT_TIMEOUT, connect_async(request))
        .await
        .context("timed out connecting Slack Socket Mode WebSocket")?
        .context("failed to connect Slack Socket Mode WebSocket")?;
    on_connected();

    let ping_interval = (protocol == RealtimeProtocol::BrowserRtm).then_some(BROWSER_PING_INTERVAL);
    let mut last_ping_id = 0;
    while let Some(message) = next_message(
        &mut socket,
        ping_interval,
        WEBSOCKET_IDLE_TIMEOUT,
        &mut last_ping_id,
    )
    .await?
    {
        match message.context("failed to read Slack Socket Mode WebSocket message")? {
            Message::Text(text) => {
                if let Some(disconnect) = handle_text_message_with_deadline(
                    text.as_str(),
                    protocol,
                    &mut socket,
                    &mut handle_event,
                    WEBSOCKET_WRITE_TIMEOUT,
                )
                .await?
                {
                    return Ok(disconnect);
                }
            }
            Message::Binary(bytes) => {
                if let Ok(text) = std::str::from_utf8(&bytes) {
                    if let Some(disconnect) = handle_text_message_with_deadline(
                        text,
                        protocol,
                        &mut socket,
                        &mut handle_event,
                        WEBSOCKET_WRITE_TIMEOUT,
                    )
                    .await?
                    {
                        return Ok(disconnect);
                    }
                }
            }
            Message::Ping(payload) => {
                tokio::time::timeout(WEBSOCKET_WRITE_TIMEOUT, socket.send(Message::Pong(payload)))
                    .await
                    .context("timed out sending Slack Socket Mode pong")?
                    .context("failed to send Slack Socket Mode pong")?;
            }
            Message::Close(_) => return Ok(SocketModeDisconnect::ConnectionClosed),
            Message::Pong(_) | Message::Frame(_) => {}
        }
    }

    Ok(SocketModeDisconnect::ConnectionClosed)
}

/// Waits for the next frame, sending an RTM ping after every `ping_interval`
/// without one. Fails once nothing arrived for `idle_timeout`.
async fn next_message<S, E>(
    socket: &mut S,
    ping_interval: Option<Duration>,
    idle_timeout: Duration,
    last_ping_id: &mut u64,
) -> Result<Option<std::result::Result<Message, E>>>
where
    S: futures_util::Stream<Item = std::result::Result<Message, E>>
        + Sink<Message, Error = E>
        + Unpin,
    E: std::error::Error + Send + Sync + 'static,
{
    let started = tokio::time::Instant::now();
    loop {
        let remaining = idle_timeout.saturating_sub(started.elapsed());
        let wait = ping_interval.map_or(remaining, |interval| interval.min(remaining));
        if let Ok(message) = tokio::time::timeout(wait, socket.next()).await {
            return Ok(message);
        }
        if started.elapsed() >= idle_timeout {
            return Err(anyhow!("Slack Socket Mode WebSocket became idle"));
        }
        *last_ping_id += 1;
        let ping = serde_json::json!({ "id": *last_ping_id, "type": "ping" }).to_string();
        tokio::time::timeout(
            WEBSOCKET_WRITE_TIMEOUT,
            socket.send(Message::Text(ping.into())),
        )
        .await
        .context("timed out sending Slack browser RTM ping")?
        .context("failed to send Slack browser RTM ping")?;
    }
}

async fn handle_text_message_with_deadline<S, F, Fut>(
    text: &str,
    protocol: RealtimeProtocol,
    socket: &mut S,
    handle_event: &mut F,
    deadline: Duration,
) -> Result<Option<SocketModeDisconnect>>
where
    S: Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
    F: FnMut(SocketModeEvent) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let handling = handle_text_message(text, protocol, socket, handle_event);
    if protocol == RealtimeProtocol::SocketMode {
        // Slack requires a prompt ACK. Time out admission and the ACK write as
        // one operation; cancellation leaves the envelope unacknowledged so it
        // can be retried instead of silently dropping a durable event.
        tokio::time::timeout(deadline, handling)
            .await
            .context("timed out admitting or acknowledging Slack Socket Mode message")?
    } else {
        handling.await
    }
}

async fn handle_text_message<S, F, Fut>(
    text: &str,
    protocol: RealtimeProtocol,
    socket: &mut S,
    handle_event: &mut F,
) -> Result<Option<SocketModeDisconnect>>
where
    S: Sink<Message> + Unpin,
    S::Error: std::error::Error + Send + Sync + 'static,
    F: FnMut(SocketModeEvent) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    if protocol == RealtimeProtocol::BrowserRtm {
        let event: Value =
            serde_json::from_str(text).context("failed to parse Slack browser RTM event")?;
        if event.get("type").and_then(Value::as_str) == Some("goodbye") {
            return Ok(Some(SocketModeDisconnect::ConnectionClosed));
        }
        if let Some(event) = socket_event_from_rtm(&event) {
            handle_event(event).await?;
        }
        return Ok(None);
    }

    let envelope: SocketModeEnvelope =
        serde_json::from_str(text).context("failed to parse Slack Socket Mode envelope")?;

    let disconnect = match envelope.kind.as_str() {
        "hello" => {
            let approximate_connection_time = envelope
                .debug_info
                .as_ref()
                .and_then(|debug| debug.get("approximate_connection_time"))
                .and_then(Value::as_u64)
                .map(Duration::from_secs);
            crate::debug::log(
                "socket",
                &format!(
                    "SocketModeHello approximate_connection_time={}",
                    approximate_connection_time
                        .map(|duration| format!("{}s", duration.as_secs()))
                        .unwrap_or_else(|| "<unknown>".to_string())
                ),
            );
            None
        }
        "disconnect" => Some(SocketModeDisconnect::from_reason(
            envelope.reason.as_deref(),
        )),
        "events_api" => {
            if let Some(payload) = envelope.payload.as_ref() {
                if let Some(event) = socket_event_from_payload(payload) {
                    // Do not acknowledge a durable event until downstream has
                    // admitted it. A full bounded queue therefore backpressures
                    // socket reads instead of losing an acknowledged event.
                    handle_event(event).await?;
                }
            }
            None
        }
        kind => {
            crate::debug::log("socket", &format!("SocketModeIgnoredEnvelope type={kind}"));
            None
        }
    };

    if let Some(envelope_id) = envelope.envelope_id.as_deref() {
        let ack = serde_json::json!({ "envelope_id": envelope_id }).to_string();
        socket
            .send(Message::Text(ack.into()))
            .await
            .context("failed to acknowledge Slack Socket Mode envelope")?;
    }

    Ok(disconnect)
}

pub fn socket_event_from_payload(payload: &Value) -> Option<SocketModeEvent> {
    let event = payload.get("event")?;
    socket_event_from_event(event)
}

pub fn socket_event_from_rtm(event: &Value) -> Option<SocketModeEvent> {
    socket_event_from_event(event)
}

fn socket_event_from_event(event: &Value) -> Option<SocketModeEvent> {
    let event_type = event.get("type").and_then(Value::as_str)?;

    match event_type {
        "message" => message_event(event).map(|event| SocketModeEvent::Message(Box::new(event))),
        "reaction_added" => reaction_event(event, true).map(SocketModeEvent::Reaction),
        "reaction_removed" => reaction_event(event, false).map(SocketModeEvent::Reaction),
        "user_change" => event
            .get("user")
            .cloned()
            .and_then(|user| serde_json::from_value(user).ok())
            .map(Box::new)
            .map(SocketModeEvent::UserChanged),
        "user_huddle_changed" => event
            .get("user")
            .cloned()
            .and_then(|user| serde_json::from_value(user).ok())
            .map(Box::new)
            .map(SocketModeEvent::UserHuddleChanged),
        event_type if conversation_refresh_event(event_type) => {
            Some(SocketModeEvent::RefreshConversations)
        }
        "channel_marked" | "group_marked" | "im_marked" | "mpim_marked" => {
            conversation_marked_event(event)
        }
        "thread_marked" => thread_marked_event(event),
        "file_change" | "file_deleted" => file_changed_event(event),
        _ => None,
    }
}

fn message_event(event: &Value) -> Option<SocketModeMessageEvent> {
    let channel_id = event.get("channel").and_then(Value::as_str)?.to_string();
    let subtype = event.get("subtype").and_then(Value::as_str);

    match subtype {
        Some("message_changed" | "message_replied") => {
            let message = event.get("message")?;
            let message = SlackMessageWire::from_value(message.clone())
                .into_message()
                .ok()?;
            non_empty_message(channel_id, message, SocketModeMessageKind::Changed)
        }
        Some("message_deleted") => {
            let deleted_ts = event.get("deleted_ts").and_then(Value::as_str)?;
            let previous = event
                .get("previous_message")
                .cloned()
                .and_then(|value| SlackMessageWire::from_value(value).into_message().ok());
            let mut message = SlackMessage {
                ts: deleted_ts.to_string(),
                subtype: Some("message_deleted".to_string()),
                user: previous.as_ref().and_then(|message| message.user.clone()),
                username: previous
                    .as_ref()
                    .and_then(|message| message.username.clone()),
                thread_ts: previous
                    .as_ref()
                    .and_then(|message| message.thread_ts.clone()),
                reactions: previous.and_then(|message| message.reactions),
                ..Default::default()
            };
            message.refresh_canonical_content();
            non_empty_message(channel_id, message, SocketModeMessageKind::Deleted)
        }
        _ => {
            let message = SlackMessageWire::from_value(event.clone())
                .into_message()
                .ok()?;
            non_empty_message(channel_id, message, SocketModeMessageKind::Posted)
        }
    }
}

fn non_empty_message(
    channel_id: String,
    message: SlackMessage,
    kind: SocketModeMessageKind,
) -> Option<SocketModeMessageEvent> {
    (!message.ts.trim().is_empty()).then_some(SocketModeMessageEvent {
        channel_id,
        message,
        kind,
    })
}

fn reaction_event(event: &Value, added: bool) -> Option<SocketModeReactionEvent> {
    let item = event.get("item")?;
    if item.get("type").and_then(Value::as_str) != Some("message") {
        return None;
    }

    Some(SocketModeReactionEvent {
        channel_id: item.get("channel").and_then(Value::as_str)?.to_string(),
        ts: item.get("ts").and_then(Value::as_str)?.to_string(),
        name: event.get("reaction").and_then(Value::as_str)?.to_string(),
        user_id: event.get("user").and_then(Value::as_str)?.to_string(),
        item_user: non_empty_str(event, "item_user").map(Box::from),
        added,
    })
}

fn non_empty_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn conversation_marked_event(event: &Value) -> Option<SocketModeEvent> {
    Some(SocketModeEvent::ConversationMarked {
        channel_id: non_empty_str(event, "channel")?.to_string(),
        ts: non_empty_str(event, "ts")?.to_string(),
    })
}

fn file_changed_event(event: &Value) -> Option<SocketModeEvent> {
    let file_id = non_empty_str(event, "file_id")
        .or_else(|| non_empty_str(event.get("file")?, "id"))?
        .to_string();
    Some(SocketModeEvent::FileChanged { file_id })
}

fn thread_marked_event(event: &Value) -> Option<SocketModeEvent> {
    let subscription = event.get("subscription")?;
    Some(SocketModeEvent::ThreadMarked {
        channel_id: non_empty_str(subscription, "channel")?.to_string(),
        thread_ts: non_empty_str(subscription, "thread_ts")?.to_string(),
        last_read: non_empty_str(subscription, "last_read").map(ToString::to_string),
    })
}

fn conversation_refresh_event(event_type: &str) -> bool {
    matches!(
        event_type,
        "channel_archive"
            | "channel_created"
            | "channel_deleted"
            | "channel_left"
            | "channel_rename"
            | "channel_unarchive"
            | "group_archive"
            | "group_joined"
            | "group_left"
            | "group_rename"
            | "group_unarchive"
            | "im_created"
            | "member_joined_channel"
            | "member_left_channel"
            | "mpim_open"
    )
}

#[derive(Debug, Clone)]
struct SocketModeApi {
    http: Client,
    credentials: SocketModeCredentials,
}

impl SocketModeApi {
    fn new(credentials: SocketModeCredentials) -> Self {
        Self {
            http: http_client::api_builder()
                .connect_timeout(HTTP_CONNECT_TIMEOUT)
                .timeout(HTTP_REQUEST_TIMEOUT)
                .build()
                .expect("valid Socket Mode HTTP client configuration"),
            credentials,
        }
    }

    fn browser_session_connection_request(
        &self,
        xoxc_token: &str,
        xoxd_token: &str,
        user_agent: Option<&str>,
    ) -> RequestBuilder {
        let mut request = self
            .http
            .post(CLIENT_WEBSOCKET_URL)
            .bearer_auth(xoxc_token)
            .header("Cookie", browser_session_cookie_header(xoxd_token))
            .form(&[("token", xoxc_token)]);

        if let Some(user_agent) = user_agent {
            request = request.header("User-Agent", user_agent);
        }
        request
    }

    async fn open_connection(&self) -> Result<String> {
        match &self.credentials {
            SocketModeCredentials::AppToken(app_token) => {
                let response = self
                    .http
                    .post(CONNECTIONS_OPEN_URL)
                    .bearer_auth(app_token)
                    .send()
                    .await
                    .context("failed to call Slack apps.connections.open")?
                    .error_for_status()
                    .context("Slack apps.connections.open returned an HTTP error")?
                    .json::<AppsConnectionsOpenResponse>()
                    .await
                    .context("failed to parse Slack apps.connections.open response")?;

                if response.ok {
                    response
                        .url
                        .filter(|url| url.starts_with("wss://"))
                        .ok_or_else(|| {
                            anyhow!("Slack apps.connections.open did not return a WebSocket URL")
                        })
                } else {
                    Err(anyhow!(
                        "Slack apps.connections.open failed: {}",
                        response.error.as_deref().unwrap_or("unknown_error")
                    ))
                }
            }
            SocketModeCredentials::BrowserSession {
                xoxc_token,
                xoxd_token,
                user_agent,
            } => {
                let response = self
                    .browser_session_connection_request(
                        xoxc_token,
                        xoxd_token,
                        user_agent.as_deref(),
                    )
                    .send()
                    .await
                    .context("failed to call Slack client.getWebSocketURL")?
                    .error_for_status()
                    .context("Slack client.getWebSocketURL returned an HTTP error")?
                    .json::<ClientGetWebSocketUrlResponse>()
                    .await
                    .context("failed to parse Slack client.getWebSocketURL response")?;

                if response.ok {
                    let primary_url = response.primary_websocket_url.ok_or_else(|| {
                        anyhow!(
                            "Slack client.getWebSocketURL did not return a primary WebSocket URL"
                        )
                    })?;
                    let routing_context = response.routing_context.ok_or_else(|| {
                        anyhow!("Slack client.getWebSocketURL did not return a routing context")
                    })?;

                    let mut url = reqwest::Url::parse(&primary_url)?;
                    url.query_pairs_mut()
                        .append_pair("token", xoxc_token)
                        .append_pair("sync_desync", "1")
                        .append_pair("slack_client", "desktop")
                        .append_pair("no_query_on_subscribe", "1")
                        .append_pair("flannel", "3")
                        .append_pair("lazy_channels", "1")
                        .append_pair("gateway_server", &routing_context)
                        .append_pair("batch_presence_aware", "1");

                    Ok(url.to_string())
                } else {
                    Err(anyhow!(
                        "Slack client.getWebSocketURL failed: {}",
                        response.error.as_deref().unwrap_or("unknown_error")
                    ))
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct SocketModeEnvelope {
    #[serde(rename = "type")]
    kind: String,
    envelope_id: Option<String>,
    payload: Option<Value>,
    reason: Option<String>,
    debug_info: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct AppsConnectionsOpenResponse {
    ok: bool,
    error: Option<String>,
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ClientGetWebSocketUrlResponse {
    ok: bool,
    error: Option<String>,
    primary_websocket_url: Option<String>,
    routing_context: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context as TaskContext, Poll};

    use super::*;

    #[test]
    fn rtm_marked_events_parse_into_read_state_events() {
        for event_type in ["channel_marked", "group_marked", "im_marked", "mpim_marked"] {
            let event = serde_json::json!({
                "type": event_type,
                "channel": "D1",
                "ts": "1710000000.000100",
                "unread_count": 0
            });
            assert_eq!(
                socket_event_from_rtm(&event),
                Some(SocketModeEvent::ConversationMarked {
                    channel_id: "D1".to_string(),
                    ts: "1710000000.000100".to_string(),
                }),
                "{event_type}"
            );
        }
        let missing_ts = serde_json::json!({"type": "im_marked", "channel": "D1"});
        assert_eq!(socket_event_from_rtm(&missing_ts), None);

        let thread = serde_json::json!({
            "type": "thread_marked",
            "subscription": {
                "type": "thread",
                "channel": "C1",
                "thread_ts": "1710000000.000100",
                "last_read": "1710000000.000300"
            }
        });
        assert_eq!(
            socket_event_from_rtm(&thread),
            Some(SocketModeEvent::ThreadMarked {
                channel_id: "C1".to_string(),
                thread_ts: "1710000000.000100".to_string(),
                last_read: Some("1710000000.000300".to_string()),
            })
        );
    }

    #[derive(Clone, Default)]
    struct RecordingSink {
        messages: Arc<Mutex<Vec<Message>>>,
    }

    impl Sink<Message> for RecordingSink {
        type Error = std::io::Error;

        fn poll_ready(
            self: Pin<&mut Self>,
            _context: &mut TaskContext<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(self: Pin<&mut Self>, message: Message) -> Result<(), Self::Error> {
            self.messages
                .lock()
                .expect("recording socket lock poisoned")
                .push(message);
            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _context: &mut TaskContext<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _context: &mut TaskContext<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    /// Quiet unless pinged: answers each ping with a pong when `answers`.
    #[derive(Default)]
    struct QuietSocket {
        answers: bool,
        pings: Vec<Value>,
        pending_pong: bool,
    }

    impl futures_util::Stream for QuietSocket {
        type Item = Result<Message, std::io::Error>;

        fn poll_next(
            mut self: Pin<&mut Self>,
            _context: &mut TaskContext<'_>,
        ) -> Poll<Option<Self::Item>> {
            if std::mem::take(&mut self.pending_pong) {
                return Poll::Ready(Some(Ok(Message::Text(r#"{"type":"pong"}"#.into()))));
            }
            Poll::Pending
        }
    }

    impl Sink<Message> for QuietSocket {
        type Error = std::io::Error;

        fn poll_ready(
            self: Pin<&mut Self>,
            _context: &mut TaskContext<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn start_send(mut self: Pin<&mut Self>, message: Message) -> Result<(), Self::Error> {
            let ping = serde_json::from_str(message.to_text().expect("text ping")).expect("json");
            self.pings.push(ping);
            self.pending_pong = self.answers;
            Ok(())
        }

        fn poll_flush(
            self: Pin<&mut Self>,
            _context: &mut TaskContext<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: Pin<&mut Self>,
            _context: &mut TaskContext<'_>,
        ) -> Poll<Result<(), Self::Error>> {
            Poll::Ready(Ok(()))
        }
    }

    #[test]
    fn quiet_browser_connection_is_kept_alive_by_pings() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let interval = Some(Duration::from_millis(5));
        runtime.block_on(async {
            let mut socket = QuietSocket {
                answers: true,
                ..Default::default()
            };
            let mut id = 0;
            for _ in 0..2 {
                let pong = next_message(&mut socket, interval, Duration::from_secs(5), &mut id)
                    .await
                    .expect("answered pings keep the connection")
                    .expect("open")
                    .expect("frame");
                assert_eq!(pong.to_text().expect("text"), r#"{"type":"pong"}"#);
            }
            assert_eq!(
                socket.pings,
                [
                    serde_json::json!({"id": 1, "type": "ping"}),
                    serde_json::json!({"id": 2, "type": "ping"})
                ]
            );

            // A dead connection still times out, and Socket Mode never pings.
            let idle = Duration::from_millis(40);
            let mut dead = QuietSocket::default();
            assert!(next_message(&mut dead, interval, idle, &mut id)
                .await
                .is_err());
            assert!(!dead.pings.is_empty());
            let mut socket_mode = QuietSocket::default();
            assert!(next_message(&mut socket_mode, None, idle, &mut id)
                .await
                .is_err());
            assert!(socket_mode.pings.is_empty());
        });
    }

    fn payload(event: Value) -> Value {
        serde_json::json!({ "event": event })
    }

    #[test]
    fn socket_mode_ack_waits_for_async_event_admission() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build test runtime");

        runtime.block_on(async {
            let mut socket = RecordingSink::default();
            let recorded = Arc::clone(&socket.messages);
            let release = Arc::new(tokio::sync::Notify::new());
            let release_for_callback = Arc::clone(&release);
            let mut handle_event = move |_event| {
                let release = Arc::clone(&release_for_callback);
                async move {
                    release.notified().await;
                    Ok(())
                }
            };
            let envelope = serde_json::json!({
                "type": "events_api",
                "envelope_id": "E1",
                "payload": {
                    "event": {
                        "type": "message",
                        "channel": "C1",
                        "ts": "1.0"
                    }
                }
            })
            .to_string();
            let handling = handle_text_message(
                &envelope,
                RealtimeProtocol::SocketMode,
                &mut socket,
                &mut handle_event,
            );
            tokio::pin!(handling);

            assert!(
                tokio::time::timeout(Duration::from_millis(20), &mut handling)
                    .await
                    .is_err(),
                "handler completed before admission"
            );
            assert!(
                recorded
                    .lock()
                    .expect("recording socket lock poisoned")
                    .is_empty(),
                "Socket Mode ACK must wait for durable event admission"
            );

            release.notify_one();
            assert_eq!(handling.await.unwrap(), None);
            let messages = recorded.lock().expect("recording socket lock poisoned");
            let [Message::Text(ack)] = messages.as_slice() else {
                panic!("expected one text ACK, got {messages:?}");
            };
            assert_eq!(
                serde_json::from_str::<Value>(ack.as_str()).unwrap(),
                serde_json::json!({ "envelope_id": "E1" })
            );
        });
    }

    #[test]
    fn socket_mode_admission_timeout_withholds_ack() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build test runtime");

        runtime.block_on(async {
            let mut socket = RecordingSink::default();
            let recorded = Arc::clone(&socket.messages);
            let mut handle_event = |_event| async move {
                std::future::pending::<()>().await;
                Ok(())
            };
            let envelope = serde_json::json!({
                "type": "events_api",
                "envelope_id": "E2",
                "payload": {
                    "event": {
                        "type": "message",
                        "channel": "C1",
                        "ts": "2.0"
                    }
                }
            })
            .to_string();

            let error = handle_text_message_with_deadline(
                &envelope,
                RealtimeProtocol::SocketMode,
                &mut socket,
                &mut handle_event,
                Duration::from_millis(20),
            )
            .await
            .unwrap_err();

            assert!(error
                .to_string()
                .contains("timed out admitting or acknowledging"));
            assert!(
                recorded
                    .lock()
                    .expect("recording socket lock poisoned")
                    .is_empty(),
                "timed-out admission must remain unacknowledged for retry"
            );
        });
    }

    #[test]
    fn socket_mode_callback_rejection_withholds_ack() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("failed to build test runtime");

        runtime.block_on(async {
            let mut socket = RecordingSink::default();
            let recorded = Arc::clone(&socket.messages);
            let mut handle_event = |_event| async move { Err(anyhow!("admission rejected")) };
            let envelope = serde_json::json!({
                "type": "events_api",
                "envelope_id": "E3",
                "payload": {
                    "event": {
                        "type": "message",
                        "channel": "C1",
                        "ts": "3.0"
                    }
                }
            })
            .to_string();

            let error = handle_text_message(
                &envelope,
                RealtimeProtocol::SocketMode,
                &mut socket,
                &mut handle_event,
            )
            .await
            .unwrap_err();

            assert!(error.to_string().contains("admission rejected"));
            assert!(
                recorded
                    .lock()
                    .expect("recording socket lock poisoned")
                    .is_empty(),
                "rejected admission must remain unacknowledged for retry"
            );
        });
    }

    #[test]
    fn command_reply_bot_message_event_preserves_blocks_without_user() {
        let event = socket_event_from_payload(&payload(serde_json::json!({
            "type":"message","subtype":"bot_message","bot_id":"B1","username":"Test bot",
            "ts":"1710000000.000100","channel":"C1",
            "blocks":[{"type":"section","text":{"type":"mrkdwn","text":"Report ready"}}]
        })));
        let Some(SocketModeEvent::Message(post)) = event else {
            panic!("missing bot event")
        };
        assert_eq!(post.kind, SocketModeMessageKind::Posted);
        assert!(post.message.visible_text().contains("Report ready"));
    }

    #[test]
    fn parses_message_events() {
        let event = socket_event_from_payload(&payload(serde_json::json!({
            "type": "message",
            "channel": "C123",
            "user": "U123",
            "text": "hello",
            "ts": "1710000000.000100"
        })));
        let mut expected_message = SlackMessage {
            kind: Some("message".to_string()),
            user: Some("U123".to_string()),
            text: Some("hello".to_string()),
            ts: "1710000000.000100".to_string(),
            ..Default::default()
        };
        expected_message.refresh_canonical_content();

        assert_eq!(
            event,
            Some(SocketModeEvent::Message(Box::new(SocketModeMessageEvent {
                channel_id: "C123".to_string(),
                kind: SocketModeMessageKind::Posted,
                message: expected_message,
            })))
        );
    }

    #[test]
    fn parses_changed_and_deleted_message_events() {
        let changed = socket_event_from_payload(&payload(serde_json::json!({
            "type": "message",
            "subtype": "message_changed",
            "channel": "C123",
            "message": {
                "type": "message",
                "user": "U123",
                "text": "edited",
                "ts": "1710000000.000100"
            }
        })));
        let deleted = socket_event_from_payload(&payload(serde_json::json!({
            "type": "message",
            "subtype": "message_deleted",
            "channel": "C123",
            "deleted_ts": "1710000000.000100",
            "previous_message": {
                "type": "message",
                "user": "U123",
                "text": "old",
                "ts": "1710000000.000100"
            }
        })));

        assert!(matches!(
            changed,
            Some(SocketModeEvent::Message(event))
                if event.kind == SocketModeMessageKind::Changed
        ));
        assert!(matches!(
            deleted,
            Some(SocketModeEvent::Message(event))
                if event.kind == SocketModeMessageKind::Deleted
                    && event.message.subtype.as_deref() == Some("message_deleted")
        ));
    }

    #[test]
    fn parses_reaction_events() {
        let event = socket_event_from_payload(&payload(serde_json::json!({
            "type": "reaction_added",
            "user": "U123",
            "item_user": "U999",
            "reaction": "thumbsup",
            "item": {
                "type": "message",
                "channel": "C123",
                "ts": "1710000000.000100"
            }
        })));

        assert_eq!(
            event,
            Some(SocketModeEvent::Reaction(SocketModeReactionEvent {
                channel_id: "C123".to_string(),
                ts: "1710000000.000100".to_string(),
                name: "thumbsup".to_string(),
                user_id: "U123".to_string(),
                item_user: Some("U999".into()),
                added: true,
            }))
        );
    }

    #[test]
    fn file_change_events_parse_with_either_file_id_shape() {
        let expected = Some(SocketModeEvent::FileChanged {
            file_id: "F1".to_string(),
        });
        for event in [
            serde_json::json!({"type": "file_change", "file_id": "F1", "file": {"id": "F1"}}),
            serde_json::json!({"type": "file_change", "file": {"id": "F1"}}),
            serde_json::json!({"type": "file_deleted", "file_id": "F1"}),
        ] {
            assert_eq!(socket_event_from_rtm(&event), expected, "{event}");
        }
        assert_eq!(
            socket_event_from_payload(&payload(
                serde_json::json!({"type": "file_change", "file_id": "F1"})
            )),
            expected
        );
        assert_eq!(
            socket_event_from_rtm(&serde_json::json!({"type": "file_change", "file_id": " "})),
            None
        );
    }

    #[test]
    fn parses_user_profile_status_changes() {
        let event = socket_event_from_payload(&payload(serde_json::json!({
            "type": "user_change",
            "user": {
                "id": "U123",
                "profile": {
                    "display_name": "Ada",
                    "status_text": "In a meeting",
                    "status_emoji": ":spiral_calendar_pad:",
                    "status_expiration": 200
                }
            }
        })));

        assert!(matches!(
            event,
            Some(SocketModeEvent::UserChanged(user))
                if user.id.as_deref() == Some("U123")
                    && user.status().is_some_and(|status| status.expiration == 200)
        ));
    }

    #[test]
    fn parses_official_user_huddle_changed_events() {
        let event = socket_event_from_payload(&payload(serde_json::json!({
            "type": "user_huddle_changed",
            "user": {
                "id": "U123",
                "profile": {
                    "huddle_state": "in_a_huddle",
                    "huddle_state_call_id": "R123",
                    "huddle_state_channel_id": "C123",
                    "huddle_state_expiration_ts": 200
                }
            }
        })));

        assert!(matches!(
            event,
            Some(SocketModeEvent::UserHuddleChanged(user))
                if user.id.as_deref() == Some("U123")
                    && user.profile.as_ref().is_some_and(|profile| {
                        profile.huddle_state_call_id.as_deref() == Some("R123")
                    })
        ));
    }

    #[test]
    fn browser_rtm_decodes_raw_events_without_socket_mode_envelope() {
        let event = socket_event_from_rtm(&serde_json::json!({
            "type": "user_huddle_changed",
            "user": {
                "id": "U123",
                "profile": {
                    "huddle_state": "in_a_huddle",
                    "huddle_state_call_id": "R123"
                }
            }
        }));

        assert!(matches!(
            event,
            Some(SocketModeEvent::UserHuddleChanged(user))
                if user.id.as_deref() == Some("U123")
        ));
    }

    #[test]
    fn browser_rtm_rejects_socket_mode_envelopes_and_malformed_huddle_events() {
        assert!(socket_event_from_rtm(&serde_json::json!({
            "type": "events_api",
            "envelope_id": "must-not-be-acked",
            "payload": { "event": { "type": "user_huddle_changed" } }
        }))
        .is_none());
        assert!(socket_event_from_rtm(&serde_json::json!({
            "type": "user_huddle_changed",
            "user": "invalid"
        }))
        .is_none());
    }

    #[test]
    fn maps_disconnect_reasons() {
        assert_eq!(
            SocketModeDisconnect::from_reason(Some("refresh_requested")),
            SocketModeDisconnect::RefreshRequested
        );
        assert_eq!(
            SocketModeDisconnect::from_reason(Some("link_disabled")),
            SocketModeDisconnect::LinkDisabled
        );
        assert_eq!(
            SocketModeDisconnect::from_reason(None),
            SocketModeDisconnect::ConnectionClosed
        );
    }

    #[test]
    fn builds_correct_websocket_request_for_browser_session() {
        let url = "wss://slack-primary.com/link";
        let credentials = SocketModeCredentials::BrowserSession {
            xoxc_token: "xoxc-browser-token".to_string(),
            xoxd_token: "xoxd-cookie-value".to_string(),
            user_agent: Some("custom-user-agent".to_string()),
        };

        let request = build_websocket_request(url, &credentials).unwrap();
        let headers = request.headers();

        let cookie = headers
            .get("Cookie")
            .and_then(|value| value.to_str().ok())
            .expect("browser-session cookie should be present");
        assert!(cookie.starts_with("d=xoxd-cookie-value; d-s="));
        assert_eq!(
            headers.get("Origin").and_then(|v| v.to_str().ok()),
            Some("https://app.slack.com")
        );
        assert_eq!(
            headers.get("User-Agent").and_then(|v| v.to_str().ok()),
            Some("custom-user-agent")
        );
    }

    #[test]
    fn builds_browser_session_websocket_url_request_with_upstream_auth_shape() {
        let api = SocketModeApi::new(SocketModeCredentials::BrowserSession {
            xoxc_token: "xoxc-browser-token".to_string(),
            xoxd_token: "xoxd-cookie-value".to_string(),
            user_agent: Some("exact-browser-user-agent".to_string()),
        });
        let request = api
            .browser_session_connection_request(
                "xoxc-browser-token",
                "xoxd-cookie-value",
                Some("exact-browser-user-agent"),
            )
            .build()
            .expect("browser-session request should build");

        assert_eq!(request.url().as_str(), CLIENT_WEBSOCKET_URL);
        assert_eq!(
            request
                .headers()
                .get("Authorization")
                .and_then(|value| value.to_str().ok()),
            Some("Bearer xoxc-browser-token")
        );
        assert_eq!(
            request
                .headers()
                .get("User-Agent")
                .and_then(|value| value.to_str().ok()),
            Some("exact-browser-user-agent")
        );
        let cookie = request
            .headers()
            .get("Cookie")
            .and_then(|value| value.to_str().ok())
            .expect("browser-session cookie should be present");
        assert!(cookie.starts_with("d=xoxd-cookie-value; d-s="));
        let form = url::form_urlencoded::parse(
            request
                .body()
                .and_then(reqwest::Body::as_bytes)
                .expect("form body should be buffered"),
        )
        .into_owned()
        .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            form.get("token").map(String::as_str),
            Some("xoxc-browser-token")
        );
    }

    #[test]
    fn builds_websocket_request_for_app_token() {
        let url = "wss://slack-primary.com/link";
        let credentials = SocketModeCredentials::AppToken("xapp-app-token".to_string());

        let request = build_websocket_request(url, &credentials).unwrap();
        let headers = request.headers();

        assert!(headers.get("Cookie").is_none());
        assert!(headers.get("Origin").is_none());
    }
}
