use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecialCopy {
    pub id: i64,
    pub card: String,
    pub variant: Option<String>,
    pub grade: Option<f64>,
    pub company: Option<String>,
    pub raw_grade: Option<f64>,
    pub serial: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BattleRecord {
    pub wins: i64,
    pub losses: i64,
    pub draws: i64,
}

/// This player's own slab sales ("s") and trades ("t") of one card on one day: card, kind, day since 1970, how many.
pub type MarketEvent = (String, String, i64, i64);
/// Newest days first when there are more, so a big seller cannot push the upload over the site's size limit.
const MAX_MARKET_EVENTS: usize = 400;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedSavedVars {
    pub tcg_level: i64,
    pub tcg_xp: i64,
    pub coins: i64,
    pub dust: i64,
    pub record: BattleRecord,
    pub achievements_count: usize,
    pub achievements_done: HashMap<String, i64>,
    pub plain_counts: HashMap<String, i64>,
    pub special_copies: Vec<SpecialCopy>,
    pub wanted: Vec<String>,
    pub claimed_promo_ids: Vec<String>,
    pub market: Vec<MarketEvent>,
    /// "live" once 1.0 has started this save afresh; missing on a beta collection.
    pub season: Option<String>,
    pub seal: Option<String>,
    pub save_tampered: bool,
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            src: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws_and_comments(&mut self) {
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b.is_ascii_whitespace() {
                self.pos += 1;
            } else if b == b'-' && self.pos + 1 < self.src.len() && self.src[self.pos + 1] == b'-' {
                self.pos += 2;
                while self.pos < self.src.len() && self.src[self.pos] != b'\n' {
                    self.pos += 1;
                }
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws_and_comments();
        self.src.get(self.pos).copied()
    }

    fn consume(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.skip_ws_and_comments();
        if self.pos >= self.src.len() || (self.src[self.pos] != b'"' && self.src[self.pos] != b'\'') {
            return Err("expected string".into());
        }
        let quote = self.src[self.pos];
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            self.pos += 1;
            if b == quote {
                return Ok(out);
            }
            if b == b'\\' && self.pos < self.src.len() {
                let esc = self.src[self.pos];
                self.pos += 1;
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'\'' => out.push('\''),
                    other => out.push(other as char),
                }
            } else {
                out.push(b as char);
            }
        }
        Err("unterminated string".into())
    }

    fn parse_ident(&mut self) -> Result<String, String> {
        self.skip_ws_and_comments();
        let start = self.pos;
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b.is_ascii_alphanumeric() || b == b'_' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err("expected identifier".into());
        }
        Ok(String::from_utf8_lossy(&self.src[start..self.pos]).to_string())
    }

    fn parse_number(&mut self) -> Result<Value, String> {
        self.skip_ws_and_comments();
        let start = self.pos;
        if self.pos < self.src.len() && self.src[self.pos] == b'-' {
            self.pos += 1;
        }
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b.is_ascii_digit() || b == b'.' || b == b'e' || b == b'E' || b == b'+' || b == b'-' {
                if (b == b'+' || b == b'-') && self.pos > start && self.src[self.pos - 1] != b'e' && self.src[self.pos - 1] != b'E' {
                    break;
                }
                self.pos += 1;
            } else {
                break;
            }
        }
        let s = std::str::from_utf8(&self.src[start..self.pos]).map_err(|_| "utf8")?;
        if let Ok(i) = s.parse::<i64>() {
            Ok(Value::Number(i.into()))
        } else if let Ok(f) = s.parse::<f64>() {
            serde_json::Number::from_f64(f)
                .map(Value::Number)
                .ok_or_else(|| "invalid float".to_string())
        } else {
            Err(format!("invalid number: {s}"))
        }
    }

    fn parse_value(&mut self) -> Result<Value, String> {
        match self.peek() {
            Some(b'{') => self.parse_table(),
            Some(b'"') | Some(b'\'') => Ok(Value::String(self.parse_string()?)),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(_) => {
                let id = self.parse_ident()?;
                match id.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    "nil" => Ok(Value::Null),
                    other => Err(format!("unexpected identifier: {other}")),
                }
            }
            None => Err("unexpected EOF".into()),
        }
    }

    fn parse_table(&mut self) -> Result<Value, String> {
        if !self.consume(b'{') {
            return Err("expected '{'".into());
        }
        let mut map = Map::new();
        let mut arr_idx: i64 = 1;

        loop {
            match self.peek() {
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b',') | Some(b';') => {
                    self.pos += 1;
                }
                Some(b'[') => {
                    self.pos += 1;
                    let key_val = self.parse_value()?;
                    if !self.consume(b']') || !self.consume(b'=') {
                        return Err("expected ']=' in table".into());
                    }
                    let val = self.parse_value()?;
                    let key = match key_val {
                        Value::String(s) => s,
                        Value::Number(n) => n.to_string(),
                        other => other.to_string(),
                    };
                    map.insert(key, val);
                }
                Some(_) => {
                    // Either `ident = val` or positional element `val`
                    let save = self.pos;
                    if let Ok(ident) = self.parse_ident() {
                        if self.consume(b'=') {
                            let val = self.parse_value()?;
                            map.insert(ident, val);
                            continue;
                        }
                    }
                    self.pos = save;
                    let val = self.parse_value()?;
                    map.insert(arr_idx.to_string(), val);
                    arr_idx += 1;
                }
                None => return Err("unclosed table".into()),
            }
        }
        Ok(Value::Object(map))
    }
}

