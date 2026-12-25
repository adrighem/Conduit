use std::fmt;
use std::sync::{Arc, LazyLock};

use serde::{Deserialize, Serialize};

use crate::models::SlackFile;

pub const MESSAGE_CONTENT_VERSION: u16 = 1;

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SensitiveValue(String);

impl SensitiveValue {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageControlKey(u32);

#[derive(Clone, PartialEq, Eq)]
pub enum SlackControlAction {
    Block {
        action: SensitiveValue,
        /// Set when the block sits inside a message attachment.
        attachment_id: Option<u64>,
    },
    LegacyAttachment {
        attachment_id: u64,
        callback_id: SensitiveValue,
        action: SensitiveValue,
    },
}

impl fmt::Debug for SlackControlAction {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block { .. } => formatter.write_str("SlackControlAction::Block([REDACTED])"),
            Self::LegacyAttachment { .. } => {
                formatter.write_str("SlackControlAction::LegacyAttachment([REDACTED])")
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageControlConfirmation {
    pub(crate) title: Option<String>,
    pub(crate) text: Option<String>,
    pub(crate) confirm_label: Option<String>,
    pub(crate) deny_label: Option<String>,
    pub(crate) destructive: bool,
}

impl fmt::Debug for SensitiveValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SensitiveValue([REDACTED])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageAuthor {
    User {
        user_id: String,
    },
    App {
        app_id: Option<String>,
        bot_id: Option<String>,
        display_name: String,
        avatar_url: Option<String>,
        icon_emoji: Option<String>,
    },
    Unknown {
        display_name: String,
    },
}

impl Default for MessageAuthor {
    fn default() -> Self {
        Self::Unknown {
            display_name: "Slack".to_string(),
        }
    }
}

impl MessageAuthor {
    pub fn user_id(&self) -> Option<&str> {
        match self {
            Self::User { user_id } => Some(user_id),
            Self::App { .. } | Self::Unknown { .. } => None,
        }
    }

    pub fn display_name(&self) -> &str {
        match self {
            Self::User { user_id } => user_id,
            Self::App { display_name, .. } | Self::Unknown { display_name } => display_name,
        }
    }

    pub fn avatar_url(&self) -> Option<&str> {
        match self {
            Self::App { avatar_url, .. } => avatar_url.as_deref(),
            Self::User { .. } | Self::Unknown { .. } => None,
        }
    }

    pub fn icon_emoji(&self) -> Option<&str> {
        match self {
            Self::App { icon_emoji, .. } => icon_emoji.as_deref(),
            Self::User { .. } | Self::Unknown { .. } => None,
        }
    }

    pub(crate) fn bot_id(&self) -> Option<&str> {
        match self {
            Self::App { bot_id, .. } => bot_id.as_deref(),
            Self::User { .. } | Self::Unknown { .. } => None,
        }
    }

    pub(crate) fn app_id(&self) -> Option<&str> {
        match self {
            Self::App { app_id, .. } => app_id.as_deref(),
            Self::User { .. } | Self::Unknown { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageControl {
    #[serde(default)]
    pub(crate) key: Option<MessageControlKey>,
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) url: Option<String>,
    #[serde(default)]
    pub(crate) confirmation_required: bool,
    #[serde(default)]
    value: Option<SensitiveValue>,
    #[serde(skip)]
    action: Option<SlackControlAction>,
    #[serde(default)]
    pub(crate) confirmation: Option<MessageControlConfirmation>,
    #[serde(default)]
    pub(crate) is_call: bool,
}

impl MessageControl {
    pub fn new(label: impl Into<String>, value: Option<SensitiveValue>) -> Self {
        Self {
            key: None,
            label: label.into(),
            url: None,
            confirmation_required: false,
            value,
            action: None,
            confirmation: None,
            is_call: false,
        }
    }

    pub(crate) fn presentation(
        label: impl Into<String>,
        url: Option<String>,
        confirmation_required: bool,
    ) -> Self {
        Self {
            key: None,
            label: label.into(),
            url,
            confirmation_required,
            value: None,
            action: None,
            confirmation: None,
            is_call: false,
        }
    }

    pub(crate) fn call(label: impl Into<String>, url: Option<String>) -> Self {
        Self {
            key: None,
            label: label.into(),
            url,
            confirmation_required: false,
            value: None,
            action: None,
            confirmation: None,
            is_call: true,
        }
    }

    pub(crate) fn callback(
        label: impl Into<String>,
        action: SlackControlAction,
        confirmation: Option<MessageControlConfirmation>,
    ) -> Self {
        Self {
            key: None,
            label: label.into(),
            url: None,
            confirmation_required: confirmation.is_some(),
            value: None,
            action: Some(action),
            confirmation,
            is_call: false,
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    pub fn url(&self) -> Option<&str> {
        self.url.as_deref()
    }

    pub fn is_call(&self) -> bool {
        self.is_call
    }

    pub(crate) fn key(&self) -> Option<MessageControlKey> {
        self.key
    }

    pub(crate) fn action(&self) -> Option<&SlackControlAction> {
        self.action.as_ref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageNode {
    Text(String),
    Control(MessageControl),
    Image(MessageImage),
    Header(String),
    Section {
        text: Option<String>,
        fields: Vec<String>,
        accessory: Option<MessageAccessory>,
    },
    Context(Vec<MessageContextElement>),
    Divider,
    /// Block Kit `table`: rows of mrkdwn cell texts, the first row is the header.
    Table(Vec<Vec<String>>),
    Actions(Vec<MessageControl>),
    RichText(Vec<RichTextNode>),
    Attachment(Box<MessageAttachment>),
    Quote(Box<MessageQuote>),
    Unsupported {
        type_label: String,
        fallback: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageQuote {
    pub(crate) author_name: Option<String>,
    pub(crate) author_icon: Option<String>,
    pub(crate) author_id: Option<String>,
    pub(crate) channel_id: Option<String>,
    pub(crate) message_ts: Option<String>,
    pub(crate) thread_ts: Option<String>,
    pub(crate) permalink_url: Option<String>,
    pub(crate) footer: Option<String>,
    pub(crate) is_reply: bool,
    pub(crate) body: Vec<MessageNode>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) files: Vec<SlackFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageAccessory {
    Control(MessageControl),
    Image(MessageImage),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageImage {
    pub(crate) url: Option<String>,
    pub(crate) alt: String,
    pub(crate) title: Option<String>,
    /// Pixel dimensions declared by Slack (`image_width`/`image_height`), used
    /// to reserve the right space before the asset has downloaded. Absent in
    /// documents cached before these fields existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) height: Option<u32>,
}

impl MessageImage {
    pub(crate) fn new(url: Option<String>, alt: impl Into<String>, title: Option<String>) -> Self {
        Self {
            url,
            alt: alt.into(),
            title,
            width: None,
            height: None,
        }
    }

    pub(crate) fn with_size(mut self, width: Option<u32>, height: Option<u32>) -> Self {
        self.width = width.filter(|value| *value > 0);
        self.height = height.filter(|value| *value > 0);
        self
    }
}

/// One element of a Block Kit `context` block: either mrkdwn/plain text or a
/// small inline image (e.g. the giphy logo in "Posted using /giphy").
///
/// Untagged so documents cached when context elements were plain strings
/// still deserialize as [`MessageContextElement::Text`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageContextElement {
    Text(String),
    Image(MessageImage),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RichTextNode {
    Paragraph(Vec<RichInline>),
    Preformatted(Vec<RichInline>),
    Quote(Vec<RichInline>),
    List {
        ordered: bool,
        items: Vec<Vec<RichInline>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RichInline {
    Text {
        text: String,
        style: RichInlineStyle,
    },
    Link {
        url: String,
        label: String,
        style: RichInlineStyle,
    },
    User(String),
    /// Slack user group (`S…` ID), rendered as its `@handle`.
    UserGroup(String),
    /// `here`, `channel` or `everyone`.
    Broadcast(String),
    Channel(String),
    Emoji(String),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RichInlineStyle {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
    #[serde(default)]
    pub(crate) underline: bool,
    pub(crate) strike: bool,
    pub(crate) code: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageAttachment {
    pub(crate) color: Option<String>,
    pub(crate) pretext: Option<String>,
    pub(crate) author: Option<MessageLinkedText>,
    pub(crate) title: Option<MessageLinkedText>,
    pub(crate) text: Option<String>,
    pub(crate) fallback: Option<String>,
    pub(crate) fields: Vec<MessageField>,
    pub(crate) image: Option<MessageImage>,
    pub(crate) actions: Vec<MessageControl>,
    pub(crate) footer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) footer_icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageLinkedText {
    pub(crate) text: String,
    pub(crate) url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageField {
    pub(crate) title: Option<String>,
    pub(crate) value: Option<String>,
    pub(crate) short: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageDocument(Arc<MessageDocumentContent>);

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct MessageDocumentContent {
    nodes: Vec<MessageNode>,
    accessible_fallback: Option<String>,
}

impl Default for MessageDocument {
    fn default() -> Self {
        static EMPTY: LazyLock<Arc<MessageDocumentContent>> = LazyLock::new(Arc::default);
        Self(Arc::clone(&EMPTY))
    }
}

impl MessageDocument {
    pub fn new(mut nodes: Vec<MessageNode>, accessible_fallback: Option<String>) -> Self {
        let accessible_fallback = accessible_fallback.filter(|text| !text.trim().is_empty());
        if nodes.is_empty() && accessible_fallback.is_none() {
            return Self::default();
        }
        assign_control_keys(&mut nodes);
        Self(Arc::new(MessageDocumentContent {
            nodes,
            accessible_fallback,
        }))
    }

    pub fn nodes(&self) -> &[MessageNode] {
        &self.0.nodes
    }

    pub(crate) fn into_nodes(self) -> Vec<MessageNode> {
        match Arc::try_unwrap(self.0) {
            Ok(content) => content.nodes,
            Err(content) => content.nodes.clone(),
        }
    }

    pub fn image_urls(&self) -> impl Iterator<Item = &str> {
        let mut urls = Vec::new();
        for node in self.nodes() {
            collect_image_urls(node, &mut urls);
        }
        urls.into_iter()
    }

    /// Files carried by top-level [`MessageNode::Quote`] nodes in this document.
    /// Block normalization never emits nested quotes inside a quote body.
    pub(crate) fn quote_files(&self) -> impl Iterator<Item = &SlackFile> {
        self.nodes().iter().flat_map(|node| match node {
            MessageNode::Quote(quote) => quote.files.as_slice(),
            _ => &[],
        })
    }

    /// Source conversations of the top-level quotes in this document.
    pub(crate) fn quote_channel_ids(&self) -> impl Iterator<Item = &str> {
        self.nodes().iter().filter_map(|node| match node {
            MessageNode::Quote(quote) => quote.channel_id.as_deref(),
            _ => None,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.nodes().is_empty()
    }

    pub fn has_visible_content(&self) -> bool {
        !self.is_empty() || self.0.accessible_fallback.is_some()
    }

    pub fn visible_text(&self) -> String {
        self.project_text(false)
    }

    pub fn accessible_text(&self) -> String {
        self.project_text(true)
    }

    fn project_text(&self, include_controls: bool) -> String {
        let mut parts = Vec::new();
        for node in self.nodes() {
            project_node_text(node, include_controls, &mut parts);
        }
        if parts.is_empty() {
            parts.extend(self.0.accessible_fallback.iter().cloned());
        }
        parts.join("\n")
    }

    pub fn mentioned_user_ids(&self) -> impl Iterator<Item = &str> {
        self.nodes().iter().flat_map(message_node_user_ids)
    }

    pub(crate) fn control_keys(&self) -> Vec<MessageControlKey> {
        let mut keys = Vec::new();
        for node in self.nodes() {
            visit_node_controls(node, &mut |control| {
                if let Some(key) = control.key() {
                    keys.push(key);
                }
            });
        }
        keys
    }

    pub(crate) fn control(&self, key: MessageControlKey) -> Option<&MessageControl> {
        for node in self.nodes() {
            let mut found = None;
            visit_node_controls(node, &mut |control| {
                if found.is_none() && control.key() == Some(key) {
                    found = Some(control);
                }
            });
            if found.is_some() {
                return found;
            }
        }
        None
    }
}

/// Calls `predicate` on each direct image URL in `nodes` without descending
/// into [`MessageNode::Quote`], stopping at the first match.
pub(crate) fn any_scope_image_url(
    nodes: &[MessageNode],
    mut predicate: impl FnMut(&str) -> bool,
) -> bool {
    nodes
        .iter()
        .any(|node| any_direct_node_image_url(node, &mut predicate))
}

fn any_direct_node_image_url<'a>(
    node: &'a MessageNode,
    predicate: &mut impl FnMut(&'a str) -> bool,
) -> bool {
    match node {
        MessageNode::Image(image)
        | MessageNode::Section {
            accessory: Some(MessageAccessory::Image(image)),
            ..
        } => image
            .url
            .as_deref()
            .and_then(non_empty)
            .is_some_and(predicate),
        MessageNode::Context(elements) => elements.iter().any(|element| match element {
            MessageContextElement::Image(image) => image
                .url
                .as_deref()
                .and_then(non_empty)
                .is_some_and(&mut *predicate),
            MessageContextElement::Text(_) => false,
        }),
        MessageNode::Attachment(attachment) => {
            attachment
                .image
                .as_ref()
                .and_then(|img| img.url.as_deref())
                .and_then(non_empty)
                .is_some_and(&mut *predicate)
                || attachment
                    .footer_icon
                    .as_deref()
                    .and_then(non_empty)
                    .is_some_and(predicate)
        }
        _ => false,
    }
}

fn collect_image_urls<'a>(node: &'a MessageNode, urls: &mut Vec<&'a str>) {
    if let MessageNode::Quote(quote) = node {
        if let Some(icon) = quote.author_icon.as_deref().and_then(non_empty) {
            urls.push(icon);
        }
        for inner in &quote.body {
            collect_image_urls(inner, urls);
        }
        return;
    }
    any_direct_node_image_url(node, &mut |url| {
        urls.push(url);
        false
    });
}

fn assign_control_keys(nodes: &mut [MessageNode]) {
    let mut next = 1_u32;
    for node in nodes {
        visit_node_controls_mut(node, &mut |control| {
            control.key = Some(MessageControlKey(next));
            next = next
                .checked_add(1)
                .expect("message control key space exhausted");
        });
    }
}

fn visit_node_controls_mut(node: &mut MessageNode, visitor: &mut impl FnMut(&mut MessageControl)) {
    match node {
        MessageNode::Control(control) => visitor(control),
        MessageNode::Section {
            accessory: Some(MessageAccessory::Control(control)),
            ..
        } => visitor(control),
        MessageNode::Actions(controls) => controls.iter_mut().for_each(visitor),
        MessageNode::Attachment(attachment) => attachment.actions.iter_mut().for_each(visitor),
        MessageNode::Quote(quote) => {
            for inner in &mut quote.body {
                visit_node_controls_mut(inner, visitor);
            }
        }
        _ => {}
    }
}

fn visit_node_controls<'a>(node: &'a MessageNode, visitor: &mut impl FnMut(&'a MessageControl)) {
    match node {
        MessageNode::Control(control) => visitor(control),
        MessageNode::Section {
            accessory: Some(MessageAccessory::Control(control)),
            ..
        } => visitor(control),
        MessageNode::Actions(controls) => controls.iter().for_each(visitor),
        MessageNode::Attachment(attachment) => attachment.actions.iter().for_each(visitor),
        MessageNode::Quote(quote) => {
            for inner in &quote.body {
                visit_node_controls(inner, visitor);
            }
        }
        _ => {}
    }
}

fn project_node_text(node: &MessageNode, include_controls: bool, parts: &mut Vec<String>) {
    match node {
        MessageNode::Text(text) | MessageNode::Header(text) => push_text(parts, text),
        MessageNode::Control(control) if include_controls => push_text(parts, control.label()),
        MessageNode::Section { text, fields, .. } => {
            if let Some(text) = text {
                push_text(parts, text);
            }
            for field in fields {
                push_text(parts, field);
            }
        }
        MessageNode::Context(elements) => {
            for element in elements {
                if let MessageContextElement::Text(text) = element {
                    push_text(parts, text);
                }
            }
        }
        MessageNode::Image(image) => push_text(parts, &image.alt),
        MessageNode::Table(rows) => {
            for cell in rows.iter().flatten() {
                push_text(parts, cell);
            }
        }
        MessageNode::Actions(controls) if include_controls => {
            for control in controls {
                push_text(parts, control.label());
            }
        }
        MessageNode::RichText(nodes) => {
            for node in nodes {
                match node {
                    RichTextNode::Paragraph(inlines)
                    | RichTextNode::Preformatted(inlines)
                    | RichTextNode::Quote(inlines) => {
                        let text = inlines_to_text(inlines);
                        push_text(parts, &text);
                    }
                    RichTextNode::List { items, .. } => {
                        for item in items {
                            let text = inlines_to_text(item);
                            push_text(parts, &text);
                        }
                    }
                }
            }
        }
        MessageNode::Attachment(attachment) => {
            let start = parts.len();
            for value in [
                attachment.pretext.as_deref(),
                attachment.author.as_ref().map(|value| value.text.as_str()),
                attachment.title.as_ref().map(|value| value.text.as_str()),
                attachment.text.as_deref(),
            ]
            .into_iter()
            .flatten()
            {
                push_text(parts, value);
            }
            for field in &attachment.fields {
                if let Some(title) = field.title.as_deref() {
                    push_text(parts, title);
                }
                if let Some(value) = field.value.as_deref() {
                    push_text(parts, value);
                }
            }
            if include_controls {
                for control in &attachment.actions {
                    push_text(parts, control.label());
                }
            }
            if parts.len() == start {
                if let Some(fallback) = attachment.fallback.as_deref() {
                    push_text(parts, fallback);
                }
            }
            if let Some(footer) = attachment.footer.as_deref() {
                push_text(parts, footer);
            }
        }
        MessageNode::Quote(quote) => {
            if let Some(author) = &quote.author_name {
                push_text(parts, author);
            }
            for inner in &quote.body {
                project_node_text(inner, include_controls, parts);
            }
            if include_controls {
                for file in &quote.files {
                    if !crate::models::SlackMessage::nodes_render_file(&quote.body, file) {
                        push_text(parts, file.display_title());
                    }
                }
            }
            if let Some(footer) = &quote.footer {
                push_text(parts, footer);
            }
        }
        MessageNode::Unsupported {
            fallback: Some(text),
            ..
        } => push_text(parts, text),
        MessageNode::Control(_)
        | MessageNode::Actions(_)
        | MessageNode::Divider
        | MessageNode::Unsupported { fallback: None, .. } => {}
    }
}

fn push_text(parts: &mut Vec<String>, value: &str) {
    if let Some(value) = non_empty(value) {
        parts.push(value.to_string());
    }
}

pub(crate) fn inlines_to_text(inlines: &[RichInline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        match inline {
            RichInline::Text { text, .. } => out.push_str(text),
            RichInline::Link { url, label, .. } => {
                if label.is_empty() || label == url {
                    out.push_str(&format!("<{url}>"));
                } else {
                    out.push_str(&format!("<{url}|{label}>"));
                }
            }
            RichInline::User(id) => out.push_str(&format!("<@{id}>")),
            RichInline::UserGroup(id) => out.push_str(&format!("<!subteam^{id}>")),
            RichInline::Broadcast(range) => out.push_str(&format!("<!{range}>")),
            RichInline::Channel(id) => out.push_str(&format!("<#{id}>")),
            RichInline::Emoji(name) => out.push_str(&format!(":{name}:")),
        }
    }
    out
}

fn rich_text_inlines(node: &RichTextNode) -> Box<dyn Iterator<Item = &RichInline> + '_> {
    match node {
        RichTextNode::Paragraph(inlines)
        | RichTextNode::Preformatted(inlines)
        | RichTextNode::Quote(inlines) => Box::new(inlines.iter()),
        RichTextNode::List { items, .. } => Box::new(items.iter().flatten()),
    }
}

fn message_node_user_ids(node: &MessageNode) -> Box<dyn Iterator<Item = &str> + '_> {
    match node {
        MessageNode::RichText(nodes) => Box::new(
            nodes
                .iter()
                .flat_map(rich_text_inlines)
                .filter_map(|inline| match inline {
                    RichInline::User(id) => Some(id.as_str()),
                    _ => None,
                }),
        ),
        MessageNode::Quote(quote) => {
            let mut ids = Vec::new();
            if let Some(author_id) = quote.author_id.as_deref() {
                ids.push(author_id);
            }
            for inner in &quote.body {
                ids.extend(message_node_user_ids(inner));
            }
            Box::new(ids.into_iter())
        }
        _ => Box::new(std::iter::empty()),
    }
}

fn non_empty(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty()).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perf_guard_message_document_clones_share_the_render_payload() {
        let document = MessageDocument::new(Vec::new(), Some("Cached message".into()));
        let snapshot = document.clone();
        assert!(Arc::ptr_eq(&document.0, &snapshot.0));

        let cached = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            cached,
            serde_json::json!({"nodes": [], "accessible_fallback": "Cached message"})
        );
        let restored: MessageDocument = serde_json::from_value(cached).unwrap();
        assert_eq!(restored, document);
        assert_eq!(restored.accessible_text(), "Cached message");
    }

    #[test]
    fn sensitive_values_are_redacted_from_debug_output() {
        let value = SensitiveValue::new("synthetic-private-marker");
        let document = MessageDocument::new(
            vec![MessageNode::Control(MessageControl::new(
                "Approve",
                Some(value.clone()),
            ))],
            None,
        );

        assert!(!format!("{value:?}").contains("synthetic-private-marker"));
        assert!(!format!("{document:?}").contains("synthetic-private-marker"));
    }

    #[test]
    fn document_assigns_stable_keys_across_control_locations() {
        let document = MessageDocument::new(
            vec![
                MessageNode::Control(MessageControl::new("First", None)),
                MessageNode::Section {
                    text: None,
                    fields: Vec::new(),
                    accessory: Some(MessageAccessory::Control(MessageControl::new(
                        "Second", None,
                    ))),
                },
                MessageNode::Actions(vec![MessageControl::new("Third", None)]),
            ],
            None,
        );
        let keys = document.control_keys();

        assert_eq!(keys.len(), 3);
        assert_eq!(
            keys.iter().map(|key| key.0).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert_eq!(
            document.control(keys[1]).map(MessageControl::label),
            Some("Second")
        );
    }

    #[test]
    fn callback_action_is_redacted_and_not_serialized() {
        let document = MessageDocument::new(
            vec![MessageNode::Control(MessageControl::callback(
                "Approve",
                SlackControlAction::Block {
                    action: SensitiveValue::new("synthetic-private-action"),
                    attachment_id: None,
                },
                None,
            ))],
            None,
        );

        assert!(!format!("{document:?}").contains("synthetic-private-action"));
        assert!(!serde_json::to_string(&document)
            .expect("document serializes")
            .contains("synthetic-private-action"));
    }

    #[test]
    fn document_projections_agree_about_attachment_only_content() {
        let document = MessageDocument::new(
            vec![
                MessageNode::Text("Request review".to_string()),
                MessageNode::Control(MessageControl::new("Approve", None)),
            ],
            None,
        );

        assert!(document.has_visible_content());
        assert_eq!(document.visible_text(), "Request review");
        assert_eq!(document.accessible_text(), "Request review\nApprove");
    }

    #[test]
    fn image_urls_cover_blocks_accessories_and_attachments() {
        let image = |url: &str| MessageImage::new(Some(url.to_string()), "Preview", None);
        let document = MessageDocument::new(
            vec![
                MessageNode::Image(image("https://files.slack.com/block.png")),
                MessageNode::Section {
                    text: None,
                    fields: Vec::new(),
                    accessory: Some(MessageAccessory::Image(image(
                        "https://files.slack.com/accessory.png",
                    ))),
                },
                MessageNode::Attachment(Box::new(MessageAttachment {
                    color: None,
                    pretext: None,
                    author: None,
                    title: None,
                    text: None,
                    fallback: None,
                    fields: Vec::new(),
                    image: Some(image("https://files.slack.com/attachment.png")),
                    actions: Vec::new(),
                    footer: None,
                    footer_icon: Some("https://a.slack-edge.com/footer.png".to_string()),
                })),
                MessageNode::Context(vec![
                    MessageContextElement::Image(image("https://a.slack-edge.com/giphy.png")),
                    MessageContextElement::Text("Posted using /giphy".to_string()),
                ]),
            ],
            None,
        );

        assert_eq!(
            document.image_urls().collect::<Vec<_>>(),
            vec![
                "https://files.slack.com/block.png",
                "https://files.slack.com/accessory.png",
                "https://files.slack.com/attachment.png",
                "https://a.slack-edge.com/footer.png",
                "https://a.slack-edge.com/giphy.png",
            ]
        );
    }

    #[test]
    fn cached_documents_with_string_context_and_sizeless_images_still_load() {
        let cached = serde_json::json!({
            "nodes": [
                {"Image": {"url": "https://media1.giphy.com/a.gif", "alt": "GIF", "title": "GIF"}},
                {"Context": ["Posted using /giphy"]}
            ],
            "accessible_fallback": null
        });

        let document: MessageDocument =
            serde_json::from_value(cached).expect("cached document deserializes");

        assert_eq!(
            document.nodes(),
            &[
                MessageNode::Image(MessageImage::new(
                    Some("https://media1.giphy.com/a.gif".to_string()),
                    "GIF",
                    Some("GIF".to_string()),
                )),
                MessageNode::Context(vec![MessageContextElement::Text(
                    "Posted using /giphy".to_string()
                )]),
            ]
        );
    }

    #[test]
    fn context_images_round_trip_through_serde() {
        let document = MessageDocument::new(
            vec![MessageNode::Context(vec![
                MessageContextElement::Image(
                    MessageImage::new(
                        Some("https://a.slack-edge.com/g.png".to_string()),
                        "giphy",
                        None,
                    )
                    .with_size(Some(16), Some(16)),
                ),
                MessageContextElement::Text("by fuzzyghost".to_string()),
            ])],
            None,
        );

        let json = serde_json::to_value(&document).expect("document serializes");
        let restored: MessageDocument = serde_json::from_value(json).expect("document restores");

        assert_eq!(restored, document);
        assert_eq!(restored.visible_text(), "by fuzzyghost");
    }

    #[test]
    fn quote_node_yields_author_icon_and_body_images_and_text() {
        let image = |url: &str| MessageImage::new(Some(url.to_string()), "Preview", None);
        let document = MessageDocument::new(
            vec![MessageNode::Quote(Box::new(MessageQuote {
                author_name: Some("Alice".to_string()),
                author_icon: Some("https://avatars.slack.com/alice.png".to_string()),
                author_id: Some("U123".to_string()),
                channel_id: Some("C123".to_string()),
                message_ts: Some("1710000000.000100".to_string()),
                thread_ts: None,
                permalink_url: None,
                footer: Some("Slack thread".to_string()),
                is_reply: false,
                body: vec![
                    MessageNode::Text("Quoted text".to_string()),
                    MessageNode::Image(image("https://files.slack.com/inner.png")),
                ],
                files: Vec::new(),
            }))],
            None,
        );

        assert_eq!(
            document.image_urls().collect::<Vec<_>>(),
            vec![
                "https://avatars.slack.com/alice.png",
                "https://files.slack.com/inner.png",
            ]
        );
        assert_eq!(
            document.visible_text(),
            "Alice\nQuoted text\nPreview\nSlack thread"
        );
        assert_eq!(
            document.mentioned_user_ids().collect::<Vec<_>>(),
            vec!["U123"]
        );
    }

    #[test]
    fn rich_text_visible_text_formats_inlines_as_mrkdwn_tokens() {
        let document = MessageDocument::new(
            vec![MessageNode::RichText(vec![
                RichTextNode::Paragraph(vec![
                    RichInline::User("U09B1F3JJSK".to_string()),
                    RichInline::Text {
                        text: " LGTM ".to_string(),
                        style: RichInlineStyle::default(),
                    },
                    RichInline::Emoji("pepe-kek".to_string()),
                ]),
                RichTextNode::List {
                    ordered: false,
                    items: vec![vec![
                        RichInline::Channel("C123".to_string()),
                        RichInline::Text {
                            text: " item".to_string(),
                            style: RichInlineStyle::default(),
                        },
                    ]],
                },
            ])],
            None,
        );

        assert_eq!(
            document.visible_text(),
            "<@U09B1F3JJSK> LGTM :pepe-kek:\n<#C123> item"
        );
    }
}
