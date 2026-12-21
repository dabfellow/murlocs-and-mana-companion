use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

/// Compute a deterministic SHA-256 fingerprint over all `.lua` files in `addon_dir`,
/// excluding `Data/CompanionSync.lua` (which the companion itself rewrites).
pub fn compute_addon_lua_hash(addon_dir: &Path) -> Option<(String, usize)> {
    fn collect_lua(dir: &Path, root: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_lua(&path, root, out);
            } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("lua")) {
                let Ok(rel) = path.strip_prefix(root) else { continue };
                let norm = rel.to_string_lossy().replace('\\', "/");
                if norm.eq_ignore_ascii_case("Data/CompanionSync.lua") {
                    continue;
                }
                out.push((norm, path));
            }
        }
    }

    if !addon_dir.exists() {
        return None;
    }
    let mut files = Vec::new();
    collect_lua(addon_dir, addon_dir, &mut files);
    if files.is_empty() {
        return None;
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    for (norm, path) in &files {
        let Ok(bytes) = fs::read(path) else { continue };
        hasher.update(norm.as_bytes());
        hasher.update(b"\0");
        // Normalize CRLF -> LF so Windows/Unix line endings produce the same hash.
        for chunk in bytes.split(|&b| b == b'\r') {
            hasher.update(chunk);
        }
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let hex = digest.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Some((hex, files.len()))
}

/// Compare dotted version strings (e.g. "0.4.1" vs "0.4.2" or "v0.4.2").
pub fn is_newer_version(installed: &str, candidate: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim()
            .trim_start_matches(['v', 'V'])
            .split(['.', '-', '+'])
            .take_while(|part| part.chars().all(|c| c.is_ascii_digit()))
            .filter_map(|part| part.parse::<u64>().ok())
            .collect()
    };
    let a = parse(installed);
    let b = parse(candidate);
    if a.is_empty() || b.is_empty() {
        return installed.trim() != candidate.trim();
    }
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let av = *a.get(i).unwrap_or(&0);
        let bv = *b.get(i).unwrap_or(&0);
        if bv != av {
            return bv > av;
        }
    }
    false
}

/// Resolve a potentially relative download URL against the portal base URL.
pub fn resolve_download_url(portal_url: &str, download_url: &str) -> String {
    let trimmed = download_url.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if trimmed.starts_with('/') {
        format!("{}{}", portal_url.trim_end_matches('/'), trimmed)
    } else {
        format!("{}/{}", portal_url.trim_end_matches('/'), trimmed)
    }
}

/// Extract a PackTCG addon zip safely into `addon_dir`, preserving `Data/CompanionSync.lua`.
pub fn install_addon_zip_bytes(bytes: &[u8], addon_dir: &Path) -> Result<Option<String>, String> {
    let cursor = io::Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor).map_err(|e| format!("Invalid zip archive: {e}"))?;

    // Check whether entries are nested under "PackTCG/" or live at the archive root.
    let mut has_prefixed_toc = false;
    let mut has_root_toc = false;
    for i in 0..archive.len() {
        let file = archive.by_index(i).map_err(|e| format!("Zip entry error: {e}"))?;
        let Some(rel) = file.enclosed_name() else {
            return Err("Zip contains unsafe path traversal entry.".into());
        };
        let norm = rel.to_string_lossy().replace('\\', "/");
        if norm.eq_ignore_ascii_case("PackTCG/PackTCG.toc") {
            has_prefixed_toc = true;
            break;
        }
        if norm.eq_ignore_ascii_case("PackTCG.toc") {
            has_root_toc = true;
        }
    }
    if !has_prefixed_toc && !has_root_toc {
        return Err("Addon zip does not contain PackTCG.toc.".into());
    }

    // Preserve existing CompanionSync.lua so synced pop report / wanted matches survive the update.
    let sync_lua_rel = Path::new("Data").join("CompanionSync.lua");
    let preserved_sync = fs::read(addon_dir.join(&sync_lua_rel)).ok();

    let parent = addon_dir
        .parent()
        .ok_or_else(|| "Addon directory has no parent folder.".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create AddOns folder: {e}"))?;

    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let staging: PathBuf = parent.join(format!(".PackTCG.staging.{stamp}"));
    let backup: PathBuf = parent.join(format!(".PackTCG.backup.{stamp}"));

    if staging.exists() {
        let _ = fs::remove_dir_all(&staging);
    }
    fs::create_dir_all(&staging).map_err(|e| format!("Failed to create staging dir: {e}"))?;

    let extract_result = (|| -> Result<(), String> {
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(|e| format!("Zip entry error: {e}"))?;
            let Some(enclosed) = file.enclosed_name() else {
                return Err("Zip contains unsafe path traversal entry.".into());
            };
            let rel_path = if has_prefixed_toc {
                let mut comps = enclosed.components();
                match comps.next() {
                    Some(c) if c.as_os_str().eq_ignore_ascii_case("PackTCG") => comps.as_path().to_path_buf(),
                    _ => continue,
                }
            } else {
                enclosed.to_path_buf()
            };
            if rel_path.as_os_str().is_empty() {
                continue;
            }
            let out_path = staging.join(&rel_path);
            if file.is_dir() {
                fs::create_dir_all(&out_path).map_err(|e| format!("mkdir failed: {e}"))?;
            } else {
                if let Some(p) = out_path.parent() {
                    fs::create_dir_all(p).map_err(|e| format!("mkdir failed: {e}"))?;
                }
                let mut buf = Vec::new();
                file.read_to_end(&mut buf).map_err(|e| format!("Zip read failed: {e}"))?;
                fs::write(&out_path, &buf).map_err(|e| format!("Write failed: {e}"))?;
            }
        }
        Ok(())
    })();

    if let Err(e) = extract_result {
        let _ = fs::remove_dir_all(&staging);
        return Err(e);
    }

    if let Some(sync_bytes) = preserved_sync {
        let target_sync = staging.join(&sync_lua_rel);
        if let Some(p) = target_sync.parent() {
            let _ = fs::create_dir_all(p);
        }
        let _ = fs::write(&target_sync, sync_bytes);
    }

    // Swap staging into place with a backup so a failed rename doesn't wipe the user's addon.
    if addon_dir.exists() {
        fs::rename(addon_dir, &backup).map_err(|e| {
            let _ = fs::remove_dir_all(&staging);
            format!("Failed to back up existing addon folder (is WoW locking files?): {e}")
        })?;
    }
    if let Err(e) = fs::rename(&staging, addon_dir) {
        if backup.exists() {
            let _ = fs::rename(&backup, addon_dir);
        }
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("Failed to move updated addon into place: {e}"));
    }
    if backup.exists() {
        let _ = fs::remove_dir_all(&backup);
    }

    Ok(crate::read_toc_version(addon_dir))
}

