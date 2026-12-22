import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

interface AppStatus {
  discordHandle: string;
  state: "synced" | "syncing" | "paused" | "needs_path";
  savedVarsPath: string | null;
  addonPath: string | null;
  addonVersion?: string | null;
  latestAddonVersion?: string | null;
  addonDownloadUrl?: string | null;
  appVersion?: string;
  latestAppVersion?: string | null;
  lastSyncedAt: string | null;
  slabCount: number;
  wantedCount: number;
  autoSyncOnReload: boolean;
  autoUpdateAddon: boolean;
  notifyAlerts: boolean;
  portalUrl: string;
  syncTokenSet?: boolean;
  inDuelQueue?: boolean;
  duelFormat?: string;
  logs: string[];
}

const DEFAULT_STATUS: AppStatus = {
  discordHandle: "Local Collector",
  state: "paused",
  savedVarsPath: "C:\\Program Files (x86)\\World of Warcraft\\_forever_\\WTF\\Account\\SavedVariables\\PackTCG.lua",
  addonPath: "C:\\Program Files (x86)\\World of Warcraft\\_forever_\\Interface\\AddOns\\PackTCG",
  lastSyncedAt: null,
  slabCount: 0,
  wantedCount: 0,
  autoSyncOnReload: true,
  autoUpdateAddon: true,
  notifyAlerts: true,
  portalUrl: "https://dabfellow.party/mnm",
  logs: ["Detected SavedVariables\\PackTCG.lua", "Updated CompanionSync.lua"],
};

const PILL: Record<AppStatus["state"], { label: string; bg: string; fg: string; dot: string }> = {
  synced: { label: "Synced", bg: "#173c22", fg: "#86efac", dot: "#4ade80" },
  syncing: { label: "Syncing", bg: "#422c0c", fg: "#fcd34d", dot: "#fbbf24" },
  paused: { label: "Paused", bg: "#2e2722", fg: "#e7e5e4", dot: "#a8a29e" },
  needs_path: { label: "Path Needed", bg: "#451a1a", fg: "#fca5a5", dot: "#f87171" },
};

