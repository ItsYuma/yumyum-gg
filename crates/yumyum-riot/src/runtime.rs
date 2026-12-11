//! Shared-runtime supervisor for the LCU websocket and the Live Client poller.
//!
//! Drop every [`AppRuntimeEvent`] receiver to stop both tasks. Keep the returned
//! client slot and call the allowlisted import methods while it is `Some`.

use crate::lcd::LcdPoller;
use crate::lcu::{LcuClient, connect_lcu_ws_with_queue, discover_lcu_credentials};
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
    let mut failures = 0u32;
    loop {
        if events.is_closed() {
            clear_slot(&slot).await;
            return;
        }

        let discovered = tokio::task::spawn_blocking(discover_lcu_credentials)
            .await
            .ok()
            .flatten();
        let Some(creds) = discovered else {
            clear_slot(&slot).await;
            tokio::time::sleep(DISCOVER_EVERY).await;
            continue;
        };

        let client = match LcuClient::new(creds) {
            Ok(client) => client,
            Err(err) => {
                tracing::warn!("LCU http client setup failed: {err:#}");
                tokio::time::sleep(RECONNECT_AFTER).await;
                continue;
            }
        };
        let port = client.port();
        {
            let mut guard = slot.write().await;
            *guard = Some(client.clone());
        }

        match connect_lcu_ws_with_queue(client, events.clone(), queue_tx.clone()).await {
            Ok(()) => {
                failures = 0;
                tracing::info!(port, "LCU session ended");
            }
            Err(err) => {
                failures = failures.saturating_add(1);
                if failures == 1 {
                    tracing::info!(port, "LCU session failed: {err:#}");
                } else {
                    tracing::debug!(port, "LCU session failed: {err:#}");
                }
            }
        }

        clear_slot(&slot).await;
        if events.is_closed() {
            return;
        }
        tokio::time::sleep(RECONNECT_AFTER).await;
    }
}

async fn clear_slot(slot: &RwLock<Option<LcuClient>>) {
    *slot.write().await = None;
}
