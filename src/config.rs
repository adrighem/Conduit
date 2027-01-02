pub const NOTIFICATIONS_FILTER_V1_KEY: &str = "notifications-filter-v1";
pub const NOTIFICATIONS_MODE_V1_KEY: &str = "notifications-mode-v1";
use std::path::PathBuf;

pub const APPLICATION_ID: &str = "eu.vanadrighem.conduit";
pub const LAST_CONVERSATION_KEY: &str = "last-conversation-v1";
pub const MESSAGE_DRAFTS_KEY: &str = "message-drafts";
pub const NOTIFICATIONS_DIRECT_MESSAGES_V1_KEY: &str = "notifications-direct-messages-v1";
pub const NOTIFICATIONS_ENABLED_V1_KEY: &str = "notifications-enabled-v1";
pub const NOTIFICATIONS_KEYWORDS_V1_KEY: &str = "notifications-keywords-v1";
pub const NOTIFICATIONS_MENTIONS_AND_NAMES_V1_KEY: &str = "notifications-mentions-and-names-v1";
pub const NOTIFICATIONS_NAMES_AND_ALIASES_V1_KEY: &str = "notifications-names-and-aliases-v1";
pub const NOTIFICATIONS_THREAD_REPLIES_V1_KEY: &str = "notifications-thread-replies-v1";
pub const RECENT_REACTIONS_KEY: &str = "recent-reactions";
pub const RECENT_REACTION_HISTORY_LIMIT: usize = 50;
pub const WINDOW_HEIGHT_KEY: &str = "window-height";
pub const WINDOW_MAXIMIZED_KEY: &str = "window-maximized";
pub const WINDOW_WIDTH_KEY: &str = "window-width";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GETTEXT_PACKAGE: &str = "conduit";
pub const LOCALEDIR: &str = match option_env!("CONDUIT_LOCALEDIR") {
    Some(path) => path,
    None => "/usr/local/share/locale",
};
pub const PKGDATADIR: &str = match option_env!("CONDUIT_PKGDATADIR") {
    Some(path) => path,
    None => "/usr/local/share/conduit",
};

pub fn image_asset_cache_dir() -> PathBuf {
    app_cache_dir().join("image-assets")
}

pub fn media_cache_dir() -> PathBuf {
    app_cache_dir().join("media")
}

pub fn attachment_cache_dir() -> PathBuf {
    app_cache_dir().join("attachments")
}

pub fn upload_staging_dir() -> PathBuf {
    app_cache_dir().join("upload-staging")
}

pub(crate) const ENCRYPTED_STATE: &str = "state-encrypted-v1";

pub fn state_cache_dir() -> PathBuf {
    // All entry points, including D-Bus search activation, use the same
    // persistent choice. Restart to switch. An unreadable flag fails closed.
    static DIRECTORY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIRECTORY
        .get_or_init(|| {
            let marker = xdg_dir("XDG_CONFIG_HOME", ".config", "conduit-config")
                .join(APPLICATION_ID)
                .join("encrypt-history");
            app_cache_dir().join(if marker.try_exists().unwrap_or(true) {
                ENCRYPTED_STATE
            } else {
                "state"
            })
        })
        .clone()
}

pub fn slack_client_id() -> Option<String> {
    let packaged_client_id = option_env!("CONDUIT_SLACK_CLIENT_ID")
        .map(ToString::to_string)
        .map(|client_id| client_id.trim().to_string())
        .filter(|client_id| !client_id.is_empty());
    packaged_client_id.or_else(|| env_value("CONDUIT_SLACK_CLIENT_ID"))
}

pub fn slack_xoxc_token() -> Option<String> {
    env_value("CONDUIT_SLACK_XOXC_TOKEN").or_else(|| env_value("SLACK_MCP_XOXC_TOKEN"))
}

pub fn slack_xoxd_token() -> Option<String> {
    env_value("CONDUIT_SLACK_XOXD_TOKEN").or_else(|| env_value("SLACK_MCP_XOXD_TOKEN"))
}

pub fn slack_user_agent() -> Option<String> {
    env_value("CONDUIT_SLACK_USER_AGENT").or_else(|| env_value("SLACK_MCP_USER_AGENT"))
}

pub fn slack_app_token() -> Option<String> {
    env_value("CONDUIT_SLACK_APP_TOKEN").or_else(|| env_value("SLACK_APP_TOKEN"))
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

// GSettings may start worker threads. Read a marker with std before GTK
// starts so allocator and renderer choices apply to the entire process.
pub fn low_memory_marker() -> PathBuf {
    xdg_dir("XDG_CONFIG_HOME", ".config", "conduit-config")
        .join(APPLICATION_ID)
        .join("low-memory")
}

pub fn save_low_memory(marker: &std::path::Path, enabled: bool) -> std::io::Result<()> {
    if enabled {
        if let Some(parent) = marker.parent() {
            std::fs::create_dir_all(parent)?;
        }
        match std::fs::File::create_new(marker) {
            Ok(_) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && marker.is_file() => Ok(()),
            Err(e) => Err(e),
        }
    } else {
        match std::fs::remove_file(marker) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

pub fn memory_override(args: impl Iterator<Item = std::ffi::OsString>) -> Option<bool> {
    args.take_while(|arg| arg != "--")
        .fold(None, |previous, arg| match arg.to_str() {
            Some("--low-memory") => Some(true),
            Some("--no-low-memory") => Some(false),
            _ => previous,
        })
}

fn user_cache_dir() -> PathBuf {
    xdg_dir("XDG_CACHE_HOME", ".cache", "conduit-cache")
}

fn app_cache_dir() -> PathBuf {
    user_cache_dir().join(APPLICATION_ID)
}

fn xdg_dir(env_name: &str, home_suffix: &str, temp_suffix: &str) -> PathBuf {
    std::env::var_os(env_name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(home_suffix))
        })
        .unwrap_or_else(|| std::env::temp_dir().join(temp_suffix))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_flags_override_the_saved_preference_only_for_one_launch() {
        let marker = std::env::temp_dir()
            .join(format!("conduit-memory-{}", std::process::id()))
            .join("enabled");
        let resolve = |args: &[&str]| {
            memory_override(args.iter().map(std::ffi::OsString::from))
                .unwrap_or_else(|| marker.is_file())
        };
        assert!(!resolve(&[]));
        assert!(resolve(&["--low-memory"]));
        assert!(!resolve(&["--", "--low-memory"]));
        save_low_memory(&marker, true).unwrap();
        assert!(resolve(&[]));
        assert!(!resolve(&["--low-memory", "--no-low-memory"]));
        assert!(resolve(&[]));
        save_low_memory(&marker, false).unwrap();
        assert!(!resolve(&[]));
        std::fs::remove_dir(marker.parent().unwrap()).unwrap();
    }

    #[test]
    fn persistent_cache_paths_live_under_app_cache_dir() {
        let app_cache = app_cache_dir();

        assert!(image_asset_cache_dir().starts_with(&app_cache));
        assert!(attachment_cache_dir().starts_with(&app_cache));
        assert!(upload_staging_dir().starts_with(&app_cache));
        assert!(state_cache_dir().starts_with(&app_cache));
    }
}
