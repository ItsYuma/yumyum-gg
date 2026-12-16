// Windowed subsystem: launching the .exe from Explorer must not allocate a
// console. A parent that passes std handles (`cargo run`) still receives logs.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod assets;
mod icons;
mod live_demo;
mod matrix_io;
mod shell;
mod state;
mod theme;
mod ui;
mod update;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use tokio::sync::{RwLock, mpsc, watch};
use yumyum_core::{
    AppConfig, AppRuntimeEvent, ChampionCatalog, ItemCatalog, OverlayDisplayMode, RuneTreeCatalog,
};
use yumyum_providers::HybridProvider;
use yumyum_riot::{
    DataDragonClient, parse_champion_catalog_json, parse_item_catalog_json, spawn_riot_supervisor,
};
use yumyum_storage::Storage;
use yumyum_win32::{spawn_hotkey_listener_with, spawn_league_window_tracker};

use crate::shell::{LaunchArgs, PlatformIo};
use crate::state::{AppDeps, AppEvent};

fn main() {
    if let Err(err) = boot() {
        let message = format!("YumBao failed to start:\n\n{err:#}");
        eprintln!("{message}");
        yumyum_win32::show_error_dialog("YumBao", &message);
        std::process::exit(1);
    }
}

fn boot() -> anyhow::Result<()> {
    init_tracing();
    if let Some(launch) = live_demo::parse_live_demo(&std::env::args().skip(1).collect::<Vec<_>>())
    {
        live_demo::install_live_demo(launch);
    }
    update::remove_previous_install_leftovers();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("yumyum-io")
        .build()?;

    let storage = Storage::open_default()?;
    let mut config = storage.load_config()?;
    if let Some(launch) = live_demo::live_demo()
        && let Some(theme_id) = launch.theme
    {
        config.theme = theme_id;
    }
    theme::set_active_theme(config.theme);
    theme::set_profile_win_color(config.profile_win_color);
    theme::set_profile_loss_color(config.profile_loss_color);
    let icons = icons::IconStore::open_default();
    let (items, champions, runes, patch) = load_cached_catalogs(&storage);
    let item_catalog = Arc::new(RwLock::new(items));
    let champ_catalog = Arc::new(std::sync::RwLock::new(champions));
    let provider = Arc::new(HybridProvider::with_storage(
        Arc::clone(&champ_catalog),
        storage.clone(),
    ));
    provider.set_data_source_mode(config.data_source_mode);
    provider.set_riot_api_key(config.riot_api_key.clone());
    provider.set_yumyum_api_config(
        Some(config.yumyum_api_url.clone()),
        config.yumyum_api_token.clone(),
        Some(config.analytics_base_url.clone()),
    );
    provider.set_ddragon_patch(patch.clone());

    let (config_tx, config_rx) = watch::channel(config.clone());
    let (runtime_tx, runtime_rx) = mpsc::channel(256);
    let (ui_tx, ui_rx) = mpsc::channel(64);
    let lane_swaps = Arc::new(RwLock::new(Vec::new()));

    let lcu_slot = runtime.block_on(async {
        spawn_riot_supervisor(
            Arc::clone(&item_catalog),
            Arc::clone(&lane_swaps),
            config_rx,
            runtime_tx.clone(),
        )
    });

    let refresh_items = Arc::clone(&item_catalog);
    let refresh_champs = Arc::clone(&champ_catalog);
    let refresh_storage = storage.clone();
    let refresh_provider = Arc::clone(&provider);
    let refresh_tx = ui_tx.clone();
    runtime.spawn(async move {
        sync_ddragon(
            refresh_storage,
            refresh_items,
            refresh_champs,
            refresh_provider,
            refresh_tx,
        )
        .await;
    });

    let is_league_focused = Arc::new(AtomicBool::new(false));
    let hold_enabled = Arc::new(AtomicBool::new(initial_hold(&config)));
    let hotkey_tx = runtime_tx.clone();
    let live_hotkey = Arc::new(Mutex::new(config.live_overlay_hotkey.clone()));
    let hotkeys = spawn_hotkey_listener_with(
        Arc::clone(&is_league_focused),
        Arc::clone(&hold_enabled),
        Arc::clone(&live_hotkey),
        move |hotkey| {
            let _ = hotkey_tx.try_send(AppRuntimeEvent::HotkeyTriggered(hotkey));
        },
    );
    let hotkey_wake = hotkeys.wake();
    let window_tx = runtime_tx;
    let tracker = spawn_league_window_tracker(move |rect| {
        let _ = window_tx.try_send(AppRuntimeEvent::LeagueWindowChanged(rect));
    });

    tracing::info!("YumBao ready on a 2-thread runtime");
    shell::launch(LaunchArgs {
        deps: AppDeps {
            rt: runtime.handle().clone(),
            storage,
            provider,
            lcu_slot,
            item_catalog,
            champ_catalog,
            rune_catalog: runes,
            lane_swaps,
            config_tx,
            ui_tx,
            icons,
            config,
            patch,
            live_hotkey,
            hotkey_wake,
        },
        events: ui_rx,
        runtime_events: runtime_rx,
        platform: PlatformIo {
            hotkeys,
            tracker,
            is_league_focused,
            hold_enabled,
        },
    });
    Ok(())
}

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

