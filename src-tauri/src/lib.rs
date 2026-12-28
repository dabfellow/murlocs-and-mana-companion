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

fn default_true() -> bool { true }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PersistedConfig {
    pub discord_handle: String,
    pub portal_url: String,
    pub sync_token: Option<String>,
    pub auto_sync_on_reload: bool,
    pub auto_update_addon: bool,
    pub notify_alerts: bool,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default = "default_true")]
    pub auto_update_app: bool,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            discord_handle: "Local Collector".into(),
            portal_url: "https://dabfellow.party/mnm".into(),
            sync_token: None,
            auto_sync_on_reload: true,
            auto_update_addon: true,
            notify_alerts: true,
            start_with_windows: false,
            auto_update_app: true,
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_start_with_windows(enabled: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
    const VAL_NAME: &str = "MurlocsAndManaCompanion";

    if enabled {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let exe_quoted = format!("\"{}\"", exe.display());
        let status = std::process::Command::new("reg")
            .args(["add", RUN_KEY, "/v", VAL_NAME, "/t", "REG_SZ", "/d", &exe_quoted, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("Could not enable Start with Windows.".into());
        }
    } else {
        let _ = std::process::Command::new("reg")
            .args(["delete", RUN_KEY, "/v", VAL_NAME, "/f"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn apply_start_with_windows(_enabled: bool) -> Result<(), String> {
    Ok(())
}

fn valid_token(t: &str) -> bool { t.len()==64 && t.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) }
fn account_id(t: &str) -> String { use sha2::{Digest,Sha256}; let h=format!("{:x}",Sha256::digest(t.as_bytes())); format!("collector-{}",&h[..30]) }
fn new_token() -> Result<String,String> { let mut bytes=[0u8;32]; getrandom::getrandom(&mut bytes).map_err(|_|"Unable to generate secure account key.".to_string())?; Ok(bytes.iter().map(|b|format!("{:02x}",b)).collect()) }
/// The trust verdict worth telling the player. The website puts "client_report_unverified" on every collection
/// it is sent, so on its own it says nothing about this save.
fn shown_trust(status: &str, flags: &[String]) -> (String, Vec<String>) {
    let real: Vec<String> = flags.iter().filter(|f| *f != "client_report_unverified").cloned().collect();
    let status = if real.is_empty() && !flags.is_empty() { "verified" } else { status };
    (status.to_string(), real)
}
fn trusted_portal(url:&str)->bool { url.trim_end_matches('/')=="https://dabfellow.party/mnm" || (cfg!(debug_assertions) && url.trim_end_matches('/')=="http://127.0.0.1:4179/mnm") }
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

/// The player's Mrgl Level from the save file, for the rank badge in the window.
fn read_level(saved_vars: &Path) -> Option<i64> {
    let text = fs::read_to_string(saved_vars).ok()?;
    lua_parser::parse_pack_tcg_db(&text).ok().map(|p| p.tcg_level)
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
    pub tcg_level: Option<i64>,
    pub slab_count: usize,
    pub wanted_count: usize,
    pub auto_sync_on_reload: bool,
    pub auto_update_addon: bool,
    pub notify_alerts: bool,
    pub start_with_windows: bool,
    pub auto_update_app: bool,
    pub portal_url: String,
    pub sync_token_set: bool,
    pub in_duel_queue: bool,
    pub duel_format: String,
    pub trust_status: Option<String>,
    pub trust_flags: Vec<String>,
    pub logs: Vec<String>,
}

struct Shared {
    status: AppStatus,
    saved_vars: Option<PathBuf>,
    addon_dir: Option<PathBuf>,
    sync_token: Option<String>,
    last_sync_payload: Option<wow_paths::CompanionSyncPayload>,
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
            start_with_windows: self.status.start_with_windows,
            auto_update_app: self.status.auto_update_app,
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
    character_name: String,
    tcg_level: i64,
    tcg_xp: i64,
    coins: i64,
    dust: i64,
    record: lua_parser::BattleRecord,
    achievements_count: usize,
    achievements_done: std::collections::HashMap<String, i64>,
    plain_counts: std::collections::HashMap<String, i64>,
    special_copies: Vec<lua_parser::SpecialCopy>,
    wanted: Vec<String>,
    claimed_promo_ids: Vec<String>,
    market: Vec<lua_parser::MarketEvent>,
    for_trade_ids: Vec<i64>,
    half_grades: bool,
    season: Option<String>,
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
    #[serde(default)]
    sha256: Option<String>,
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

    if !trusted_portal(&portal_url) {
        return Err("Use the official Tavern portal.".into());
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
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
            match addon_updater::download_and_install_addon(&portal_url, dir, dl_url, info.sha256.as_deref()).await {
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

async fn run_sync(shared_arc: SharedState, manual: bool) -> AppStatus {
    let (sv_path, addon_path, portal_url, display_name, mut sync_token, auto_update) = {
        let mut s = shared_arc.lock().unwrap();
        if s.status.state=="syncing" { return s.status.clone(); }
        if !trusted_portal(&s.status.portal_url) { s.status.state="paused".into(); push_log(&mut s,"Use the official Tavern portal."); return s.status.clone(); }
        if !manual && !s.sync_token.as_deref().is_some_and(valid_token) { s.status.state="paused".into(); return s.status.clone(); }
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

    if !sync_token.as_deref().is_some_and(valid_token) {
        let mut s=shared_arc.lock().unwrap();
        let token=match new_token(){Ok(t)=>t,Err(e)=>{s.status.state="paused".into();push_log(&mut s,e);return s.status.clone();}};
        s.sync_token=Some(token.clone());
        s.status.sync_token_set=true;
        s.persist();
        if load_config_from(&config_path()).sync_token.as_deref()!=Some(token.as_str()) {s.sync_token=None;s.status.sync_token_set=false;s.status.state="paused".into();push_log(&mut s,"Cannot save account key; sync cancelled.");return s.status.clone();}
        sync_token=Some(token);
    }
    let handle=account_id(sync_token.as_deref().unwrap());
    shared_arc.lock().unwrap().status.tcg_level = Some(parsed.tcg_level);
    let slab_count = parsed.special_copies.len();
    let wanted_count = parsed.wanted.len();
    let addon_integrity_hash = addon_path
        .as_deref()
        .and_then(addon_updater::compute_addon_lua_hash);
    let installed_addon_version = addon_path.as_deref().and_then(read_toc_version);
    let payload = SnapshotUpload {
        discord_handle: handle,
        character_name: display_name,
        tcg_level: parsed.tcg_level,
        tcg_xp: parsed.tcg_xp,
        coins: parsed.coins,
        dust: parsed.dust,
        record: parsed.record,
        achievements_count: parsed.achievements_count,
        achievements_done: parsed.achievements_done,
        plain_counts: parsed.plain_counts,
        special_copies: parsed.special_copies,
        wanted: parsed.wanted,
        claimed_promo_ids: parsed.claimed_promo_ids,
        market: parsed.market,
        for_trade_ids: Vec::new(),
        half_grades: true,
        season: parsed.season,
        seal: parsed.seal,
        integrity: SnapshotIntegrity {
            save_tampered: parsed.save_tampered,
            lua_hash: addon_integrity_hash.as_ref().map(|(h, _)| h.clone()),
            lua_file_count: addon_integrity_hash.as_ref().map(|(_, n)| *n),
            addon_version: installed_addon_version,
        },
        synced_at: "just now".into(),
    };

    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().expect("HTTP client");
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
                    match addon_updater::download_and_install_addon(&portal_url, dir, dl_url, info.sha256.as_deref()).await {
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
            s.last_sync_payload = Some(sync_back.clone());
            if let Some(dir) = &addon_path {
                match wow_paths::write_companion_sync_lua(dir, &sync_back) {
                    Ok(_) => push_log(&mut s, "Updated PackTCG/Data/CompanionSync.lua"),
                    Err(e) => push_log(&mut s, format!("Write sync lua failed: {e}")),
                }
            }
            if let Some(trust) = &sync_back.trust {
                let (status, flags) = shown_trust(&trust.status, &trust.flags);
                s.status.trust_status = Some(status.clone());
                s.status.trust_flags = flags.clone();
                if status == "flagged" {
                    let reasons = if flags.is_empty() {
                        "unspecified".to_string()
                    } else {
                        flags.join(", ")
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
    s.status.tcg_level = sv.as_deref().and_then(read_level);
    s.status.addon_version = addon.as_deref().and_then(read_toc_version);
    s.status.state = if s.saved_vars.is_some() { "paused".into() } else { "needs_path".into() };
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
fn set_auto_update_app(state: State<'_, SharedState>, enabled: bool) -> AppStatus {
    let mut s = state.lock().unwrap();
    s.status.auto_update_app = enabled;
    s.persist();
    s.status.clone()
}

#[tauri::command]
fn set_start_with_windows(state: State<'_, SharedState>, enabled: bool) -> Result<AppStatus, String> {
    apply_start_with_windows(enabled)?;
    let mut s = state.lock().unwrap();
    s.status.start_with_windows = enabled;
    s.persist();
    push_log(
        &mut s,
        if enabled {
            "Enabled Start with Windows."
        } else {
            "Disabled Start with Windows."
        },
    );
    Ok(s.status.clone())
}

#[tauri::command]
fn set_connection(
    state: State<'_, SharedState>,
    discord_handle: String,
    portal_url: String,
    sync_token: Option<String>,
) -> Result<AppStatus, String> {
    let handle = discord_handle.trim().to_string();
    if handle.is_empty() || handle.len()>40 || handle.chars().any(char::is_control) {
        return Err("Collector handle cannot be empty.".into());
    }
    let url = portal_url.trim().trim_end_matches('/').to_string();
    if !trusted_portal(&url) { return Err("Use the official Tavern portal.".into()); }
    let mut s=state.lock().unwrap();
    if s.status.state=="syncing" { return Err("Wait for sync to finish.".into()); }
    if sync_token.is_some() { return Err("Account keys are managed by Companion.".into()); }
    if url!=s.status.portal_url && s.sync_token.as_deref().is_some_and(valid_token) { return Err("Cannot move an existing account to another portal.".into()); }
    s.status.discord_handle=handle;
    s.status.portal_url=url.clone();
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
    Ok(run_sync(state.inner().clone(),true).await)
}

#[tauri::command]
async fn toggle_duel_queue(
    state: State<'_, SharedState>,
    format: String,
    class_name: String,
    character_name: Option<String>,
) -> Result<AppStatus, String> {
    let (currently_queued, handle, portal_url, sync_token) = {
        let s = state.lock().unwrap();
        (
            s.status.in_duel_queue,
            s.sync_token.as_deref().filter(|t|valid_token(t)).map(account_id).ok_or("Sync your account first.")?,
            s.status.portal_url.clone(),
            s.sync_token.clone(),
        )
    };
    if !trusted_portal(&portal_url){return Err("Use the official Tavern portal.".into());}
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().map_err(|e|e.to_string())?;
    let base = portal_url.trim_end_matches('/');
    if currently_queued {
        let url = format!("{base}/api/matchmaking");
        let mut req = client.delete(&url).query(&[("handle", &handle)]);
        if let Some(tok) = sync_token.as_deref().map(str::trim).filter(|t| !t.is_empty()) { req = req.bearer_auth(tok); }
        let resp = req.send().await.map_err(|e| e.to_string())?;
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
        let mut req = client.post(format!("{base}/api/matchmaking")).json(&body);
        if let Some(tok) = sync_token.as_deref().map(str::trim).filter(|t| !t.is_empty()) { req = req.bearer_auth(tok); }
        let resp = req.send()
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

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromoRedeemApiResponse {
    claim: wow_paths::PromoClaim,
    #[serde(default)]
    promo_claims: Vec<wow_paths::PromoClaim>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RedeemPromoResult {
    pub claim: wow_paths::PromoClaim,
    pub pending_count: usize,
    pub wrote_sync_file: bool,
}

#[tauri::command]
async fn redeem_promo(state: State<'_, SharedState>, code: String) -> Result<RedeemPromoResult, String> {
    let trimmed = code.trim().to_string();
    if trimmed.is_empty() {
        return Err("Enter a promo code first.".into());
    }
    let (handle, portal_url, sync_token, player) = {
        let s = state.lock().unwrap();
        let token = s
            .sync_token
            .clone()
            .filter(|t| valid_token(t))
            .ok_or_else(|| "Click Link & Sync first.".to_string())?;
        let player = s
            .saved_vars
            .as_deref()
            .and_then(wow_paths::player_key)
            .ok_or_else(|| "Click Rescan to find your WoW folder first.".to_string())?;
        (account_id(&token), s.status.portal_url.clone(), token, player)
    };
    if !trusted_portal(&portal_url) {
        return Err("Use the official Tavern portal.".into());
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("{}/api/promo/redeem", portal_url.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .bearer_auth(&sync_token)
        .json(&serde_json::json!({ "handle": handle, "code": trimmed, "player": player }))
        .send()
        .await
        .map_err(|e| format!("Portal offline ({e})"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| format!("Portal returned HTTP {}", status.as_u16()));
        return Err(msg);
    }
    let api: PromoRedeemApiResponse =
        serde_json::from_str(&text).map_err(|e| format!("Invalid promo response: {e}"))?;
    let pending_count = api.promo_claims.len();

    let mut s = state.lock().unwrap();
    let wrote_sync_file = if let Some(dir) = s.addon_dir.clone() {
        let result = if let Some(payload) = s.last_sync_payload.as_mut() {
            payload.promo_claims = api.promo_claims.clone();
            wow_paths::write_companion_sync_lua(&dir, payload)
        } else {
            wow_paths::update_companion_sync_promo_claims(&dir, &api.promo_claims)
        };
        match result {
            Ok(_) => {
                push_log(&mut s, "Redeemed promo code (type /reload in WoW to claim).");
                true
            }
            Err(e) => {
                push_log(&mut s, format!("Promo saved online, but write failed: {e}"));
                false
            }
        }
    } else {
        push_log(&mut s, "Redeemed promo code. Link PackTCG folder to deliver.");
        false
    };

    Ok(RedeemPromoResult {
        claim: api.claim,
        pending_count,
        wrote_sync_file,
    })
}

#[tauri::command]
async fn open_portal(app: AppHandle,state: State<'_, SharedState>) -> Result<(),String> {
    let (url,token)={let s=state.lock().unwrap();(s.status.portal_url.clone(),s.sync_token.clone())};
    if !trusted_portal(&url){return Err("Use the official Tavern portal.".into());}
    let base=url.trim_end_matches('/');
    let target=if let Some(t)=token.filter(|t|valid_token(t)) {
        let h=account_id(&t);
        let client=reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().map_err(|e|e.to_string())?;
        let response=client.post(format!("{base}/api/account/pair")).bearer_auth(t).json(&serde_json::json!({"handle":h})).send().await.map_err(|e|e.to_string())?;
        if !response.status().is_success(){return Err("Sync your collection before opening your account.".into());}
        let value:serde_json::Value=response.json().await.map_err(|e|e.to_string())?;
        let code=value["code"].as_str().filter(|c|valid_token(c)).ok_or("Invalid sign-in code.")?;
        format!("{base}/#pair={code}")
    } else {format!("{base}/")};
    app.shell().open(target,None).map_err(|e|e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let cfg = load_config_from(&config_path());
    let (sv, addon) = wow_paths::detect_wow_paths();
    let initial_state = if sv.is_some() { "paused" } else { "needs_path" };
    let addon_version = addon.as_deref().and_then(read_toc_version);
    let sync_token_set = cfg.sync_token.as_deref().is_some_and(valid_token);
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
            tcg_level: sv.as_deref().and_then(read_level),
            slab_count: 0,
            wanted_count: 0,
            auto_sync_on_reload: cfg.auto_sync_on_reload,
            auto_update_addon: cfg.auto_update_addon,
            notify_alerts: cfg.notify_alerts,
            start_with_windows: cfg.start_with_windows,
            auto_update_app: cfg.auto_update_app,
            portal_url: cfg.portal_url.clone(),
            sync_token_set,
            in_duel_queue: false,
            duel_format: "standard".into(),
            trust_status: None,
            trust_flags: vec![],
            logs: vec![if sv.is_some() {
                "Detected SavedVariables\\PackTCG.lua".into()
            } else {
                "Waiting for PackTCG.lua detection...".into()
            }],
        },
        saved_vars: sv.clone(),
        addon_dir: addon,
        sync_token: cfg.sync_token,
        last_sync_payload: None,
    }));

    let watcher_state = shared.clone();
    let startup_state = shared.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(shared)
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
            }
        })
        .setup(move |app| {
            let show_item = MenuItem::with_id(app, "show", "Open Companion", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&menu)
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        if let Some(w) = tray.app_handle().get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.unminimize();
                            let _ = w.set_focus();
                        }
                    }
                })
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
                                            let _ = run_sync(st_run,false).await;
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
                // Brief settle, then auto-sync on launch
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                let auto_sync = auto_state.lock().unwrap().status.auto_sync_on_reload;
                if auto_sync {
                    let _ = run_sync(auto_state.clone(), false).await;
                }
                loop {
                    let (auto_update_addon, auto_update_app) = {
                        let s = auto_state.lock().unwrap();
                        (s.status.auto_update_addon, s.status.auto_update_app)
                    };
                    if auto_update_addon {
                        let _ = check_and_maybe_update_addon(&auto_state, true).await;
                    }
                    let _ = check_and_maybe_update_app(&app_handle, &auto_state, auto_update_app).await;
                    tokio::time::sleep(std::time::Duration::from_secs(900)).await;
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_status,
            detect_paths,
            set_preferences,
            set_start_with_windows,
            set_auto_update_app,
            set_connection,
            check_addon_update,
            install_addon_update,
            check_app_update,
            install_app_update,
            toggle_duel_queue,
            redeem_promo,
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
    fn the_label_every_collection_gets_is_not_shown_to_the_player() {
        let flags = |f: &[&str]| f.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(shown_trust("flagged", &flags(&["client_report_unverified"])), ("verified".into(), vec![]));
        let both = flags(&["client_report_unverified", "save_tampered"]);
        assert_eq!(shown_trust("flagged", &both), ("flagged".into(), flags(&["save_tampered"])));
        assert_eq!(shown_trust("flagged", &[]), ("flagged".into(), vec![]));
        assert_eq!(shown_trust("verified", &[]), ("verified".into(), vec![]));
    }

    #[test]
    #[ignore = "isolated production smoke; requires MNM_QA_CONFIG and isolated APPDATA"]
    fn native_first_sync_live_qa() {
        let root=PathBuf::from(std::env::var("MNM_QA_CONFIG").expect("isolated QA only"));
        assert!(config_path().starts_with(&root));
        fs::create_dir_all(&root).unwrap();
        let fixture=root.join("fake-PackTCG.lua");
        let sample=|n|format!(r#"PackTCGDB = {{ ["tcgLevel"] = 5, ["collection"] = {{ ["plain"] = {{ ["ELW-001"] = {n} }}, ["special"] = {{ [42] = {{ ["card"] = "ELW-001", ["grade"] = 10, ["company"] = "gilded" }} }} }} }}"#);
        fs::write(&fixture,sample(2)).unwrap();
        let status=AppStatus {
          discord_handle:"Temporary native QA".into(),state:"paused".into(),saved_vars_path:Some(fixture.display().to_string()),addon_path:None,addon_version:None,latest_addon_version:None,addon_download_url:None,app_version:"0.1.2".into(),latest_app_version:None,last_synced_at:None,tcg_level:None,slab_count:0,wanted_count:0,auto_sync_on_reload:true,auto_update_addon:false,notify_alerts:false,start_with_windows:false,auto_update_app:true,portal_url:"https://dabfellow.party/mnm".into(),sync_token_set:false,in_duel_queue:false,duel_format:"standard".into(),trust_status:None,trust_flags:vec![],logs:vec![]
        };
        let shared=Arc::new(Mutex::new(Shared{status,saved_vars:Some(fixture.clone()),addon_dir:None,sync_token:None,last_sync_payload:None}));
        tauri::async_runtime::block_on(async {
          let before=run_sync(shared.clone(),false).await;
          assert!(!before.sync_token_set);
          let first=run_sync(shared.clone(),true).await;
          let token=shared.lock().unwrap().sync_token.clone().unwrap_or_else(||panic!("key not generated: {:?}",first.logs));
          let handle=account_id(&token);
          let client=reqwest::Client::new();
          fs::write(&fixture,sample(4)).unwrap();
          let second=run_sync(shared.clone(),false).await;
          let same=load_config_from(&config_path()).sync_token.as_deref()==Some(&token);
          let collection=client.get(format!("https://dabfellow.party/mnm/api/collections/{handle}")).send().await.unwrap().json::<serde_json::Value>().await.unwrap();
          let cleanup=client.delete("https://dabfellow.party/mnm/api/account").query(&[("handle",&handle)]).bearer_auth(&token).send().await.unwrap();
          let _=fs::remove_file(config_path());let _=fs::remove_file(&fixture);
          assert!(cleanup.status().is_success(),"temporary account cleanup failed");
          assert_eq!(first.state,"synced", "{:?}",first.logs);
          assert_eq!(second.state,"synced", "{:?}",second.logs);
          assert_ne!(first.last_synced_at.as_deref(),Some("just now"),"native response did not deserialize");
          assert!(same);
          assert_eq!(collection["plainCounts"]["ELW-001"].as_i64(),Some(4));
          assert_eq!(collection["specialCopies"].as_array().unwrap().len(),1);
          println!("Native Companion first sync, persisted key, re-sync, and cleanup verified.");
        });
    }
    #[test]
    fn account_keys_are_unique_and_stable() {
        let a=new_token().unwrap();let b=new_token().unwrap();assert!(valid_token(&a));assert_ne!(a,b);assert_ne!(account_id(&a),account_id(&b));assert_eq!(account_id(&a),account_id(&a));assert_eq!(account_id(&"a".repeat(64)),"collector-ffe054fe7ae0cb6dc65c3af9b61d52");
    }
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
            start_with_windows: false,
            auto_update_app: true,
        };
        save_config_to(&path, &cfg);
        let loaded = load_config_from(&path);
        assert_eq!(loaded, cfg);
        let _ = fs::remove_dir_all(&dir);
    }
}
