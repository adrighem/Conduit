//! Why a canvas could not be loaded, as the window needs to tell it apart.

/// A typed canvas load failure. Carries no Slack payload, only what decides
/// which state the canvas view shows (no access, retry later, too big).
/// `pub` only because the `pub` `RuntimeEventKind` carries it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CanvasError {
    /// Slack hides the canvas from this user (`not_visible`, deleted, HTTP
    /// 403 or 404). Retrying does not help.
    NoAccess,
    /// The request failed for a reason that may pass: connectivity, rate
    /// limiting or a Slack server error.
    Network,
    /// The canvas body is larger than the load cap.
    TooLarge,
    /// Anything else, with Slack's own error text for the failed state.
    Other(String),
}

impl std::fmt::Display for CanvasError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoAccess => formatter.write_str("You do not have access to this canvas"),
            Self::Network => formatter.write_str("Slack could not be reached"),
            Self::TooLarge => formatter.write_str("This canvas is too large to show"),
            Self::Other(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for CanvasError {}
