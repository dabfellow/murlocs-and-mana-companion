use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PromoReward {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coins: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dust: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xp: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packs: Vec<(String, i64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleeve: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PromoClaim {
    pub id: String,
    pub reward: PromoReward,
    pub redeemed_at: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertifiedSlab {
    pub serial: i64,
    pub card_id: String,
    pub variant: String,
    pub company: String,
    pub grade: f64,
    pub sig: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchmakingQueueEntry {
    pub character: String,
    pub realm: String,
    pub class_name: String,
    pub format: String,
    pub rating: i64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrustStatus {
    pub status: String,
    #[serde(default)]
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionSyncPayload {
    pub version: i64,
    pub synced_at: String,
    pub pop_report: HashMap<String, PopCount>,
    pub wanted_matches: Vec<WantedMatch>,
    pub peddler: Vec<PeddlerEntry>,
    #[serde(default)]
    pub certified_slabs: HashMap<String, CertifiedSlab>,
    #[serde(default)]
    pub matchmaking_queue: Vec<MatchmakingQueueEntry>,
    #[serde(default)]
    pub promo_claims: Vec<PromoClaim>,
    #[serde(default)]
    pub trust: Option<TrustStatus>,
    #[serde(default)]
    pub market: Option<MarketPrices>,
}

/// Every sharing player's slab prices: percent of the usual price, by card. Cards at 100 are left out.
#[derive(Debug, Clone, Deserialize)]
pub struct MarketPrices {
    pub day: i64,
    pub players: i64,
    pub cards: HashMap<String, i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PopCount {
    pub count: i64,
    pub higher: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WantedMatch {
    pub card_id: String,
    pub seller: String,
    pub grade: Option<f64>,
    pub variant: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeddlerEntry {
    pub card_id: String,
    pub price: i64,
    pub variant: Option<String>,
}

fn candidate_wow_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for base in [
        r"C:\Program Files (x86)\World of Warcraft",
        r"C:\Program Files\World of Warcraft",
        r"D:\World of Warcraft",
        r"C:\Games\World of Warcraft",
    ] {
        let p = PathBuf::from(base);
        if p.exists() {
            roots.push(p.clone());
            for flavor in ["_forever_", "_classic_", "_classic_era_", "_retail_"] {
                let sub = p.join(flavor);
                if sub.exists() {
                    roots.push(sub);
                }
            }
        }
    }
    roots
}

pub fn detect_wow_paths() -> (Option<PathBuf>, Option<PathBuf>) {
    let mut saved_vars = None;
    let mut addon_dir = None;

    for root in candidate_wow_roots() {
        if addon_dir.is_none() {
            let candidate = root.join("Interface").join("AddOns").join("PackTCG");
            if candidate.join("PackTCG.toc").exists() {
                addon_dir = Some(candidate);
            }
        }
        if saved_vars.is_none() {
            let wtf_acc = root.join("WTF").join("Account");
            if let Ok(entries) = fs::read_dir(&wtf_acc) {
                for entry in entries.flatten() {
                    let sv = entry.path().join("SavedVariables").join("PackTCG.lua");
                    if sv.exists() {
                        saved_vars = Some(sv);
                        break;
                    }
                }
            }
        }
    }
    (saved_vars, addon_dir)
}

/// Who the player is, for "once per player" promo codes: a scramble of the WoW account folder's name
/// (WTF\Account\<name>\SavedVariables\PackTCG.lua). It stays the same after reinstalling the Companion or moving
/// to another computer. The "#1", "#2" of a Battle.net account's extra WoW licenses is dropped.
pub fn player_key(saved_vars: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    let folder = saved_vars.parent()?.parent()?.file_name()?.to_str()?;
    let account = folder.split('#').next()?.trim().to_uppercase();
    if account.is_empty() {
        return None;
    }
    Some(format!("{:x}", Sha256::digest(format!("MurlocsAndMana player:{account}").as_bytes())))
}

fn lua_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn format_promo_claims_lua(claims: &[PromoClaim]) -> String {
    let mut out = String::new();
    out.push_str("\tpromoClaims = {\n");
    for c in claims {
        out.push_str("\t\t{\n");
        out.push_str(&format!("\t\t\tid = \"{}\",\n", lua_escape(&c.id)));
        out.push_str(&format!("\t\t\tredeemedAt = \"{}\",\n", lua_escape(&c.redeemed_at)));
        out.push_str("\t\t\treward = {\n");
        if let Some(coins) = c.reward.coins {
            out.push_str(&format!("\t\t\t\tcoins = {},\n", coins));
        }
        if let Some(dust) = c.reward.dust {
            out.push_str(&format!("\t\t\t\tdust = {},\n", dust));
        }
        if let Some(xp) = c.reward.xp {
            out.push_str(&format!("\t\t\t\txp = {},\n", xp));
        }
        if !c.reward.packs.is_empty() {
            let items: Vec<String> = c
                .reward
                .packs
                .iter()
                .map(|(pack_id, count)| format!("{{ \"{}\", {} }}", lua_escape(pack_id), count))
                .collect();
            out.push_str(&format!("\t\t\t\tpacks = {{ {} }},\n", items.join(", ")));
        }
        if !c.reward.cards.is_empty() {
            let items: Vec<String> = c
                .reward
                .cards
                .iter()
                .map(|id| format!("\"{}\"", lua_escape(id)))
                .collect();
            out.push_str(&format!("\t\t\t\tcards = {{ {} }},\n", items.join(", ")));
        }
        if let Some(sleeve) = &c.reward.sleeve {
            out.push_str(&format!("\t\t\t\tsleeve = \"{}\",\n", lua_escape(sleeve)));
        }
        out.push_str("\t\t\t},\n");
        out.push_str("\t\t},\n");
    }
    out.push_str("\t},\n");
    out
}

fn find_matching_brace(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate().skip(open_idx) {
        if in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn upsert_promo_claims_in_lua(existing: &str, claims: &[PromoClaim]) -> String {
    let block = if claims.is_empty() {
        String::new()
    } else {
        format_promo_claims_lua(claims)
    };
    if let Some(start) = existing.find("\tpromoClaims = {") {
        if let Some(brace_rel) = existing[start..].find('{') {
            if let Some(close_idx) = find_matching_brace(existing, start + brace_rel) {
                let mut end = close_idx + 1;
                if existing[end..].starts_with(',') {
                    end += 1;
                }
                if existing[end..].starts_with('\n') {
                    end += 1;
                }
                let mut out = String::with_capacity(existing.len() + block.len());
                out.push_str(&existing[..start]);
                out.push_str(&block);
                out.push_str(&existing[end..]);
                return out;
            }
        }
    }
    if block.is_empty() {
        return existing.to_string();
    }
    if let Some(last_close) = existing.rfind('}') {
        let mut out = String::with_capacity(existing.len() + block.len());
        out.push_str(&existing[..last_close]);
        out.push_str(&block);
        out.push_str(&existing[last_close..]);
        return out;
    }
    format!(
        "-- Generated by the Murlocs & Mana Companion App. Do not edit by hand.\nlocal _, ns = ...\n\nns.CompanionSync = {{\n\tversion = 1,\n{block}}}\n"
    )
}

pub fn update_companion_sync_promo_claims(addon_dir: &Path, claims: &[PromoClaim]) -> Result<PathBuf, String> {
    let data_dir = addon_dir.join("Data");
    fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let out_path = data_dir.join("CompanionSync.lua");
    let existing = fs::read_to_string(&out_path).unwrap_or_else(|_| {
        "-- Generated by the Murlocs & Mana Companion App. Do not edit by hand.\nlocal _, ns = ...\n\nns.CompanionSync = {\n\tversion = 1,\n}\n".to_string()
    });
    let updated = upsert_promo_claims_in_lua(&existing, claims);
    fs::write(&out_path, updated).map_err(|e| e.to_string())?;
    Ok(out_path)
}

pub fn write_companion_sync_lua(addon_dir: &Path, payload: &CompanionSyncPayload) -> Result<PathBuf, String> {
    let data_dir = addon_dir.join("Data");
    fs::create_dir_all(&data_dir).map_err(|e| e.to_string())?;
    let out_path = data_dir.join("CompanionSync.lua");

    let mut out = String::new();
    out.push_str("-- Generated by the Murlocs & Mana Companion App. Do not edit by hand.\n");
    out.push_str("local _, ns = ...\n\n");
    out.push_str("ns.CompanionSync = {\n");
    out.push_str(&format!("\tversion = {},\n", payload.version));
    out.push_str(&format!("\tsyncedAt = \"{}\",\n", lua_escape(&payload.synced_at)));

    out.push_str("\tpopReport = {\n");
    let mut pop_keys: Vec<&String> = payload.pop_report.keys().collect();
    pop_keys.sort();
    for k in pop_keys {
        if let Some(v) = payload.pop_report.get(k) {
            out.push_str(&format!(
                "\t\t[\"{}\"] = {{ count = {}, higher = {} }},\n",
                lua_escape(k),
                v.count,
                v.higher
            ));
        }
    }
    out.push_str("\t},\n");

    out.push_str("\twantedMatches = {\n");
    for m in &payload.wanted_matches {
        let grade = m.grade.map(|g| g.to_string()).unwrap_or_else(|| "nil".into());
        let var = m
            .variant
            .as_deref()
            .map(|v| format!("\"{}\"", lua_escape(v)))
            .unwrap_or_else(|| "nil".into());
        out.push_str(&format!(
            "\t\t{{ cardId = \"{}\", seller = \"{}\", grade = {}, variant = {} }},\n",
            lua_escape(&m.card_id),
            lua_escape(&m.seller),
            grade,
            var
        ));
    }
    out.push_str("\t},\n");

    out.push_str("\tpeddler = {\n");
    for p in &payload.peddler {
        let var = p
            .variant
            .as_deref()
            .map(|v| format!("\"{}\"", lua_escape(v)))
            .unwrap_or_else(|| "nil".into());
        out.push_str(&format!(
            "\t\t{{ cardId = \"{}\", price = {}, variant = {} }},\n",
            lua_escape(&p.card_id),
            p.price,
            var
        ));
    }
    out.push_str("\t},\n");

    out.push_str("\tcertifiedSlabs = {\n");
    let mut cert_keys: Vec<&String> = payload.certified_slabs.keys().collect();
    cert_keys.sort();
    for k in cert_keys {
        if let Some(c) = payload.certified_slabs.get(k) {
            out.push_str(&format!(
                "\t\t[\"{}\"] = {{ serial = {}, cardId = \"{}\", variant = \"{}\", company = \"{}\", grade = {}, sig = \"{}\" }},\n",
                lua_escape(k),
                c.serial,
                lua_escape(&c.card_id),
                lua_escape(&c.variant),
                lua_escape(&c.company),
                c.grade,
                lua_escape(&c.sig)
            ));
        }
    }
    out.push_str("\t},\n");

    out.push_str("\tmatchmakingQueue = {\n");
    for q in &payload.matchmaking_queue {
        let note = q
            .note
            .as_deref()
            .map(|n| format!("\"{}\"", lua_escape(n)))
            .unwrap_or_else(|| "nil".into());
        out.push_str(&format!(
            "\t\t{{ character = \"{}\", realm = \"{}\", className = \"{}\", format = \"{}\", rating = {}, note = {} }},\n",
            lua_escape(&q.character),
            lua_escape(&q.realm),
            lua_escape(&q.class_name),
            lua_escape(&q.format),
            q.rating,
            note
        ));
    }
    out.push_str("\t},\n");

    if !payload.promo_claims.is_empty() {
        out.push_str(&format_promo_claims_lua(&payload.promo_claims));
    }

    if let Some(m) = &payload.market {
        out.push_str(&format!("\tmarket = {{\n\t\tday = {},\n\t\tplayers = {},\n\t\tcards = {{\n", m.day, m.players));
        let mut cards: Vec<(&String, &i64)> = m.cards.iter().collect();
        cards.sort();
        for (id, percent) in cards {
            out.push_str(&format!("\t\t\t[\"{}\"] = {},\n", lua_escape(id), percent));
        }
        out.push_str("\t\t},\n\t},\n");
    }
    out.push_str("}\n");

    fs::write(&out_path, out).map_err(|e| e.to_string())?;
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_grades_reach_the_addon_file() {
        let dir = std::env::temp_dir().join("packtcg_half_grade_test");
        fs::create_dir_all(&dir).unwrap();
        let payload: CompanionSyncPayload = serde_json::from_str(
            r#"{"version":1,"syncedAt":"now","popReport":{"ELW-001:plain:gilded:9.5":{"count":2,"higher":1}},
            "wantedMatches":[{"cardId":"ELW-001","seller":"A","grade":9.5},{"cardId":"ELW-002","seller":"B","grade":10}],"peddler":[]}"#,
        )
        .unwrap();
        let out = fs::read_to_string(write_companion_sync_lua(&dir, &payload).unwrap()).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(out.contains("grade = 9.5,"), "{out}");
        assert!(out.contains("grade = 10,"), "{out}");
        assert!(out.contains("ELW-001:plain:gilded:9.5"), "{out}");
    }

    #[test]
    fn market_prices_reach_the_addon_file() {
        let dir = std::env::temp_dir().join("packtcg_market_test");
        fs::create_dir_all(&dir).unwrap();
        let payload: CompanionSyncPayload = serde_json::from_str(
            r#"{"version":1,"syncedAt":"now","popReport":{},"wantedMatches":[],"peddler":[],
            "market":{"day":20833,"players":12,"cards":{"ELW-002":120,"ELW-001":85}}}"#,
        )
        .unwrap();
        let out = fs::read_to_string(write_companion_sync_lua(&dir, &payload).unwrap()).unwrap();
        let _ = fs::remove_dir_all(&dir);
        assert!(
            out.contains("\tmarket = {\n\t\tday = 20833,\n\t\tplayers = 12,\n\t\tcards = {\n\t\t\t[\"ELW-001\"] = 85,\n\t\t\t[\"ELW-002\"] = 120,\n\t\t},\n\t},\n}\n"),
            "{out}"
        );
    }

    #[test]
    fn lua_escape_strips_control_chars_and_escapes_quotes() {
        assert_eq!(
            lua_escape("ab\\c\"d\ne\rf\0g\th"),
            "ab\\\\c\\\"defgh"
        );
    }

    #[test]
    fn player_key_follows_the_wow_account() {
        let key = |account: &str| player_key(&Path::new("WTF").join("Account").join(account).join("SavedVariables").join("PackTCG.lua"));
        assert_eq!(key("12345678#1"), key("12345678#2"));
        assert_ne!(key("12345678#1"), key("12345679#1"));
        assert_eq!(key("12345678#1").unwrap().len(), 64);
        assert_eq!(player_key(Path::new("PackTCG.lua")), None);
    }

    #[test]
    fn promo_claims_write_and_splice_without_losing_market() {
        let dir = std::env::temp_dir().join("packtcg_promo_claims_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let claim = PromoClaim {
            id: "claim-123".into(),
            redeemed_at: "2026-12-27T16:15:00.000Z".into(),
            reward: PromoReward {
                coins: Some(500),
                dust: Some(25),
                xp: Some(300),
                packs: vec![("wildcard:rare".into(), 12), ("ticket".into(), 1)],
                cards: vec!["ELW-001".into(), "MC-001:golden".into()],
                sleeve: Some("ach:beta".into()),
            },
        };
        let base: CompanionSyncPayload = serde_json::from_str(
            r#"{"version":1,"syncedAt":"now","popReport":{},"wantedMatches":[],"peddler":[],
            "market":{"day":20833,"players":2,"cards":{"ELW-001":90}}}"#,
        )
        .unwrap();
        write_companion_sync_lua(&dir, &base).unwrap();
        let updated = fs::read_to_string(update_companion_sync_promo_claims(&dir, &[claim.clone()]).unwrap()).unwrap();
        assert!(updated.contains("id = \"claim-123\","), "{updated}");
        assert!(updated.contains("coins = 500,"), "{updated}");
        assert!(updated.contains("packs = { { \"wildcard:rare\", 12 }, { \"ticket\", 1 } },"), "{updated}");
        assert!(updated.contains("xp = 300,"), "{updated}");
        assert!(updated.contains("cards = { \"ELW-001\", \"MC-001:golden\" },"), "{updated}");
        assert!(updated.contains("sleeve = \"ach:beta\","), "{updated}");
        assert!(updated.contains("[\"ELW-001\"] = 90,"), "{updated}");
        let replaced = upsert_promo_claims_in_lua(&updated, &[]);
        assert!(!replaced.contains("promoClaims"), "{replaced}");
        assert!(replaced.contains("[\"ELW-001\"] = 90,"), "{replaced}");
        let _ = fs::remove_dir_all(&dir);
    }
}
