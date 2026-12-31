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
    pub(crate) fn sync_interval(self, active: bool) -> Option<std::time::Duration> {
        (self.phase != RealtimePhase::Online)
            .then(|| std::time::Duration::from_secs(if active { 10 } else { 60 }))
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
fn visible_sync_yields_to_push_and_slows_when_inactive() {
    use std::time::Duration;
    assert_eq!(
        RealtimeStatus::default().sync_interval(true),
        Some(Duration::from_secs(10))
    );
    assert_eq!(
        RealtimeStatus::reconnecting(RealtimeTransport::SocketMode).sync_interval(false),
        Some(Duration::from_secs(60))
    );
    for mode in [
        RealtimeTransport::SocketMode,
        RealtimeTransport::BrowserSession,
    ] {
        assert_eq!(RealtimeStatus::online(mode).sync_interval(true), None);
    }
}
