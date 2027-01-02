#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RealtimeTransport {
    SocketMode,
    BrowserSession,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RealtimePhase {
    #[default]
    NotConfigured,
    Connecting,
    Online,
    Reconnecting,
    ConfigurationError,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RealtimeStatus {
    pub transport: Option<RealtimeTransport>,
    pub phase: RealtimePhase,
}

impl RealtimeStatus {
    /// Whether the open conversation has to be polled: nothing pushes its
    /// new messages unless a realtime connection is online.
    pub(crate) fn needs_visible_poll(self) -> bool {
        self.phase != RealtimePhase::Online
    }

    pub(crate) const fn connecting(transport: RealtimeTransport) -> Self {
        Self {
            transport: Some(transport),
            phase: RealtimePhase::Connecting,
        }
    }

    pub(crate) const fn online(transport: RealtimeTransport) -> Self {
        Self {
            transport: Some(transport),
            phase: RealtimePhase::Online,
        }
    }

    pub(crate) const fn reconnecting(transport: RealtimeTransport) -> Self {
        Self {
            transport: Some(transport),
            phase: RealtimePhase::Reconnecting,
        }
    }

    pub(crate) const fn configuration_error() -> Self {
        Self {
            transport: None,
            phase: RealtimePhase::ConfigurationError,
        }
    }
}

#[test]
fn visible_poll_runs_only_without_an_online_connection() {
    assert!(RealtimeStatus::default().needs_visible_poll());
    assert!(RealtimeStatus::reconnecting(RealtimeTransport::SocketMode).needs_visible_poll());
    for transport in [
        RealtimeTransport::SocketMode,
        RealtimeTransport::BrowserSession,
    ] {
        assert!(!RealtimeStatus::online(transport).needs_visible_poll());
    }
}