pub fn parse_pack_tcg_db(contents: &str) -> Result<ParsedSavedVars, String> {
    let idx = contents
        .find("PackTCGDB")
        .ok_or_else(|| "PackTCGDB assignment not found".to_string())?;
    let after = &contents[idx + "PackTCGDB".len()..];
    let eq = after.find('=').ok_or_else(|| "PackTCGDB '=' not found".to_string())?;
    let mut parser = Parser::new(&after[eq + 1..]);
    let root = parser.parse_table()?;
    let obj = root.as_object().ok_or_else(|| "PackTCGDB is not a table".to_string())?;

    let get_i64 = |m: &Map<String, Value>, k: &str, default: i64| -> i64 {
        m.get(k).and_then(|v| v.as_i64()).unwrap_or(default)
    };

    let tcg_level = get_i64(obj, "tcgLevel", 1);
    let tcg_xp = get_i64(obj, "tcgXp", 0);
    let coins = get_i64(obj, "coins", 0);
    let dust = get_i64(obj, "dust", 0);
    let season = obj.get("season").and_then(|v| v.as_str()).map(|s| s.to_string());
    let seal = obj.get("_seal").and_then(|v| v.as_str()).map(|s| s.to_string());
    let save_tampered = obj.get("_tampered").and_then(|v| v.as_bool()).unwrap_or(false);

    let mut record = BattleRecord::default();
    if let Some(rec) = obj.get("record").and_then(|v| v.as_object()) {
        record.wins = get_i64(rec, "wins", 0);
        record.losses = get_i64(rec, "losses", 0);
        record.draws = get_i64(rec, "draws", 0);
    }

    // Every earned achievement and when, so the website can show the badges
    let mut achievements_done = HashMap::new();
    if let Some(done) = obj
        .get("achievements")
        .and_then(|v| v.get("done"))
        .and_then(|v| v.as_object())
    {
        for (id, at) in done {
            achievements_done.insert(id.clone(), at.as_i64().unwrap_or(0));
        }
    }

    // Older saves lack the profile total. Count earned IDs, never stats or claims.
    let achievements_count = obj
        .get("achievementsCount")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n <= achievements_done.len())
        .unwrap_or(achievements_done.len());

    let mut plain_counts = HashMap::new();
    let mut special_copies = Vec::new();
    if let Some(col) = obj.get("collection").and_then(|v| v.as_object()) {
        if let Some(plain) = col.get("plain").and_then(|v| v.as_object()) {
            for (k, v) in plain {
                if let Some(n) = v.as_i64() {
                    if n > 0 {
                        plain_counts.insert(k.clone(), n);
                    }
                }
            }
        }
        if let Some(special) = col.get("special").and_then(|v| v.as_object()) {
            for (k, v) in special {
                let id = k.parse::<i64>().unwrap_or(0);
                if let Some(copy) = v.as_object() {
                    if let Some(card) = copy.get("card").and_then(|c| c.as_str()) {
                        special_copies.push(SpecialCopy {
                            id,
                            card: card.to_string(),
                            variant: copy.get("variant").and_then(|x| x.as_str()).map(|s| s.to_string()),
                            grade: copy.get("grade").and_then(|x| x.as_f64()),
                            company: copy.get("company").and_then(|x| x.as_str()).map(|s| s.to_string()),
                            raw_grade: copy.get("rawGrade").and_then(|x| x.as_f64()),
                            serial: copy.get("serial").and_then(|x| x.as_i64()),
                        });
                    }
                }
            }
        }
    }

    let mut wanted = Vec::new();
    if let Some(w) = obj.get("wanted").and_then(|v| v.as_object()) {
        for (k, v) in w {
            if v.as_bool() == Some(true) {
                wanted.push(k.clone());
            }
        }
        wanted.sort();
    }

    let mut claimed_promo_ids = Vec::new();
    if let Some(claimed) = obj
        .get("promo")
        .and_then(|v| v.get("claimed"))
        .and_then(|v| v.as_object())
    {
        for (k, v) in claimed {
            if !v.is_null() && v.as_bool() != Some(false) {
                claimed_promo_ids.push(k.clone());
            }
        }
        claimed_promo_ids.sort();
        claimed_promo_ids.truncate(500);
    }

    // The addon marks what other players did with h = true; they report those themselves
    let mut by_day: HashMap<(String, String, i64), i64> = HashMap::new();
    if let Some(log) = obj.get("market").and_then(|v| v.get("log")).and_then(|v| v.as_object()) {
        for e in log.values() {
            if e.get("h").and_then(|h| h.as_bool()) == Some(true) {
                continue;
            }
            if let (Some(card), Some(kind), Some(at)) = (
                e.get("c").and_then(|v| v.as_str()),
                e.get("k").and_then(|v| v.as_str()),
                e.get("t").and_then(|v| v.as_f64()),
            ) {
                let day = (at / 86400.0).floor() as i64;
                *by_day.entry((card.to_string(), kind.to_string(), day)).or_insert(0) += 1;
            }
        }
    }
    let mut market: Vec<MarketEvent> = by_day.into_iter().map(|((c, k, d), n)| (c, k, d, n)).collect();
    market.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.cmp(b)));
    market.truncate(MAX_MARKET_EVENTS);

    Ok(ParsedSavedVars {
        tcg_level,
        tcg_xp,
        coins,
        dust,
        record,
        achievements_count,
        achievements_done,
        plain_counts,
        special_copies,
        wanted,
        claimed_promo_ids,
        market,
        season,
        seal,
        save_tampered,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_earned_achievements_and_respects_retired_ids() {
        for (fields, expected) in [
            (r#"["coins"] = 12"#, 0),
            (r#"["achievements"] = { ["stats"] = {}, ["claimed"] = {}, ["done"] = {} }"#, 0),
            (r#"["achievements"] = { ["done"] = { ["a"] = 1, ["b"] = 2 } }"#, 2),
            (r#"["achievementsCount"] = 0, ["achievements"] = { ["done"] = { ["old"] = 1 } }"#, 0),
        ] {
            let saved = format!("PackTCGDB = {{ {fields} }}");
            assert_eq!(parse_pack_tcg_db(&saved).unwrap().achievements_count, expected);
        }
    }

    #[test]
    fn parses_sample_pack_tcg_db() {
        let sample = r#"
PackTCGDB = {
  ["coins"] = 750,
  ["dust"] = 120,
  ["tcgLevel"] = 18,
  ["tcgXp"] = 4500,
  ["_seal"] = "v1:deadbeef",
  ["record"] = { ["wins"] = 9, ["losses"] = 3, ["draws"] = 1 },
  ["achievements"] = { ["done"] = { ["black_star"] = 1766000000 }, ["stats"] = { ["packs"] = 3 } },
  ["wanted"] = { ["SECRET-01"] = true, ["MC-045"] = true },
  ["promo"] = { ["claimed"] = { ["claim-b"] = 1798900002, ["claim-a"] = 1798900001 } },
  ["market"] = {
    ["log"] = {
      { ["c"] = "ELW-001", ["t"] = 1800000000, ["k"] = "s" }, -- [1]
      { ["c"] = "ELW-001", ["t"] = 1800000060, ["k"] = "s" }, -- [2]
      { ["c"] = "ELW-001", ["t"] = 1800000060, ["k"] = "s", ["h"] = true }, -- [3]
      { ["c"] = "MC-045", ["t"] = 1800090000, ["k"] = "t" }, -- [4]
    },
    ["world"] = { [20833] = { ["ELW-001"] = 90 } },
    ["seq"] = 3,
  },
  ["collection"] = {
    ["plain"] = { ["ELW-001"] = 2 },
    ["special"] = {
      [42] = { ["card"] = "ONY-028", ["variant"] = "fullart", ["grade"] = 10, ["company"] = "alliance" },
      [43] = { ["card"] = "ELW-001", ["grade"] = 9.5, ["company"] = "gilded" },
    },
  },
}
"#;
        let parsed = parse_pack_tcg_db(sample).expect("parse ok");
        assert_eq!(parsed.coins, 750);
        assert_eq!(parsed.tcg_level, 18);
        assert_eq!(parsed.season, None);
        let live = sample.replacen("PackTCGDB = {", "PackTCGDB = {\n  [\"season\"] = \"live\",", 1);
        assert_eq!(parse_pack_tcg_db(&live).unwrap().season.as_deref(), Some("live"));
        assert_eq!(parsed.record.wins, 9);
        assert_eq!(parsed.achievements_done.len(), 1);
        assert_eq!(parsed.achievements_count, 1);
        assert_eq!(parsed.achievements_done.get("black_star"), Some(&1766000000));
        assert_eq!(parsed.plain_counts.get("ELW-001"), Some(&2));
        assert_eq!(parsed.special_copies.len(), 2);
        let grade_of = |id| parsed.special_copies.iter().find(|c| c.id == id).and_then(|c| c.grade);
        assert_eq!(grade_of(42), Some(10.0));
        assert_eq!(grade_of(43), Some(9.5));
        assert_eq!(parsed.wanted, vec!["MC-045", "SECRET-01"]);
        assert_eq!(parsed.claimed_promo_ids, vec!["claim-a", "claim-b"]);
        assert_eq!(
            parsed.market,
            vec![("MC-045".into(), "t".into(), 20834, 1), ("ELW-001".into(), "s".into(), 20833, 2)]
        );
    }
}
