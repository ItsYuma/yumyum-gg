//! Shared-runtime supervisor for the LCU websocket and the Live Client poller.
//!
//! Drop every [`AppRuntimeEvent`] receiver to stop both tasks. Keep the returned
//! client slot and call the allowlisted import methods while it is `Some`.

use crate::lcd::LcdPoller;
use crate::lcu::{LcuClient, LcuCredentials, connect_lcu_ws_with_queue, discover_lcu_credentials};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{RwLock, mpsc, watch};
use yumyum_core::{AppConfig, AppRuntimeEvent, ItemCatalog, QueueType};

const DISCOVER_EVERY: Duration = Duration::from_secs(2);
const RECONNECT_AFTER: Duration = Duration::from_secs(1);

/// Spawns LCU discovery, the websocket, and the Live Client poller on the current Tokio runtime.
///
/// `catalog`, `lane_swaps`, and the returned client slot are [`tokio::sync::RwLock`]s.
/// Call this from inside a runtime. The Live Client task reads `lcd_poll_interval_ms`
/// from `config` and the queue published by the LCU session.
#[must_use = "keep the client slot and use it for LCU auto-import"]
pub fn spawn_riot_supervisor(
    catalog: Arc<RwLock<ItemCatalog>>,
    lane_swaps: Arc<RwLock<Vec<(usize, usize)>>>,
    config: watch::Receiver<AppConfig>,
    events: mpsc::Sender<AppRuntimeEvent>,
) -> Arc<RwLock<Option<LcuClient>>> {
    let slot = Arc::new(RwLock::new(None));
    let (queue_tx, queue_rx) = watch::channel(QueueType::Other(0));

    let lcd_events = events.clone();
    tokio::spawn(async move {
        run_lcd(catalog, lane_swaps, config, queue_rx, lcd_events).await;
    });

    let lcu_slot = Arc::clone(&slot);
    tokio::spawn(async move {
        run_lcu(lcu_slot, events, queue_tx).await;
    });

    slot
}

async fn run_lcd(
    catalog: Arc<RwLock<ItemCatalog>>,
    lane_swaps: Arc<RwLock<Vec<(usize, usize)>>>,
    config: watch::Receiver<AppConfig>,
    queue_rx: watch::Receiver<QueueType>,
    events: mpsc::Sender<AppRuntimeEvent>,
) {
    loop {
        if events.is_closed() {
            return;
        }
        let poller = match LcdPoller::new() {
            Ok(poller) => poller,
            Err(err) => {
                tracing::error!("live client setup failed: {err:#}");
                tokio::time::sleep(DISCOVER_EVERY).await;
                continue;
            }
        };
        poller
            .run(
                Arc::clone(&catalog),
                Arc::clone(&lane_swaps),
                config.clone(),
                queue_rx.clone(),
                events.clone(),
            )
            .await;
        return;
    }
}

async fn run_lcu(
    slot: Arc<RwLock<Option<LcuClient>>>,
    events: mpsc::Sender<AppRuntimeEvent>,
    queue_tx: watch::Sender<QueueType>,
) {
    let mut state = LcuSupervisorState::Discovering { failures: 0 };
    loop {
        state = match state {
            LcuSupervisorState::Stopped => {
                clear_slot(&slot).await;
                return;
            }
            LcuSupervisorState::Discovering { failures } => {
                if events.is_closed() {
                    LcuSupervisorState::Stopped
                } else {
                    let discovered = tokio::task::spawn_blocking(discover_lcu_credentials)
                        .await
                        .ok()
                        .flatten();
                    match discovered {
                        Some(creds) => LcuSupervisorState::Connecting { creds, failures },
                        None => {
                            clear_slot(&slot).await;
                            LcuSupervisorState::on_discovery_miss(failures)
                        }
                    }
                }
            }
            LcuSupervisorState::Connecting { creds, failures } => match LcuClient::new(creds) {
                Ok(client) => LcuSupervisorState::Connected { client, failures },
                Err(err) => {
                    tracing::warn!("LCU http client setup failed: {err:#}");
                    LcuSupervisorState::on_client_error(failures)
                }
            },
            LcuSupervisorState::Connected { client, failures } => {
                let port = client.port();
                {
                    let mut guard = slot.write().await;
                    *guard = Some(client.clone());
                }
                let next = match connect_lcu_ws_with_queue(client, events.clone(), queue_tx.clone())
                    .await
                {
                    Ok(()) => {
                        tracing::info!(port, "LCU session ended");
                        LcuSupervisorState::on_session_ended()
                    }
                    Err(err) => {
                        let next = LcuSupervisorState::on_session_failed(failures);
                        if should_log_failure_info(next.failures()) {
                            tracing::info!(port, "LCU session failed: {err:#}");
                        } else {
                            tracing::debug!(port, "LCU session failed: {err:#}");
                        }
                        next
                    }
                };
                clear_slot(&slot).await;
                if events.is_closed() {
                    LcuSupervisorState::Stopped
                } else {
                    next
                }
            }
            LcuSupervisorState::Backoff { delay, failures } => {
                tokio::time::sleep(delay).await;
                LcuSupervisorState::Discovering { failures }
            }
        };
    }
}

