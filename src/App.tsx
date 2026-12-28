import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

interface AppStatus {
  discordHandle: string;
  state: "synced" | "syncing" | "paused" | "needs_path";
  savedVarsPath: string | null;
  addonPath: string | null;
  addonVersion?: string | null;
  latestAddonVersion?: string | null;
  appVersion?: string;
  latestAppVersion?: string | null;
  lastSyncedAt: string | null;
  tcgLevel?: number | null;
  autoSyncOnReload: boolean;
  autoUpdateAddon: boolean;
  notifyAlerts: boolean;
  startWithWindows: boolean;
  autoUpdateApp: boolean;
  portalUrl: string;
  syncTokenSet?: boolean;
  trustStatus?: "verified" | "flagged" | null;
  trustFlags?: string[];
}

const DEFAULT_STATUS: AppStatus = {
  discordHandle: "Local Collector",
  state: "paused",
  savedVarsPath: null,
  addonPath: null,
  lastSyncedAt: null,
  autoSyncOnReload: true,
  autoUpdateAddon: true,
  notifyAlerts: true,
  startWithWindows: false,
  autoUpdateApp: true,
  portalUrl: "https://dabfellow.party/mnm",
};

/** Midnight US Eastern, the same moment as Season.LAUNCH in the addon. */
const LAUNCH = Date.UTC(2027, 0, 1, 5);

const PILL: Record<AppStatus["state"], { label: string; bg: string; fg: string; dot: string }> = {
  synced: { label: "Synced", bg: "#173c22", fg: "#86efac", dot: "#4ade80" },
  syncing: { label: "Syncing", bg: "#422c0c", fg: "#fcd34d", dot: "#fbbf24" },
  paused: { label: "Ready", bg: "#2e2722", fg: "#e7e5e4", dot: "#a8a29e" },
  needs_path: { label: "Setup", bg: "#451a1a", fg: "#fca5a5", dot: "#f87171" },
};

/** Same ranks as the addon (Core/Leveling.lua): a new one every ten levels. */
const RANKS = [
  "Spawnling",
  "Puddle Splasher",
  "Fishmonger",
  "Mrrgl Raider",
  "Deep Oracle",
  "Big Mrgl",
  "Lord of the Murlocs",
];

function rankOf(level: number) {
  const i = Math.max(0, Math.min(RANKS.length - 1, Math.floor(level / 10)));
  return { name: RANKS[i], art: `/assets/level_badge_${Math.max(1, Math.min(60, Math.floor(level)))}.png` };
}

function isNewerVersion(installed: string, candidate: string): boolean {
  const parse = (s: string) =>
    s
      .trim()
      .replace(/^[vV]/, "")
      .split(/[.\-+]/)
      .filter((p) => /^\d+$/.test(p))
      .map((p) => Number(p));
  const a = parse(installed);
  const b = parse(candidate);
  if (a.length === 0 || b.length === 0) return installed.trim() !== candidate.trim();
  const len = Math.max(a.length, b.length);
  for (let i = 0; i < len; i++) {
    const av = a[i] ?? 0;
    const bv = b[i] ?? 0;
    if (bv !== av) return bv > av;
  }
  return false;
}

function formatLastSynced(value: string | null, tick: number): string {
  void tick;
  if (!value) return "Not synced yet";
  if (value.toLowerCase() === "just now") return "Last synced just now";
  const parsed = Date.parse(value);
  if (!Number.isFinite(parsed)) return `Last synced ${value}`;
  const sec = Math.max(0, Math.floor((Date.now() - parsed) / 1000));
  if (sec < 10) return "Last synced just now";
  if (sec < 60) return `Last synced ${sec}s ago`;
  const min = Math.floor(sec / 60);
  if (min < 60) return `Last synced ${min}m ago`;
  const hr = Math.floor(min / 60);
  if (hr < 24) return `Last synced ${hr}h ago`;
  const days = Math.floor(hr / 24);
  return `Last synced ${days}d ago`;
}

interface PromoReward {
  coins?: number;
  xp?: number;
  packs?: Array<[string, number]>;
  cards?: string[];
  sleeve?: string;
}

interface RedeemPromoResult {
  claim: { id: string; reward: PromoReward; redeemedAt: string };
  pendingCount: number;
  wroteSyncFile: boolean;
}

