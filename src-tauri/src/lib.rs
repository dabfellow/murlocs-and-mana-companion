mod addon_updater;
mod lua_parser;
mod wow_paths;

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_shell::ShellExt;
use tauri_plugin_updater::UpdaterExt;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PersistedConfig {
    pub discord_handle: String,
    pub portal_url: String,
    pub sync_token: Option<String>,
    pub auto_sync_on_reload: bool,
    pub auto_update_addon: bool,
    pub notify_alerts: bool,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            discord_handle: "Local Collector".into(),
            portal_url: "http://localhost:3000".into(),
            sync_token: None,
            auto_sync_on_reload: true,
            auto_update_addon: true,
            notify_alerts: true,
        }
    }
}

fn config_path() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata)
                .join("MurlocsAndManaCompanion")
                .join("config.json");
        }
    }
    PathBuf::from(".companion_config.json")
}

fn load_config_from(path: &Path) -> PersistedConfig {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<PersistedConfig>(&s).ok())
        .unwrap_or_default()
}

fn save_config_to(path: &Path, cfg: &PersistedConfig) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    if let Ok(json) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(path, json);
    }
}

pub fn read_toc_version(addon_dir: &Path) -> Option<String> {
    let toc = fs::read_to_string(addon_dir.join("PackTCG.toc")).ok()?;
    for line in toc.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("##") {
            let rest = rest.trim();
            if let Some((key, val)) = rest.split_once(':') {
                if key.trim().eq_ignore_ascii_case("Version") {
                    let v = val.trim();
                    if !v.is_empty() {
                        return Some(v.to_string());
                    }
                }
            }
        }
    }
    None
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub discord_handle: String,
    pub state: String,
    pub saved_vars_path: Option<String>,
    pub addon_path: Option<String>,
    pub addon_version: Option<String>,
    pub latest_addon_version: Option<String>,
    pub addon_download_url: Option<String>,
    pub app_version: String,
    pub latest_app_version: Option<String>,
    pub last_synced_at: Option<String>,
    pub slab_count: usize,
    pub wanted_count: usize,
    pub auto_sync_on_reload: bool,
    pub auto_update_addon: bool,
    pub notify_alerts: bool,
    pub portal_url: String,
    pub sync_token_set: bool,
    pub in_duel_queue: bool,
    pub duel_format: String,
    pub logs: Vec<String>,
}

struct Shared {
    status: AppStatus,
    saved_vars: Option<PathBuf>,
    addon_dir: Option<PathBuf>,
    sync_token: Option<String>,
}

impl Shared {
    fn persist(&self) {
        let cfg = PersistedConfig {
            discord_handle: self.status.discord_handle.clone(),
            portal_url: self.status.portal_url.clone(),
            sync_token: self.sync_token.clone(),
            auto_sync_on_reload: self.status.auto_sync_on_reload,
            auto_update_addon: self.status.auto_update_addon,
            notify_alerts: self.status.notify_alerts,
        };
        save_config_to(&config_path(), &cfg);
    }
}

type SharedState = Arc<Mutex<Shared>>;