enum LcuSupervisorState {
    Discovering {
        failures: u32,
    },
    Connecting {
        creds: LcuCredentials,
        failures: u32,
    },
    Connected {
        client: LcuClient,
        failures: u32,
    },
    Backoff {
        delay: Duration,
        failures: u32,
    },
    Stopped,
}

impl LcuSupervisorState {
    fn failures(&self) -> u32 {
        match self {
            Self::Discovering { failures }
            | Self::Connecting { failures, .. }
            | Self::Connected { failures, .. }
            | Self::Backoff { failures, .. } => *failures,
            Self::Stopped => 0,
        }
    }

    fn on_discovery_miss(failures: u32) -> Self {
        Self::Backoff {
            delay: DISCOVER_EVERY,
            failures,
        }
    }

    fn on_client_error(failures: u32) -> Self {
        Self::Backoff {
            delay: RECONNECT_AFTER,
            failures,
        }
    }

    fn on_session_ended() -> Self {
        Self::Backoff {
            delay: RECONNECT_AFTER,
            failures: 0,
        }
    }

    fn on_session_failed(failures: u32) -> Self {
        Self::Backoff {
            delay: RECONNECT_AFTER,
            failures: failures.saturating_add(1),
        }
    }
}

fn should_log_failure_info(failures: u32) -> bool {
    failures == 1
}

async fn clear_slot(slot: &RwLock<Option<LcuClient>>) {
    *slot.write().await = None;
}

#[cfg(test)]
mod tests {
    use super::{DISCOVER_EVERY, LcuSupervisorState, RECONNECT_AFTER, should_log_failure_info};
    use crate::lcu::LcuCredentials;

    fn assert_backoff(state: &LcuSupervisorState, delay: std::time::Duration, failures: u32) {
        match state {
            LcuSupervisorState::Backoff {
                delay: got,
                failures: count,
            } => {
                assert_eq!(*got, delay);
                assert_eq!(*count, failures);
            }
            LcuSupervisorState::Discovering { .. }
            | LcuSupervisorState::Connecting { .. }
            | LcuSupervisorState::Connected { .. }
            | LcuSupervisorState::Stopped => {
                panic!("expected backoff");
            }
        }
    }

    #[test]
    fn discovery_and_client_errors_back_off_without_counting_failures() {
        assert_backoff(&LcuSupervisorState::on_discovery_miss(0), DISCOVER_EVERY, 0);
        assert_backoff(&LcuSupervisorState::on_discovery_miss(7), DISCOVER_EVERY, 7);
        assert_backoff(&LcuSupervisorState::on_client_error(0), RECONNECT_AFTER, 0);
        assert_backoff(&LcuSupervisorState::on_client_error(7), RECONNECT_AFTER, 7);
        assert!(!should_log_failure_info(0));
    }

    #[test]
    fn session_failures_log_info_once_per_streak_and_a_clean_end_resets() {
        let first = LcuSupervisorState::on_session_failed(0);
        assert_backoff(&first, RECONNECT_AFTER, 1);
        assert!(should_log_failure_info(first.failures()));

        let second = LcuSupervisorState::on_session_failed(first.failures());
        assert_backoff(&second, RECONNECT_AFTER, 2);
        assert!(!should_log_failure_info(second.failures()));

        let ended = LcuSupervisorState::on_session_ended();
        assert_backoff(&ended, RECONNECT_AFTER, 0);
        assert!(!should_log_failure_info(ended.failures()));

        let after_reset = LcuSupervisorState::on_session_failed(ended.failures());
        assert_backoff(&after_reset, RECONNECT_AFTER, 1);
        assert!(should_log_failure_info(after_reset.failures()));

        let saturated = LcuSupervisorState::on_session_failed(u32::MAX);
        assert_backoff(&saturated, RECONNECT_AFTER, u32::MAX);
        assert!(!should_log_failure_info(saturated.failures()));
        assert!(!should_log_failure_info(0));
        assert_eq!(LcuSupervisorState::Stopped.failures(), 0);
    }

    #[test]
    fn connecting_keeps_credentials_and_the_failure_streak() {
        let creds = LcuCredentials {
            port: 5455,
            token: "secret-token".into(),
        };
        let state = LcuSupervisorState::Connecting {
            creds: creds.clone(),
            failures: 4,
        };
        assert_eq!(state.failures(), 4);
        match state {
            LcuSupervisorState::Connecting {
                creds: found,
                failures,
            } => {
                assert_eq!(found, creds);
                assert_eq!(failures, 4);
                assert_eq!(
                    format!("{found:?}"),
                    "LcuCredentials { port: 5455, token: \"<redacted>\" }"
                );
            }
            LcuSupervisorState::Discovering { .. }
            | LcuSupervisorState::Connected { .. }
            | LcuSupervisorState::Backoff { .. }
            | LcuSupervisorState::Stopped => panic!("expected connecting"),
        }
    }
}