function summarizeReward(reward: PromoReward): string {
  const parts: string[] = [];
  if (reward.coins) parts.push(`${reward.coins} coins`);
  if (reward.xp) parts.push(`${reward.xp} XP`);
  // The app has no list of pack, card or card back names; the game says exactly what arrived.
  let tickets = 0;
  let packs = 0;
  for (const [id, n] of reward.packs ?? []) {
    const rarity = /^wildcard:(.)(.*)$/.exec(id); // "wildcard:rare" is a trade-up wildcard, not a pack
    if (rarity) parts.push(`${n} ${rarity[1].toUpperCase()}${rarity[2]} Wildcard${n === 1 ? "" : "s"}`);
    else if (id === "ticket") tickets += n;
    else packs += n;
  }
  if (packs) parts.push(packs === 1 ? "a pack" : `${packs} packs`);
  if (tickets) parts.push(tickets === 1 ? "a Golden Ticket" : `${tickets} Golden Tickets`);
  const cards = reward.cards?.length ?? 0;
  if (cards) parts.push(cards === 1 ? "a card" : `${cards} cards`);
  if (reward.sleeve) parts.push("a card back");
  return parts.length > 0 ? parts.join(", ") : "your reward";
}

export default function App() {
  const [status, setStatus] = useState<AppStatus>(DEFAULT_STATUS);
  const [busy, setBusy] = useState(false);
  const [checkingApp, setCheckingApp] = useState(false);
  const [updatingAddon, setUpdatingAddon] = useState(false);
  const [updatingApp, setUpdatingApp] = useState(false);
  const [showSettings, setShowSettings] = useState(false);
  const [handleInput, setHandleInput] = useState(DEFAULT_STATUS.discordHandle);
  const [promoCode, setPromoCode] = useState("");
  const [redeemingPromo, setRedeemingPromo] = useState(false);
  const [promoMsg, setPromoMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [connError, setConnError] = useState<string | null>(null);
  const [tick, setTick] = useState(0);

  const refresh = async () => {
    try {
      const next = await invoke<AppStatus>("get_status");
      setStatus(next);
    } catch {
      // Browser preview
    }
  };

  useEffect(() => {
    refresh();
    const timer = setInterval(refresh, 4000);
    const clock = setInterval(() => setTick((t) => t + 1), 15000);
    return () => {
      clearInterval(timer);
      clearInterval(clock);
    };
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

  const toggleStartWithWindows = async () => {
    const nextVal = !status.startWithWindows;
    setStatus((s) => ({ ...s, startWithWindows: nextVal }));
    try {
      const updated = await invoke<AppStatus>("set_start_with_windows", { enabled: nextVal });
      setStatus(updated);
    } catch (e) {
      setStatus((s) => ({ ...s, startWithWindows: !nextVal }));
      setConnError(typeof e === "string" ? e : "Could not update startup setting");
    }
  };

  const toggleAutoUpdateApp = async () => {
    const nextVal = !status.autoUpdateApp;
    setStatus((s) => ({ ...s, autoUpdateApp: nextVal }));
    try {
      const updated = await invoke<AppStatus>("set_auto_update_app", { enabled: nextVal });
      setStatus(updated);
    } catch {
      // Browser preview
    }
  };

  const checkAppUpdate = async () => {
    setCheckingApp(true);
    setConnError(null);
    try {
      const updated = await invoke<AppStatus>("check_app_update");
      setStatus(updated);
    } catch (e) {
      setConnError(typeof e === "string" ? e : "Update check failed");
    } finally {
      setCheckingApp(false);
    }
  };

  const syncNow = async () => {
    setBusy(true);
    setConnError(null);
    try {
      const updated = await invoke<AppStatus>("sync_now");
      setStatus(updated);
    } catch (e) {
      setConnError(typeof e === "string" ? e : "Sync failed");
    } finally {
      setBusy(false);
    }
  };

  const redeemPromo = async () => {
    const trimmed = promoCode.trim();
    if (!trimmed) {
      setPromoMsg({ ok: false, text: "Enter a promo code first." });
      return;
    }
    setRedeemingPromo(true);
    setPromoMsg(null);
    try {
      const res = await invoke<RedeemPromoResult>("redeem_promo", { code: trimmed });
      const summary = summarizeReward(res.claim.reward);
      setPromoCode("");
      setPromoMsg({
        ok: true,
        text: res.wroteSyncFile
          ? `Code accepted! Type /reload in WoW to get ${summary}.`
          : "Code accepted! Click Rescan to find your WoW folder, then Sync Now.",
      });
      refresh();
    } catch (e) {
      setPromoMsg({ ok: false, text: typeof e === "string" ? e : "Could not redeem code." });
    } finally {
      setRedeemingPromo(false);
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
    setConnError(null);
    setShowSettings((v) => !v);
  };

  const saveName = async () => {
    setConnError(null);
    try {
      const updated = await invoke<AppStatus>("set_connection", {
        discordHandle: handleInput,
        portalUrl: status.portalUrl,
        syncToken: null,
      });
      setStatus(updated);
      setShowSettings(false);
    } catch (e) {
      setConnError(typeof e === "string" ? e : "Failed to save name");
    }
  };

  const installAddonUpdate = async () => {
    setUpdatingAddon(true);
    setConnError(null);
    try {
      const updated = await invoke<AppStatus>("install_addon_update");
      setStatus(updated);
    } catch (e) {
      setConnError(typeof e === "string" ? e : "Addon update failed");
    } finally {
      setUpdatingAddon(false);
    }
  };

  const installAppUpdate = async () => {
    setUpdatingApp(true);
    setConnError(null);
    try {
      const updated = await invoke<AppStatus>("install_app_update");
      setStatus(updated);
    } catch (e) {
      setConnError(typeof e === "string" ? e : "Companion update failed");
    } finally {
      setUpdatingApp(false);
    }
  };

  const hasAddonUpdate =
    Boolean(status.latestAddonVersion) &&
    Boolean(status.addonVersion) &&
    isNewerVersion(status.addonVersion!, status.latestAddonVersion!);

  const hasAppUpdate =
    Boolean(status.latestAppVersion) &&
    Boolean(status.appVersion) &&
    isNewerVersion(status.appVersion!, status.latestAppVersion!);

  const pill = PILL[status.state];
  const rank = status.tcgLevel ? rankOf(status.tcgLevel) : null;

  return (
    <div className="tray-shell">
      {/* Header */}
      <header className="tray-header">
        <div className="tray-brand">
          <img src="/assets/pack_mascot.png" alt="" className="tray-avatar" />
          <div className="tray-brand-text">
            <div className="tray-title">Murlocs &amp; Mana</div>
            <div className="tray-sub">
              {status.discordHandle}
              {status.appVersion ? ` · v${status.appVersion}` : ""}
            </div>
          </div>
        </div>
        <div className="tray-header-right">
          <button onClick={openSettings} className="icon-btn" title="Settings" aria-label="Settings">
            {showSettings ? "✕" : "⚙"}
          </button>
          <span className="status-pill" style={{ background: pill.bg, color: pill.fg }}>
            <span className="status-dot" style={{ background: pill.dot }} />
            {pill.label}
          </span>
        </div>
      </header>

      {/* Addon update banner (only shown on main screen) */}
      {hasAddonUpdate && !showSettings && (
        <div className="update-stack">
          <div className="update-banner addon">
            <span>Addon v{status.latestAddonVersion} ready</span>
            <button onClick={installAddonUpdate} disabled={updatingAddon} className="mini-btn accent">
              {updatingAddon ? "Updating…" : "Update"}
            </button>
          </div>
        </div>
      )}

      {showSettings ? (
        <section className="card-box settings-box">
          <div className="card-top">
            <span className="card-label">Settings</span>
            {status.syncTokenSet && <span className="ok-tag">Key saved</span>}
          </div>

          <label className="field-lbl">Collector Name (public)</label>
          <input
            className="text-input"
            value={handleInput}
            onChange={(e) => setHandleInput(e.target.value)}
            placeholder="Collector name"
          />

          <div className="settings-toggles">
            <div className="toggle-row" onClick={() => togglePref("notifyAlerts")}>
              <span>Mail &amp; wanted alerts</span>
              <div className={`switch ${status.notifyAlerts ? "on" : ""}`}>
                <div className="switch-knob" />
              </div>
            </div>
            <div className="toggle-row" onClick={toggleStartWithWindows}>
              <span>Start with Windows</span>
              <div className={`switch ${status.startWithWindows ? "on" : ""}`}>
                <div className="switch-knob" />
              </div>
            </div>
            <div className="toggle-row" onClick={toggleAutoUpdateApp}>
              <span>Auto-update Companion</span>
              <div className={`switch ${status.autoUpdateApp ? "on" : ""}`}>
                <div className="switch-knob" />
              </div>
            </div>
          </div>

          {hasAppUpdate ? (
            <div className="update-banner app">
              <span>App v{status.latestAppVersion} ready</span>
              <button onClick={installAppUpdate} disabled={updatingApp} className="mini-btn accent">
                {updatingApp ? "Updating…" : "Update"}
              </button>
            </div>
          ) : (
            <button onClick={checkAppUpdate} disabled={checkingApp} className="mini-btn check-btn">
              {checkingApp ? "Checking…" : "Check for Companion update"}
            </button>
          )}

          {status.trustStatus === "flagged" && (
            <div className="err-text" title={status.trustFlags?.join(", ")}>
              Online features paused: {status.trustFlags?.length ? status.trustFlags.join(", ") : "save flagged"}
            </div>
          )}

          {connError && <div className="err-text">{connError}</div>}

          <div className="btn-row">
            <button onClick={saveName} className="btn-primary">
              Save
            </button>
            <button onClick={() => setShowSettings(false)} className="btn-secondary">
              Back
            </button>
          </div>
        </section>
      ) : (
        <main className="main-stack">
          {Date.now() < LAUNCH && (
            <section className="card-box">
              <div className="season-title">1.0 launches January 1</div>
              <div className="season-text">Everyone starts fresh. Beta cards and progress will be reset.</div>
            </section>
          )}

          {rank && (
            <section className="card-box rank-box">
              <img src={rank.art} alt="" />
              <div>
                <div className="rank-name">{rank.name}</div>
                <div className="rank-level">Mrgl Level {status.tcgLevel}</div>
              </div>
            </section>
          )}

          {/* Single-line WoW Links + Rescan */}
          <section className="card-box link-line">
            <span className={`link-badge ${status.savedVarsPath ? "ok" : "miss"}`}>
              <span className="chip-dot" />
              {status.savedVarsPath ? "Lua linked" : "Lua missing"}
            </span>
            <span className={`link-badge ${status.addonPath ? "ok" : "miss"}`}>
              <span className="chip-dot" />
              {status.addonPath ? "TCG folder linked" : "Folder missing"}
            </span>
            <button onClick={detectPaths} className="mini-btn">
              Rescan
            </button>
          </section>

          {/* Simple Last Synced Line */}
          <section className="card-box last-sync-box">
            <span className="sync-dot" data-state={status.state} />
            <span className="sync-text">{formatLastSynced(status.lastSyncedAt, tick)}</span>
          </section>

          {/* Core Toggles */}
          <section className="card-box toggle-list">
            <div className="toggle-row" onClick={() => togglePref("autoSyncOnReload")}>
              <span>Auto-sync on /reload</span>
              <div className={`switch ${status.autoSyncOnReload ? "on" : ""}`}>
                <div className="switch-knob" />
              </div>
            </div>
            <div className="toggle-row" onClick={() => togglePref("autoUpdateAddon")}>
              <span>Auto-update addon</span>
              <div className={`switch ${status.autoUpdateAddon ? "on" : ""}`}>
                <div className="switch-knob" />
              </div>
            </div>
          </section>

          {/* Redeem Promo Code */}
          <section className="card-box promo-box">
            <div className="card-label">Redeem Promo Code</div>
            <div className="promo-row">
              <input
                className="text-input promo-input"
                value={promoCode}
                onChange={(e) => setPromoCode(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !redeemingPromo) redeemPromo();
                }}
                placeholder={status.syncTokenSet ? "Enter code" : "Link & Sync first"}
                maxLength={64}
                disabled={redeemingPromo}
              />
              <button
                onClick={redeemPromo}
                disabled={redeemingPromo}
                className="mini-btn accent promo-btn"
              >
                {redeemingPromo ? "…" : "Redeem"}
              </button>
            </div>
            {promoMsg && (
              <div className={promoMsg.ok ? "promo-ok" : "err-text"}>{promoMsg.text}</div>
            )}
          </section>

          {status.trustStatus === "flagged" && (
            <div className="err-text" title={status.trustFlags?.join(", ")}>
              Online features paused: {status.trustFlags?.length ? status.trustFlags.join(", ") : "save flagged"}
            </div>
          )}

          {connError && <div className="err-text">{connError}</div>}
        </main>
      )}

      {/* Stacked Footer Buttons */}
      <footer className="footer-actions">
        <button onClick={syncNow} disabled={busy} className="btn-primary full">
          {busy ? "Syncing…" : status.syncTokenSet ? "Sync Now" : "Link & Sync"}
        </button>
        <button
          onClick={() => invoke("open_portal").catch((e) => setConnError(String(e)))}
          className="btn-secondary full"
        >
          Web Portal
        </button>
      </footer>
    </div>
  );
}
