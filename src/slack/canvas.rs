//! Canvas metadata (`files.info`) and content download, with Slack's failures
//! mapped to [`CanvasError`].

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::Deserialize;

use super::{send_tracked_slack_request, SlackApi, SlackError, SlackErrorCategory, SlackResponse};
use crate::canvas::CanvasError;

/// Largest canvas body accepted. Real canvases are far smaller (the largest
/// of 50 probed was well under 1 MB); this only stops a runaway download.
pub(crate) const MAX_CANVAS_BYTES: usize = 5 * 1024 * 1024;
const CANVAS_DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30);

/// What `files.info` says about a canvas.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CanvasInfo {
    pub(crate) title: String,
    pub(crate) permalink: Option<String>,
    /// `edit_timestamp` in unix seconds; the cache revalidation key.
    pub(crate) edited: Option<u64>,
    pub(crate) url_private: String,
}

#[derive(Debug, Deserialize)]
struct CanvasInfoResponse {
    ok: bool,
    error: Option<String>,
    file: CanvasFile,
}
impl_slack_response!(CanvasInfoResponse);

#[derive(Debug, Deserialize)]
struct CanvasFile {
    title: Option<String>,
    name: Option<String>,
    permalink: Option<String>,
    edit_timestamp: Option<u64>,
    url_private: Option<String>,
}

impl SlackApi {
    pub(crate) async fn canvas_info(&self, file_id: &str) -> Result<CanvasInfo, CanvasError> {
        let response: CanvasInfoResponse = self
            .post_form("files.info", &[("file", file_id.to_string())])
            .await
            .map_err(|error| canvas_error_from_slack(&error))?;
        canvas_info_from_file(file_id, response.file)
    }

    /// Downloads a canvas body with the same authentication and redirect
    /// policy as other private file downloads, refusing anything above
    /// [`MAX_CANVAS_BYTES`]. An empty canvas is an empty body.
    pub(crate) async fn download_canvas(&self, url: &str) -> Result<Vec<u8>, CanvasError> {
        self.ensure_trusted_upload_url(url)
            .map_err(|error| CanvasError::Other(error.to_string()))?;
        let mut response = send_tracked_slack_request(
            "download_canvas",
            self.authenticated_request(Method::GET, url)
                .await
                .map_err(|_| CanvasError::Network)?
                .timeout(CANVAS_DOWNLOAD_TIMEOUT),
        )
        .await
        .map_err(|_| CanvasError::Network)?;
        canvas_status_result(response.status())?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_CANVAS_BYTES as u64)
        {
            return Err(CanvasError::TooLarge);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| CanvasError::Network)? {
            append_bounded_canvas_chunk(&mut body, &chunk)?;
        }
        Ok(body)
    }
}

fn canvas_info_from_file(file_id: &str, file: CanvasFile) -> Result<CanvasInfo, CanvasError> {
    let url_private = file
        .url_private
        .filter(|url| !url.trim().is_empty())
        .ok_or_else(|| CanvasError::Other("Slack did not return a canvas download URL".into()))?;
    let title = [file.title, file.name]
        .into_iter()
        .flatten()
        .map(|title| title.trim().to_string())
        .find(|title| !title.is_empty())
        .unwrap_or_else(|| file_id.to_string());
    Ok(CanvasInfo {
        title,
        // The window opens this through the external launcher; only an https
        // link is ever handed over.
        permalink: file
            .permalink
            .filter(|permalink| permalink.starts_with("https://")),
        edited: file.edit_timestamp,
        url_private,
    })
}

fn append_bounded_canvas_chunk(body: &mut Vec<u8>, chunk: &[u8]) -> Result<(), CanvasError> {
    if body
        .len()
        .checked_add(chunk.len())
        .is_none_or(|size| size > MAX_CANVAS_BYTES)
    {
        return Err(CanvasError::TooLarge);
    }
    body.extend_from_slice(chunk);
    Ok(())
}

fn canvas_status_result(status: StatusCode) -> Result<(), CanvasError> {
    match status {
        status if status.is_success() => Ok(()),
        StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => Err(CanvasError::NoAccess),
        StatusCode::TOO_MANY_REQUESTS => Err(CanvasError::Network),
        status if status.is_server_error() => Err(CanvasError::Network),
        status => Err(CanvasError::Other(format!(
            "Slack returned HTTP {} for the canvas",
            status.as_u16()
        ))),
    }
}

/// Slack errors that mean "this user cannot see this canvas".
fn canvas_error_code_is_no_access(code: &str) -> bool {
    matches!(
        code,
        "not_visible" | "file_not_found" | "file_deleted" | "access_denied" | "no_permission"
    )
}

fn canvas_error_code_is_transient(code: &str) -> bool {
    matches!(
        code,
        "internal_error"
            | "fatal_error"
            | "service_unavailable"
            | "request_timeout"
            | "ratelimited"
            | "rate_limited"
    )
}

fn canvas_error_from_slack(error: &SlackError) -> CanvasError {
    match error {
        SlackError::Api { code, .. } if canvas_error_code_is_no_access(code) => {
            CanvasError::NoAccess
        }
        SlackError::Api { code, .. } if canvas_error_code_is_transient(code) => {
            CanvasError::Network
        }
        SlackError::RateLimited { .. } => CanvasError::Network,
        SlackError::Other(wrapped) => wrapped
            .chain()
            .find_map(|source| source.downcast_ref::<reqwest::Error>())
            .and_then(|request| request.status())
            .map_or_else(
                || match error.category() {
                    SlackErrorCategory::Connectivity | SlackErrorCategory::RateLimited => {
                        CanvasError::Network
                    }
                    _ => CanvasError::Other(error.to_string()),
                },
                |status| {
                    canvas_status_result(status)
                        .err()
                        .unwrap_or(CanvasError::Network)
                },
            ),
        _ => CanvasError::Other(error.to_string()),
    }
}

#[cfg(test)]
#[path = "canvas_tests.rs"]
mod tests;