fn push_log(shared: &mut Shared, line: impl Into<String>) {
    shared.status.logs.insert(0, line.into());
    shared.status.logs.truncate(10);
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotIntegrity {
    save_tampered: bool,
    lua_hash: Option<String>,
    lua_file_count: Option<usize>,
    addon_version: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotUpload {
    discord_handle: String,
    tcg_level: i64,
    tcg_xp: i64,
    coins: i64,
    dust: i64,
    record: lua_parser::BattleRecord,
    achievements_count: usize,
    plain_counts: std::collections::HashMap<String, i64>,
    special_copies: Vec<lua_parser::SpecialCopy>,
    wanted: Vec<String>,
    for_trade_ids: Vec<i64>,
    seal: Option<String>,
    integrity: SnapshotIntegrity,
    synced_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddonVersionResponse {
    version: String,
    #[serde(default)]
    download_url: Option<String>,
}

async fn fetch_latest_addon_info(
    client: &reqwest::Client,
    portal_url: &str,
) -> Result<AddonVersionResponse, String> {
    let url = format!("{}/api/addon/version", portal_url.trim_end_matches('/'));
    let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    resp.json::<AddonVersionResponse>().await.map_err(|e| e.to_string())
}

async fn check_and_maybe_update_addon(
    shared_arc: &SharedState,
    install_if_newer: bool,
) -> Result<AppStatus, String> {
    let (portal_url, addon_dir, cur_ver) = {
        let mut s = shared_arc.lock().unwrap();
        if let Some(dir) = &s.addon_dir {
            s.status.addon_version = read_toc_version(dir);
        }
        (
            s.status.portal_url.clone(),
            s.addon_dir.clone(),
            s.status.addon_version.clone(),
        )
    };

    let client = reqwest::Client::new();
    let info = match fetch_latest_addon_info(&client, &portal_url).await {
        Ok(i) => i,
        Err(e) => {
            let mut s = shared_arc.lock().unwrap();
            push_log(&mut s, format!("Version check failed: {e}"));
            return Err(e);
        }
    };

    let is_newer = cur_ver
        .as_deref()
        .is_some_and(|cur| addon_updater::is_newer_version(cur, &info.version));

    {
        let mut s = shared_arc.lock().unwrap();
        s.status.latest_addon_version = Some(info.version.clone());
        s.status.addon_download_url = info.download_url.clone();
        if !install_if_newer || !is_newer {
            match cur_ver.as_deref() {
                Some(cur) if !is_newer => push_log(&mut s, format!("Addon up to date (v{cur})")),
                Some(cur) => push_log(
                    &mut s,
                    format!("Addon update available: v{} (installed v{cur})", info.version),
                ),
                None => push_log(&mut s, format!("Latest portal addon version: v{}", info.version)),
            }
        }
    }

    if install_if_newer && is_newer {
        if let (Some(dir), Some(dl_url)) = (addon_dir.as_deref(), info.download_url.as_deref()) {
            match addon_updater::download_and_install_addon(&client, &portal_url, dir, dl_url).await {
                Ok(new_ver) => {
                    let mut s = shared_arc.lock().unwrap();
                    let label = new_ver.clone().unwrap_or_else(|| info.version.clone());
                    s.status.addon_version = new_ver.or_else(|| Some(info.version.clone()));
                    push_log(
                        &mut s,
                        format!("Updated addon to v{label} (/reload in WoW)."),
                    );
                }
                Err(e) => {
                    let mut s = shared_arc.lock().unwrap();
                    push_log(&mut s, format!("Addon update failed: {e}"));
                    return Err(e);
                }
            }
        } else if addon_dir.is_none() {
            let mut s = shared_arc.lock().unwrap();
            push_log(&mut s, "Cannot auto-update addon: PackTCG folder not found.");
        }
    }

    Ok(shared_arc.lock().unwrap().status.clone())
}

async fn check_and_maybe_update_app(
    app: &AppHandle,
    shared_arc: &SharedState,
    install_if_newer: bool,
) -> Result<AppStatus, String> {
    let updater = match app.updater() {
        Ok(u) => u,
        Err(e) => {
            let mut s = shared_arc.lock().unwrap();
            push_log(&mut s, format!("App updater not configured: {e}"));
            return Err(format!("App updater not configured: {e}"));
        }
    };

    let update = match updater.check().await {
        Ok(Some(u)) => u,
        Ok(None) => {
            let mut s = shared_arc.lock().unwrap();
            let ver = s.status.app_version.clone();
            s.status.latest_app_version = Some(ver.clone());
            push_log(&mut s, format!("Companion app up to date (v{ver})"));
            return Ok(s.status.clone());
        }
        Err(e) => {
            let mut s = shared_arc.lock().unwrap();
            push_log(&mut s, format!("App update check failed: {e}"));
            return Err(e.to_string());
        }
    };

    let next_ver = update.version.clone();
    {
        let mut s = shared_arc.lock().unwrap();
        s.status.latest_app_version = Some(next_ver.clone());
        push_log(&mut s, format!("Companion update available: v{next_ver}"));
    }

    if install_if_newer {
        if let Err(e) = update.download_and_install(|_, _| {}, || {}).await {
            let mut s = shared_arc.lock().unwrap();
            push_log(&mut s, format!("App update install failed: {e}"));
            return Err(e.to_string());
        }
        {
            let mut s = shared_arc.lock().unwrap();
            push_log(&mut s, format!("Installed companion v{next_ver}. Restarting..."));
        }
        app.restart();
    }

    Ok(shared_arc.lock().unwrap().status.clone())
}

async fn run_sync(shared_arc: SharedState) -> AppStatus {
    let (sv_path, addon_path, portal_url, handle, sync_token, auto_update) = {
        let mut s = shared_arc.lock().unwrap();
        s.status.state = "syncing".into();
        (
            s.saved_vars.clone(),
            s.addon_dir.clone(),
            s.status.portal_url.clone(),
            s.status.discord_handle.clone(),
            s.sync_token.clone(),
            s.status.auto_update_addon,
        )
    };

    let Some(sv) = sv_path else {
        let mut s = shared_arc.lock().unwrap();
        s.status.state = "needs_path".into();
        push_log(&mut s, "Sync skipped: PackTCG.lua not found.");
        return s.status.clone();
    };

    let contents = match fs::read_to_string(&sv) {
        Ok(c) => c,
        Err(e) => {
            let mut s = shared_arc.lock().unwrap();
            s.status.state = "paused".into();
            push_log(&mut s, format!("Read error: {e}"));
            return s.status.clone();
        }
    };

    let parsed = match lua_parser::parse_pack_tcg_db(&contents) {
        Ok(p) => p,
        Err(e) => {
            let mut s = shared_arc.lock().unwrap();
            s.status.state = "paused".into();
            push_log(&mut s, format!("Parse error: {e}"));
            return s.status.clone();
        }
    };

    let slab_count = parsed.special_copies.len();
    let wanted_count = parsed.wanted.len();
    let addon_integrity_hash = addon_path
        .as_deref()
        .and_then(addon_updater::compute_addon_lua_hash);
    let installed_addon_version = addon_path.as_deref().and_then(read_toc_version);
    let payload = SnapshotUpload {
        discord_handle: handle,
        tcg_level: parsed.tcg_level,
        tcg_xp: parsed.tcg_xp,
        coins: parsed.coins,
        dust: parsed.dust,
        record: parsed.record,
        achievements_count: parsed.achievements_count,
        plain_counts: parsed.plain_counts,
        special_copies: parsed.special_copies,
        wanted: parsed.wanted,
        for_trade_ids: Vec::new(),
        seal: parsed.seal,
        integrity: SnapshotIntegrity {
            save_tampered: parsed.save_tampered,
            lua_hash: addon_integrity_hash.as_ref().map(|(h, _)| h.clone()),
            lua_file_count: addon_integrity_hash.as_ref().map(|(_, n)| *n),
            addon_version: installed_addon_version,
        },
        synced_at: "just now".into(),
    };

    let client = reqwest::Client::new();
    let url = format!("{}/api/sync", portal_url.trim_end_matches('/'));
    let mut req = client.post(&url).json(&payload);
    if let Some(tok) = sync_token.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(tok);
    }
    let resp = req.send().await;

    enum SyncOutcome {
        Ok(Option<wow_paths::CompanionSyncPayload>),
        HttpErr(u16),
        NetErr(String),
    }

    let outcome = match resp {
        Ok(r) if r.status().is_success() => {
            SyncOutcome::Ok(r.json::<wow_paths::CompanionSyncPayload>().await.ok())
        }
        Ok(r) => SyncOutcome::HttpErr(r.status().as_u16()),
        Err(e) => SyncOutcome::NetErr(e.to_string()),
    };

    let addon_info = if auto_update {
        fetch_latest_addon_info(&client, &portal_url).await.ok()
    } else {
        None
    };

    let mut installed_new_ver: Option<String> = None;
    if auto_update {
        if let (Some(info), Some(dir)) = (addon_info.as_ref(), addon_path.as_deref()) {
            let cur_ver = read_toc_version(dir);
            let is_newer = cur_ver
                .as_deref()
                .is_some_and(|cur| addon_updater::is_newer_version(cur, &info.version));
            if is_newer {
                if let Some(dl_url) = info.download_url.as_deref() {
                    match addon_updater::download_and_install_addon(&client, &portal_url, dir, dl_url).await {
                        Ok(new_ver) => {
                            installed_new_ver = new_ver.or_else(|| Some(info.version.clone()));
                        }
                        Err(e) => {
                            let mut s = shared_arc.lock().unwrap();
                            push_log(&mut s, format!("Auto-update failed: {e}"));
                        }
                    }
                }
            }
        }
    }

    let mut s = shared_arc.lock().unwrap();
    s.status.slab_count = slab_count;
    s.status.wanted_count = wanted_count;
    if let Some(dir) = &addon_path {
        s.status.addon_version = read_toc_version(dir);
    }
    if let Some(new_ver) = installed_new_ver {
        s.status.addon_version = Some(new_ver.clone());
        s.status.latest_addon_version = Some(new_ver.clone());
        push_log(&mut s, format!("Auto-updated addon to v{new_ver} (/reload in WoW)."));
    } else if let Some(info) = addon_info {
        s.status.latest_addon_version = Some(info.version.clone());
        s.status.addon_download_url = info.download_url;
        if let Some(cur) = s.status.addon_version.clone() {
            if addon_updater::is_newer_version(&cur, &info.version) {
                push_log(
                    &mut s,
                    format!("Addon update available: v{} (installed v{cur})", info.version),
                );
            }
        }
    }
    match outcome {
        SyncOutcome::Ok(Some(sync_back)) => {
            if let Some(dir) = &addon_path {
                match wow_paths::write_companion_sync_lua(dir, &sync_back) {
                    Ok(_) => push_log(&mut s, "Updated PackTCG/Data/CompanionSync.lua"),
                    Err(e) => push_log(&mut s, format!("Write sync lua failed: {e}")),
                }
            }
            if let Some(trust) = &sync_back.trust {
                if trust.status == "flagged" {
                    let reasons = if trust.flags.is_empty() {
                        "unspecified".to_string()
                    } else {
                        trust.flags.join(", ")
                    };
                    push_log(&mut s, format!("Trust check: flagged ({reasons})"));
                } else {
                    push_log(&mut s, "Trust check: verified.");
                }
            }
            s.status.last_synced_at = Some(sync_back.synced_at);
            s.status.state = "synced".into();
            push_log(&mut s, format!("Synced {slab_count} special, {wanted_count} wanted."));
        }
        SyncOutcome::Ok(None) => {
            s.status.last_synced_at = Some("just now".into());
            s.status.state = "synced".into();
            push_log(&mut s, format!("Synced {slab_count} special, {wanted_count} wanted."));
        }
        SyncOutcome::HttpErr(code) => {
            s.status.state = "paused".into();
            push_log(&mut s, format!("Portal returned HTTP {code}"));
        }
        SyncOutcome::NetErr(e) => {
            s.status.state = "paused".into();
            push_log(&mut s, format!("Portal offline ({e})"));
        }
    }
    s.status.clone()
}

#[tauri::command]
fn get_status(state: State<'_, SharedState>) -> AppStatus {
    state.lock().unwrap().status.clone()
}

#[tauri::command]
fn detect_paths(state: State<'_, SharedState>) -> AppStatus {
    let (sv, addon) = wow_paths::detect_wow_paths();
    let mut s = state.lock().unwrap();
    s.saved_vars = sv.clone();
    s.addon_dir = addon.clone();
    s.status.saved_vars_path = sv.as_ref().map(|p| p.display().to_string());
    s.status.addon_path = addon.as_ref().map(|p| p.display().to_string());
    s.status.addon_version = addon.as_deref().and_then(read_toc_version);
    s.status.state = if s.saved_vars.is_some() { "synced".into() } else { "needs_path".into() };
    push_log(&mut s, "Re-scanned WoW installation folders.");
    s.status.clone()
}

#[tauri::command]
fn set_preferences(
    state: State<'_, SharedState>,
    auto_sync_on_reload: bool,
    auto_update_addon: bool,
    notify_alerts: bool,
) -> AppStatus {
    let mut s = state.lock().unwrap();
    s.status.auto_sync_on_reload = auto_sync_on_reload;
    s.status.auto_update_addon = auto_update_addon;
    s.status.notify_alerts = notify_alerts;
    s.persist();
    s.status.clone()
}

#[tauri::command]
fn set_connection(
    state: State<'_, SharedState>,
    discord_handle: String,
    portal_url: String,
    sync_token: Option<String>,
) -> Result<AppStatus, String> {
    let handle = discord_handle.trim().to_string();
    if handle.is_empty() {
        return Err("Collector handle cannot be empty.".into());
    }
    let url = portal_url.trim().trim_end_matches('/').to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("Portal URL must start with http:// or https://".into());
    }
    let clean_token = sync_token
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty());

    let mut s = state.lock().unwrap();
    s.status.discord_handle = handle;
    s.status.portal_url = url.clone();
    s.sync_token = clean_token.clone();
    s.status.sync_token_set = clean_token.is_some();
    s.persist();
    push_log(&mut s, format!("Updated portal target to {url}"));
    Ok(s.status.clone())
}