fn initial_hold(config: &AppConfig) -> bool {
    if !config.overlays_enabled {
        return false;
    }
    let gold = config.gold_diff_enabled && config.gold_diff_mode == OverlayDisplayMode::Hold;
    let build =
        config.build_overlay_enabled && config.build_overlay_mode == OverlayDisplayMode::Hold;
    gold || build
}

fn load_cached_catalogs(
    storage: &Storage,
) -> (ItemCatalog, ChampionCatalog, RuneTreeCatalog, String) {
    let mut items = ItemCatalog::default();
    let mut champions = ChampionCatalog::default();
    let mut runes = RuneTreeCatalog::builtin();
    let mut patch = "syncing".to_string();
    match storage.get_ddragon_cache("items", None) {
        Ok(Some((cached_patch, json))) => {
            if let Ok(catalog) = parse_item_catalog_json(&cached_patch, &json) {
                patch = cached_patch;
                items = catalog;
            }
        }
        Ok(None) => {}
        Err(err) => tracing::warn!("item cache read failed: {err:#}"),
    }
    match storage.get_ddragon_cache("champions", None) {
        Ok(Some((_cached_patch, json))) => {
            if let Ok(catalog) = parse_champion_catalog_json(&json) {
                champions = catalog;
            }
        }
        Ok(None) => {}
        Err(err) => tracing::warn!("champion cache read failed: {err:#}"),
    }
    if let Some(catalog) = cached_rune_catalog(storage, None) {
        runes = catalog;
    }
    (items, champions, runes, patch)
}

fn cached_rune_catalog(storage: &Storage, patch: Option<&str>) -> Option<RuneTreeCatalog> {
    match storage.get_ddragon_cache("runes", patch) {
        Ok(Some((_, json))) => RuneTreeCatalog::from_ddragon_json(&json).ok(),
        Ok(None) => None,
        Err(err) => {
            tracing::warn!("rune cache read failed: {err:#}");
            None
        }
    }
}

async fn sync_ddragon(
    storage: Storage,
    items: Arc<RwLock<ItemCatalog>>,
    champions: Arc<std::sync::RwLock<ChampionCatalog>>,
    provider: Arc<HybridProvider>,
    tx: mpsc::Sender<AppEvent>,
) {
    let client = match DataDragonClient::new() {
        Ok(client) => client,
        Err(err) => {
            tracing::warn!("Data Dragon client failed: {err:#}");
            return;
        }
    };
    let latest = match client.fetch_latest_patch().await {
        Ok(patch) => patch,
        Err(err) => {
            tracing::warn!("Data Dragon patch check failed: {err:#}");
            return;
        }
    };
    provider.set_ddragon_patch(latest.clone());
    let mut changed = false;
    let mut runes_changed = false;
    match storage.get_ddragon_cache("items", Some(&latest)) {
        Ok(Some((_, json))) => {
            if let Ok(catalog) = parse_item_catalog_json(&latest, &json) {
                *items.write().await = catalog;
                changed = true;
            }
        }
        _ => match client.fetch_item_catalog(&latest).await {
            Ok((catalog, raw)) => {
                if let Err(err) = storage.set_ddragon_cache("items", &latest, &raw) {
                    tracing::warn!("item cache write failed: {err:#}");
                }
                *items.write().await = catalog;
                changed = true;
            }
            Err(err) => tracing::warn!("item catalog download failed: {err:#}"),
        },
    }
    match storage.get_ddragon_cache("champions", Some(&latest)) {
        Ok(Some((_, json))) => {
            if let Ok(catalog) = parse_champion_catalog_json(&json) {
                *champions.write().unwrap_or_else(|err| err.into_inner()) = catalog;
                changed = true;
            }
        }
        _ => match client.fetch_champion_catalog(&latest).await {
            Ok((catalog, raw)) => {
                if let Err(err) = storage.set_ddragon_cache("champions", &latest, &raw) {
                    tracing::warn!("champion cache write failed: {err:#}");
                }
                *champions.write().unwrap_or_else(|err| err.into_inner()) = catalog;
                changed = true;
            }
            Err(err) => tracing::warn!("champion catalog download failed: {err:#}"),
        },
    }
    let runes = resolve_rune_catalog(&storage, &client, &latest, &mut runes_changed).await;
    if changed || runes_changed {
        let _ = tx
            .send(AppEvent::CatalogReady {
                patch: latest,
                runes,
            })
            .await;
    }
}

async fn resolve_rune_catalog(
    storage: &Storage,
    client: &DataDragonClient,
    patch: &str,
    changed: &mut bool,
) -> RuneTreeCatalog {
    if let Some(catalog) = cached_rune_catalog(storage, Some(patch)) {
        *changed = true;
        return catalog;
    }
    let (catalog, raw) = client.fetch_rune_catalog_with_raw(patch).await;
    if let Some(raw) = raw {
        if let Err(err) = storage.set_ddragon_cache("runes", patch, &raw) {
            tracing::warn!("rune cache write failed: {err:#}");
        }
        *changed = true;
        return catalog;
    }
    if let Some(catalog) = cached_rune_catalog(storage, None) {
        *changed = true;
        return catalog;
    }
    tracing::warn!("rune catalog unavailable, keeping built-in trees");
    RuneTreeCatalog::builtin()
}