pub async fn download_and_install_addon(
    client: &reqwest::Client,
    portal_url: &str,
    addon_dir: &Path,
    download_url: &str,
) -> Result<Option<String>, String> {
    let url = resolve_download_url(portal_url, download_url);
    let resp = client.get(&url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("Download failed (HTTP {})", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    install_addon_zip_bytes(&bytes, addon_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn compares_versions_properly() {
        assert!(is_newer_version("0.4.1", "0.4.2"));
        assert!(is_newer_version("0.4.1", "v0.5.0"));
        assert!(is_newer_version("0.4.9", "0.4.10"));
        assert!(!is_newer_version("0.4.2", "0.4.2"));
        assert!(!is_newer_version("0.4.2", "0.4.1"));
    }

    #[test]
    fn resolves_relative_and_absolute_urls() {
        assert_eq!(
            resolve_download_url("http://localhost:3000/", "/api/addon/download"),
            "http://localhost:3000/api/addon/download"
        );
        assert_eq!(
            resolve_download_url("http://localhost:3000", "https://example.com/addon.zip"),
            "https://example.com/addon.zip"
        );
    }

    #[test]
    fn installs_prefixed_zip_and_preserves_companion_sync() {
        let root = std::env::temp_dir().join("packtcg_addon_update_test");
        let _ = fs::remove_dir_all(&root);
        let addon_dir = root.join("PackTCG");
        fs::create_dir_all(addon_dir.join("Data")).unwrap();
        fs::write(addon_dir.join("PackTCG.toc"), "## Version: 0.4.1\n").unwrap();
        fs::write(addon_dir.join("Data").join("CompanionSync.lua"), "-- keep me\n").unwrap();

        let mut zip_buf = Vec::new();
        {
            let mut writer = zip::ZipWriter::new(io::Cursor::new(&mut zip_buf));
            let opts = SimpleFileOptions::default();
            writer.start_file("PackTCG/PackTCG.toc", opts).unwrap();
            writer.write_all(b"## Version: 0.4.2\n").unwrap();
            writer.start_file("PackTCG/Core/Main.lua", opts).unwrap();
            writer.write_all(b"print('updated')\n").unwrap();
            writer.finish().unwrap();
        }

        let new_ver = install_addon_zip_bytes(&zip_buf, &addon_dir).unwrap();
        assert_eq!(new_ver.as_deref(), Some("0.4.2"));
        assert!(addon_dir.join("Core").join("Main.lua").exists());
        let kept = fs::read_to_string(addon_dir.join("Data").join("CompanionSync.lua")).unwrap();
        assert_eq!(kept, "-- keep me\n");
        let _ = fs::remove_dir_all(&root);
    }
}