#[tauri::command]
async fn check_addon_update(state: State<'_, SharedState>) -> Result<AppStatus, String> {
    let install_if_newer = state.lock().unwrap().status.auto_update_addon;
    check_and_maybe_update_addon(state.inner(), install_if_newer).await
}

#[tauri::command]
async fn install_addon_update(state: State<'_, SharedState>) -> Result<AppStatus, String> {
    check_and_maybe_update_addon(state.inner(), true).await
}

#[tauri::command]
async fn check_app_update(app: AppHandle, state: State<'_, SharedState>) -> Result<AppStatus, String> {
    check_and_maybe_update_app(&app, state.inner(), false).await
}

#[tauri::command]
async fn install_app_update(app: AppHandle, state: State<'_, SharedState>) -> Result<AppStatus, String> {
    check_and_maybe_update_app(&app, state.inner(), true).await
}

#[tauri::command]
async fn sync_now(state: State<'_, SharedState>) -> Result<AppStatus, String> {
    Ok(run_sync(state.inner().clone()).await)
}

#[tauri::command]
async fn toggle_duel_queue(
    state: State<'_, SharedState>,
    format: String,
    class_name: String,
    character_name: Option<String>,
) -> Result<AppStatus, String> {
    let (currently_queued, handle, portal_url) = {
        let s = state.lock().unwrap();
        (
            s.status.in_duel_queue,
            s.status.discord_handle.clone(),
            s.status.portal_url.clone(),
        )
    };
    let client = reqwest::Client::new();
    let base = portal_url.trim_end_matches('/');
    if currently_queued {
        let url = format!("{base}/api/matchmaking?handle={handle}");
        let resp = client.delete(&url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Portal returned HTTP {}", resp.status().as_u16()));
        }
        let mut s = state.lock().unwrap();
        s.status.in_duel_queue = false;
        push_log(&mut s, "Left Arena duel queue.");
        Ok(s.status.clone())
    } else {
        let char_name = character_name
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| handle.clone());
        let body = serde_json::json!({
            "handle": handle,
            "characterName": char_name,
            "className": class_name,
            "format": format,
            "note": "Queued via Desktop Companion"
        });
        let resp = client
            .post(format!("{base}/api/matchmaking"))
            .json(&body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("Portal returned HTTP {}", resp.status().as_u16()));
        }
        let mut s = state.lock().unwrap();
        s.status.in_duel_queue = true;
        s.status.duel_format = format.clone();
        push_log(&mut s, format!("Joined Arena queue ({format})."));
        Ok(s.status.clone())
    }
}

