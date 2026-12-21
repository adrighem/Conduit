use super::*;

fn api_error(code: &str) -> SlackError {
    SlackError::api("files.info", code)
}

#[test]
fn files_info_errors_for_hidden_canvases_map_to_no_access() {
    for code in [
        "not_visible",
        "file_not_found",
        "file_deleted",
        "access_denied",
        "no_permission",
    ] {
        assert_eq!(
            canvas_error_from_slack(&api_error(code)),
            CanvasError::NoAccess,
            "{code}"
        );
    }
}

#[test]
fn transient_slack_errors_map_to_network_and_the_rest_keep_their_text() {
    for code in ["internal_error", "service_unavailable", "ratelimited"] {
        assert_eq!(
            canvas_error_from_slack(&api_error(code)),
            CanvasError::Network,
            "{code}"
        );
    }
    assert_eq!(
        canvas_error_from_slack(&SlackError::RateLimited {
            method: "files.info".into()
        }),
        CanvasError::Network
    );
    assert_eq!(
        canvas_error_from_slack(&api_error("missing_scope")),
        CanvasError::Other("Slack method files.info failed: missing_scope".into())
    );
}

#[test]
fn content_download_statuses_map_to_typed_errors() {
    assert_eq!(canvas_status_result(StatusCode::OK), Ok(()));
    assert_eq!(
        canvas_status_result(StatusCode::FORBIDDEN),
        Err(CanvasError::NoAccess)
    );
    assert_eq!(
        canvas_status_result(StatusCode::NOT_FOUND),
        Err(CanvasError::NoAccess)
    );
    assert_eq!(
        canvas_status_result(StatusCode::TOO_MANY_REQUESTS),
        Err(CanvasError::Network)
    );
    assert_eq!(
        canvas_status_result(StatusCode::BAD_GATEWAY),
        Err(CanvasError::Network)
    );
    assert!(matches!(
        canvas_status_result(StatusCode::IM_A_TEAPOT),
        Err(CanvasError::Other(_))
    ));
}

#[test]
fn body_growing_past_the_cap_is_too_large() {
    let mut body = vec![0; MAX_CANVAS_BYTES - 1];
    assert_eq!(append_bounded_canvas_chunk(&mut body, &[1]), Ok(()));
    assert_eq!(body.len(), MAX_CANVAS_BYTES);
    assert_eq!(
        append_bounded_canvas_chunk(&mut body, &[1]),
        Err(CanvasError::TooLarge)
    );
    assert_eq!(body.len(), MAX_CANVAS_BYTES);
}

fn file(title: Option<&str>, permalink: Option<&str>, url: Option<&str>) -> CanvasFile {
    CanvasFile {
        title: title.map(str::to_string),
        name: Some("name.quip".to_string()),
        permalink: permalink.map(str::to_string),
        edit_timestamp: Some(7),
        url_private: url.map(str::to_string),
    }
}

#[test]
fn canvas_info_takes_title_edit_time_and_only_https_permalinks() {
    let info = canvas_info_from_file(
        "F1",
        file(
            Some(" Plan "),
            Some("https://example.slack.com/docs/F1"),
            Some("https://files.slack.com/F1"),
        ),
    )
    .unwrap();
    assert_eq!(info.title, "Plan");
    assert_eq!(info.edited, Some(7));
    assert_eq!(
        info.permalink.as_deref(),
        Some("https://example.slack.com/docs/F1")
    );

    let info = canvas_info_from_file(
        "F1",
        file(
            Some(" "),
            Some("javascript:alert(1)"),
            Some("https://files.slack.com/F1"),
        ),
    )
    .unwrap();
    assert_eq!(info.title, "name.quip");
    assert_eq!(info.permalink, None);
}

#[test]
fn canvas_info_without_a_download_url_fails() {
    assert!(matches!(
        canvas_info_from_file("F1", file(Some("Plan"), None, None)),
        Err(CanvasError::Other(_))
    ));
}