export default function App() {
  const [status, setStatus] = useState<AppStatus>(DEFAULT_STATUS);
  const [busy, setBusy] = useState(false);
  const [updatingAddon, setUpdatingAddon] = useState(false);
  const [updatingApp, setUpdatingApp] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [handleInput, setHandleInput] = useState(DEFAULT_STATUS.discordHandle);
  const [portalInput, setPortalInput] = useState(DEFAULT_STATUS.portalUrl);

  const [connError, setConnError] = useState<string | null>(null);
  const [duelFormat, setDuelFormat] = useState("standard");

  const refresh = async () => {
    try {
      const next = await invoke<AppStatus>("get_status");
      setStatus(next);
    } catch {
      // Browser preview uses friendly defaults
    }
  };

  useEffect(() => {
    refresh();
    const timer = setInterval(refresh, 4000);
    return () => clearInterval(timer);
  }, []);

  const togglePref = async (key: "autoSyncOnReload" | "autoUpdateAddon" | "notifyAlerts") => {
    const next = {
      autoSyncOnReload: key === "autoSyncOnReload" ? !status.autoSyncOnReload : status.autoSyncOnReload,
      autoUpdateAddon: key === "autoUpdateAddon" ? !status.autoUpdateAddon : status.autoUpdateAddon,
      notifyAlerts: key === "notifyAlerts" ? !status.notifyAlerts : status.notifyAlerts,
    };
    setStatus((s) => ({ ...s, ...next }));
    try {
      const updated = await invoke<AppStatus>("set_preferences", next);
      setStatus(updated);
    } catch {
      // Browser preview
    }
  };

  const syncNow = async () => {
    setBusy(true);
    try {
      const updated = await invoke<AppStatus>("sync_now");
      setStatus(updated);
    } catch {
      // Browser preview
    } finally {
      setBusy(false);
    }
  };

  const detectPaths = async () => {
    try {
      const updated = await invoke<AppStatus>("detect_paths");
      setStatus(updated);
    } catch {
      // Browser preview
    }
  };

  const openSettings = () => {
    setHandleInput(status.discordHandle);
    setPortalInput(status.portalUrl);
    setConnError(null);
    setShowSettings((v) => !v);
  };

  const saveConnection = async () => {
    setConnError(null);
    try {
      const updated = await invoke<AppStatus>("set_connection", {
        discordHandle: handleInput,
        portalUrl: portalInput,
        syncToken: null,
      });
      setStatus(updated);
      setShowSettings(false);
    } catch (e) {
      setConnError(typeof e === "string" ? e : "Failed to save connection");
    }
  };

  const checkUpdate = async () => {
    try {
      const updated = await invoke<AppStatus>("check_addon_update");
      setStatus(updated);
    } catch {
      // Browser preview / offline
    }
  };

  const installAddonUpdate = async () => {
    setUpdatingAddon(true);
    try {
      const updated = await invoke<AppStatus>("install_addon_update");
      setStatus(updated);
    } catch {
      // Logged in status.logs
    } finally {
      setUpdatingAddon(false);
    }
  };

  const installAppUpdate = async () => {
    setUpdatingApp(true);
    try {
      const updated = await invoke<AppStatus>("install_app_update");
      setStatus(updated);
    } catch {
      // Logged in status.logs
    } finally {
      setUpdatingApp(false);
    }
  };

  const hasAppUpdate =
    Boolean(status.latestAppVersion) &&
    Boolean(status.appVersion) &&
    status.latestAppVersion !== status.appVersion;

  const toggleDuelQueue = async () => {
    try {
      const updated = await invoke<AppStatus>("toggle_duel_queue", {
        format: duelFormat,
        className: "WARRIOR",
        characterName: status.discordHandle,
      });
      setStatus(updated);
    } catch {
      // Browser preview / offline
    }
  };

  const pill = PILL[status.state];

  return (
    <div className="tray-shell">
      {/* 1. Header */}
      <div className="tray-header">
        <div className="tray-brand">
          <img src="/assets/pack_mascot.png" alt="Murloc Mascot" className="tray-avatar" />
          <div>
            <div className="tray-title">Murlocs &amp; Mana</div>
            <div className="tray-sub">
              {status.discordHandle}
              {status.appVersion ? ` · app v${status.appVersion}` : ""}
            </div>
          </div>
        </div>
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <button onClick={openSettings} className="mini-btn" title="Account & Portal Settings">
            {showSettings ? "Close" : "Settings"}
          </button>
          <span className="status-pill" style={{ background: pill.bg, color: pill.fg }}>
            <span className="status-dot" style={{ background: pill.dot }} />
            {pill.label}
          </span>
        </div>
      </div>

      {showSettings && (
        <div className="card-box" style={{ display: "flex", flexDirection: "column", gap: 6 }}>
          <div className="card-top">
            <span className="card-label">Account &amp; Portal</span>
            {status.syncTokenSet && <span style={{ fontSize: 10, color: "#86efac" }}>Account key saved</span>}
          </div>
          <input
            value={handleInput}
            onChange={(e) => setHandleInput(e.target.value)}
            placeholder="Public collector name"
            style={{ background: "#1b140e", border: "1px solid #4a3520", borderRadius: 6, padding: "5px 8px", color: "#f6ebd4", fontSize: 12 }}
          />
          <input
            value={portalInput}
            onChange={(e) => setPortalInput(e.target.value)}
            placeholder="https://dabfellow.party/mnm"
            style={{ background: "#1b140e", border: "1px solid #4a3520", borderRadius: 6, padding: "5px 8px", color: "#f6ebd4", fontSize: 12 }}
          />
          <p style={{fontSize:11}}>Your account is created automatically on your first sync. Keep this installation to retain access. Your chosen collector name is public.</p>
          {connError && <div style={{ color: "#fca5a5", fontSize: 11 }}>{connError}</div>}
          <button onClick={saveConnection} className="btn-primary" style={{ padding: "6px 10px", fontSize: 12 }}>
            Save Connection
          </button>
        </div>
      )}

      {/* 2. WoW Paths */}
      <div className="card-box">
        <div className="card-top">
          <span className="card-label">
            WoW Connection {status.addonVersion ? `· v${status.addonVersion}` : ""}
          </span>
          <div style={{ display: "flex", gap: 6 }}>
            <button onClick={checkUpdate} className="mini-btn">
              Check Update
            </button>
            <button onClick={detectPaths} className="mini-btn">
              Re-scan
            </button>
          </div>
        </div>
        {status.latestAddonVersion && status.addonVersion && status.latestAddonVersion !== status.addonVersion && (
          <div className="path-row" style={{ color: "#fcd34d", justifyContent: "space-between" }}>
            <span>★ Addon update: v{status.latestAddonVersion}</span>
            <button onClick={installAddonUpdate} disabled={updatingAddon} className="mini-btn">
              {updatingAddon ? "Updating..." : "Update Now"}
            </button>
          </div>
        )}
        {hasAppUpdate && (
          <div className="path-row" style={{ color: "#93c5fd", justifyContent: "space-between" }}>
            <span>↑ Companion update: v{status.latestAppVersion}</span>
            <button onClick={installAppUpdate} disabled={updatingApp} className="mini-btn">
              {updatingApp ? "Installing..." : "Restart & Update"}
            </button>
          </div>
        )}
        <div className="path-row" style={{ color: status.savedVarsPath ? "#86efac" : "#fca5a5" }} title={status.savedVarsPath ?? ""}>
          <span>{status.savedVarsPath ? "✓" : "!"}</span>
          <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
            {status.savedVarsPath ? "SavedVariables\\PackTCG.lua linked" : "PackTCG.lua not found"}
          </span>
        </div>
        <div className="path-row" style={{ color: status.addonPath ? "#86efac" : "#fca5a5" }} title={status.addonPath ?? ""}>
          <span>{status.addonPath ? "✓" : "!"}</span>
          <span style={{ overflow: "hidden", textOverflow: "ellipsis" }}>
            {status.addonPath ? "Interface\\AddOns\\PackTCG linked" : "PackTCG addon folder not found"}
          </span>
        </div>
      </div>

      {/* 3. Sync Snapshot */}
      <div className="card-box">
        <div className="card-top" style={{ marginBottom: 2 }}>
          <span className="card-label">Sync Snapshot</span>
          <span style={{ fontSize: 11, color: "#bfa886" }}>
            {status.lastSyncedAt ? `Synced ${status.lastSyncedAt}` : "Ready to sync"}
          </span>
        </div>
        <div className="stat-grid">
          <div className="stat-pill">
            <img src="/assets/grading.png" alt="" />
            <div>
              <div className="stat-val">{status.slabCount}</div>
              <div className="stat-lbl">Special &amp; Slabs</div>
            </div>
          </div>
          <div className="stat-pill">
            <img src="/assets/packs.png" alt="" />
            <div>
              <div className="stat-val">{status.wantedCount}</div>
              <div className="stat-lbl">Wanted Cards</div>
            </div>
          </div>
        </div>
        <div className="log-box">
          {status.logs.slice(0, 2).map((line, i) => (
            <div key={i} style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              • {line}
            </div>
          ))}
        </div>
      </div>

      {/* 4. Three Pill Toggles */}
      <div className="card-box" style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        {[
          { key: "autoSyncOnReload" as const, label: "Auto-sync on /reload", val: status.autoSyncOnReload },
          { key: "autoUpdateAddon" as const, label: "Auto-update addon & sets", val: status.autoUpdateAddon },
          { key: "notifyAlerts" as const, label: "Notify on mail / wanted match", val: status.notifyAlerts },
        ].map((t) => (
          <div key={t.key} className="toggle-row" onClick={() => togglePref(t.key)}>
            <span>{t.label}</span>
            <div className={`switch ${t.val ? "on" : ""}`}>
              <div className="switch-knob" />
            </div>
          </div>
        ))}
      </div>

      {/* 4.5 Arena Quick-Queue */}
      <div className="card-box" style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 8 }}>
        <select
          value={duelFormat}
          onChange={(e) => setDuelFormat(e.target.value)}
          disabled={Boolean(status.inDuelQueue)}
          style={{ background: "#1b140e", border: "1px solid #4a3520", borderRadius: 6, padding: "4px 6px", color: "#f6ebd4", fontSize: 11 }}
        >
          <option value="standard">Standard</option>
          <option value="card_locked">Card-Locked</option>
          <option value="sealed">Sealed</option>
        </select>
        <button onClick={toggleDuelQueue} className="mini-btn" style={{ flex: 1 }}>
          {status.inDuelQueue ? "Leave Arena Queue" : "Queue for Duel"}
        </button>
      </div>

      {!status.syncTokenSet && <p style={{fontSize:11}}>Sync publishes your card collection, collector name, trades and battle stats to the public Tavern. Your account key stays on this PC.</p>}
      {connError && !showSettings && <p style={{color:"#fca5a5",fontSize:11}}>{connError}</p>}
      {/* 5. Footer */}
      <div className="footer-actions">
        <button onClick={syncNow} disabled={busy} className="btn-primary">
          {busy ? "Syncing..." : status.syncTokenSet ? "Sync Now" : "Create account & sync publicly"}
        </button>
        <button
          onClick={() => invoke("open_portal").catch(e => setConnError(String(e)))}
          className="btn-secondary"
        >
          Open Web Portal
        </button>
      </div>
    </div>
  );
}
