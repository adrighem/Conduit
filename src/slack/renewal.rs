// SPDX-License-Identifier: GPL-3.0-or-later
use super::StoredToken;
use anyhow::{ensure, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

struct State {
    token: StoredToken,
    unsaved: bool,
    retry: Option<Instant>,
}

type Persist = dyn Fn(&StoredToken) -> Result<()> + Send + Sync;

/// All clients in one workspace session share the latest rotated credentials.
pub(super) struct Renewal {
    state: Arc<Mutex<State>>,
    persist: Arc<Persist>,
}

impl Renewal {
    pub(super) fn new(
        token: StoredToken,
        persist: impl Fn(&StoredToken) -> Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                token,
                unsaved: false,
                retry: None,
            })),
            persist: Arc::new(persist),
        }
    }

    pub(super) async fn bearer(&self) -> Result<String> {
        self.with_refresh(|token| async move {
            crate::auth::SlackOAuthClient::new().refresh(&token).await
        })
        .await
    }

    async fn with_refresh<F, Fut>(&self, refresh: F) -> Result<String>
    where
        F: FnOnce(StoredToken) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<StoredToken>> + Send + 'static,
    {
        let mut state = self.state.clone().lock_owned().await;
        let due = state.token.should_refresh();
        if state.retry.is_some_and(|at| at > Instant::now()) {
            return usable(&state.token);
        }
        if !due && !state.unsaved {
            return Ok(state.token.access_token.clone());
        }
        // Finish a rotation even when the requesting view closes. Refresh tokens
        // can be single-use, so cancellation must not discard the new pair.
        let persist = self.persist.clone();
        tokio::spawn(async move {
            if due {
                match refresh(state.token.clone()).await {
                    Ok(next) => {
                        state.token = next;
                        state.unsaved = true;
                    }
                    Err(error) => {
                        state.retry = Some(Instant::now() + Duration::from_secs(30));
                        return usable(&state.token).map_err(|_| error);
                    }
                }
            }
            let updated = state.token.clone();
            state.unsaved = !matches!(
                tokio::task::spawn_blocking(move || persist(&updated)).await,
                Ok(Ok(()))
            );
            state.retry = state
                .unsaved
                .then(|| Instant::now() + Duration::from_secs(30));
            if state.unsaved {
                crate::debug::log("runtime", "OAuth keyring update pending retry");
            }
            usable(&state.token)
        })
        .await?
    }
}

fn usable(token: &StoredToken) -> Result<String> {
    ensure!(
        token
            .expires_at
            .is_none_or(|expiry| expiry > StoredToken::expires_at_from_now(0)),
        "Slack session renewal pending"
    );
    Ok(token.access_token.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    fn fixture(seconds: u64) -> StoredToken {
        StoredToken {
            access_token: format!("test-{seconds}"),
            expires_at: Some(StoredToken::expires_at_from_now(seconds)),
            ..Default::default()
        }
    }

    #[test]
    fn concurrent_requests_share_one_rotation() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let saves = Arc::new(AtomicUsize::new(0));
                let count = saves.clone();
                let r = Arc::new(Renewal::new(fixture(0), move |_| {
                    count.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }));
                let refresh = |_| async {
                    tokio::task::yield_now().await;
                    Ok(fixture(3600))
                };
                let copy = r.clone();
                let task = tokio::spawn(async move { copy.with_refresh(refresh).await });
                let a = r.with_refresh(refresh).await;
                let b = task.await.unwrap();
                assert_eq!(a.unwrap(), "test-3600");
                assert_eq!(b.unwrap(), "test-3600");
                assert_eq!(saves.load(Ordering::SeqCst), 1);
            });
    }

    #[test]
    fn transient_failure_only_falls_back_while_valid() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                for seconds in [0, 120] {
                    let r = Renewal::new(fixture(seconds), |_| panic!());
                    let result = r.with_refresh(|_| async { anyhow::bail!("offline") }).await;
                    assert_eq!(result.is_ok(), seconds > 0);
                    let retry = r.with_refresh(|_| async { panic!("backoff") }).await;
                    assert_eq!(retry.is_ok(), seconds > 0);
                }
            });
    }

    #[test]
    fn retry_storage_without_reusing_a_refresh_token() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let saves = Arc::new(AtomicUsize::new(0));
                let count = saves.clone();
                let r = Renewal::new(fixture(0), move |_| {
                    ensure!(count.fetch_add(1, Ordering::SeqCst) > 0, "locked");
                    Ok(())
                });
                assert_eq!(
                    r.with_refresh(|_| async { Ok(fixture(3600)) })
                        .await
                        .unwrap(),
                    "test-3600"
                );
                r.state.lock().await.retry = None;
                assert_eq!(
                    r.with_refresh(|_| async { panic!("already rotated") })
                        .await
                        .unwrap(),
                    "test-3600"
                );
                assert_eq!(saves.load(Ordering::SeqCst), 2);
            });
    }
}