#[tauri::command]
fn open_portal(app: AppHandle, state: State<'_, SharedState>) -> Result<(), String> {
    let url = state.lock().unwrap().status.portal_url.clone();
    app.shell().open(url, None).map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let cfg = load_config_from(&config_path());
    let (sv, addon) = wow_paths::detect_wow_paths();
    let initial_state = if sv.is_some() { "synced" } else { "needs_path" };
    let addon_version = addon.as_deref().and_then(read_toc_version);
    let sync_token_set = cfg.sync_token.as_deref().map(str::trim).is_some_and(|t| !t.is_empty());
    let shared = Arc::new(Mutex::new(Shared {
        status: AppStatus {
            discord_handle: cfg.discord_handle.clone(),
            state: initial_state.into(),
            saved_vars_path: sv.as_ref().map(|p| p.display().to_string()),
            addon_path: addon.as_ref().map(|p| p.display().to_string()),
            addon_version,
            latest_addon_version: None,
            addon_download_url: None,
            app_version: env!("CARGO_PKG_VERSION").into(),
            latest_app_version: None,
            last_synced_at: None,
            slab_count: 0,
            wanted_count: 0,
            auto_sync_on_reload: cfg.auto_sync_on_reload,
            auto_update_addon: cfg.auto_update_addon,
            notify_alerts: cfg.notify_alerts,
            portal_url: cfg.portal_url.clone(),
            sync_token_set,
            in_duel_queue: false,
            duel_format: "standard".into(),
            logs: vec![if sv.is_some() {
                "Detected SavedVariables\\PackTCG.lua".into()
            } else {
                "Waiting for PackTCG.lua detection...".into()
            }],
        },
        saved_vars: sv.clone(),
        addon_dir: addon,
        sync_token: cfg.sync_token,
    }));

    let watcher_state = shared.clone();
    let startup_state = shared.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(shared)
        .setup(move |app| {
            let show_item = MenuItem::with_id(app, "show", "Open Companion", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            if let Some(sv_path) = sv {
                if let Some(dir) = sv_path.parent().map(|p| p.to_path_buf()) {
                    let st = watcher_state.clone();
                    std::thread::spawn(move || {
                        let (tx, rx) = std::sync::mpsc::channel();
                        if let Ok(mut watcher) = RecommendedWatcher::new(tx, notify::Config::default()) {
                            let _ = watcher.watch(&dir, RecursiveMode::NonRecursive);
                            while let Ok(Ok(ev)) = rx.recv() {
                                if matches!(ev.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                                    let auto = st.lock().unwrap().status.auto_sync_on_reload;
                                    if auto {
                                        let st_run = st.clone();
                                        tauri::async_runtime::spawn(async move {
                                            let _ = run_sync(st_run).await;
                                        });
                                    }
                                }
                            }
                        }
                    });
                }
            }
            let app_handle = app.handle().clone();
            let auto_state = startup_state.clone();
            tauri::async_runtime::spawn(async move {
                let auto_update = auto_state.lock().unwrap().status.auto_update_addon;
                if auto_update {
                    let _ = check_and_maybe_update_addon(&auto_state, true).await;
                }
                let _ = check_and_maybe_update_app(&app_handle, &auto_state, false).await;
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            detect_paths,
            set_preferences,
            set_connection,
            check_addon_update,
            install_addon_update,
            check_app_update,
            install_app_update,
            toggle_duel_queue,
            sync_now,
            open_portal
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_toc_version() {
        let dir = std::env::temp_dir().join("packtcg_toc_test");
        let _ = fs::create_dir_all(&dir);
        fs::write(dir.join("PackTCG.toc"), "## Interface: 16001\n## Version: 0.4.1\n").unwrap();
        assert_eq!(read_toc_version(&dir), Some("0.4.1".into()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trips_persisted_config() {
        let dir = std::env::temp_dir().join("packtcg_cfg_test");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("config.json");
        let cfg = PersistedConfig {
            discord_handle: "Kip#4242".into(),
            portal_url: "https://tcg.example.com".into(),
            sync_token: Some("secret-token".into()),
            auto_sync_on_reload: false,
            auto_update_addon: true,
            notify_alerts: false,
        };
        save_config_to(&path, &cfg);
        let loaded = load_config_from(&path);
        assert_eq!(loaded, cfg);
        let _ = fs::remove_dir_all(&dir);
    }
}
