use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use url::Url;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const GITHUB_OWNER: &str = "J7pultra";
pub const GITHUB_REPO: &str = "SonoraMusic";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub available: bool,
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub release_notes: String,
    pub download_url: String,
    pub asset_name: String,
    pub sha256_url: String,
    pub expected_sha256: String,
    pub asset_size: u64,
    pub release_url: String,
    pub published_at: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgressPayload {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub percent: f64,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    body: Option<String>,
    html_url: Option<String>,
    published_at: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

pub fn latest_release_api_url() -> String {
    format!("https://api.github.com/repos/{GITHUB_OWNER}/{GITHUB_REPO}/releases/latest")
}

pub fn is_allowed_github_download_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    if !parsed.scheme().eq_ignore_ascii_case("https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    ALLOWED_DOWNLOAD_HOSTS.contains(&lower.as_str())
}

fn normalize_version(v: &str) -> String {
    v.trim()
        .trim_start_matches('v')
        .trim_start_matches('V')
        .to_string()
}

fn parse_semver(v: &str) -> Result<([u32; 3], String), String> {
    let mut clean = normalize_version(v);
    if clean.is_empty() {
        return Err("empty version".to_string());
    }
    if let Some(idx) = clean.find('+') {
        clean.truncate(idx);
    }
    let pre = if let Some(idx) = clean.find('-') {
        let p = clean[idx + 1..].to_string();
        clean.truncate(idx);
        p
    } else {
        String::new()
    };

    let segs: Vec<&str> = clean.split('.').collect();
    if segs.is_empty() || segs.len() > 3 {
        return Err(format!("invalid semver: {v}"));
    }
    let mut nums = [0u32; 3];
    for (i, seg) in segs.iter().enumerate() {
        nums[i] = seg
            .parse::<u32>()
            .map_err(|_| format!("non-numeric semver segment: {seg}"))?;
    }
    Ok((nums, pre))
}

pub fn compare_semver(a: &str, b: &str) -> Result<i32, String> {
    let (pa, pre_a) = parse_semver(a)?;
    let (pb, pre_b) = parse_semver(b)?;
    for i in 0..3 {
        if pa[i] > pb[i] {
            return Ok(1);
        }
        if pa[i] < pb[i] {
            return Ok(-1);
        }
    }
    if pre_a.is_empty() && !pre_b.is_empty() {
        return Ok(1);
    }
    if !pre_a.is_empty() && pre_b.is_empty() {
        return Ok(-1);
    }
    if pre_a > pre_b {
        return Ok(1);
    }
    if pre_a < pre_b {
        return Ok(-1);
    }
    Ok(0)
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    compare_semver(latest, current).is_ok_and(|c| c > 0)
}

pub fn parse_sha256_sums(content: &str, asset_name: &str) -> Option<String> {
    let target = Path::new(asset_name.trim())
        .file_name()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(file_raw) = parts.last() else {
            continue;
        };
        let file_clean = file_raw.trim_start_matches('*');
        let file_base = Path::new(file_clean)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let hash = hash_raw.to_ascii_lowercase();
        if file_base == target && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash);
        }
    }
    None
}

fn build_github_client(timeout: Duration) -> Result<Client, String> {
    Client::builder()
        .user_agent(format!("Sonora-AutoUpdater/{CURRENT_VERSION}"))
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() >= 10 {
                return attempt.error("Demasiadas redirecciones HTTP");
            }
            if !is_allowed_github_download_url(attempt.url().as_str()) {
                return attempt.error("Redirección bloqueada fuera de GitHub");
            }
            attempt.follow()
        }))
        .build()
        .map_err(|e| format!("Error creando cliente HTTP: {e}"))
}

pub async fn check_for_updates() -> Result<UpdateInfo, String> {
    let client = Client::builder()
        .user_agent(format!("Sonora-AutoUpdater/{CURRENT_VERSION}"))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("Error creando cliente HTTP: {e}"))?;

    let mut info = UpdateInfo {
        available: false,
        current_version: normalize_version(CURRENT_VERSION),
        latest_version: String::new(),
        tag_name: String::new(),
        release_notes: String::new(),
        download_url: String::new(),
        asset_name: String::new(),
        sha256_url: String::new(),
        expected_sha256: String::new(),
        asset_size: 0,
        release_url: String::new(),
        published_at: String::new(),
    };

    let resp = client
        .get(latest_release_api_url())
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Error consultando GitHub Releases: {e}"))?;

    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(info);
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub Releases respondió HTTP {}", resp.status()));
    }

    let release: GithubRelease = resp
        .json()
        .await
        .map_err(|e| format!("Respuesta de release inválida: {e}"))?;

    if release.draft || release.prerelease || release.tag_name.trim().is_empty() {
        return Ok(info);
    }

    info.tag_name = release.tag_name.trim().to_string();
    info.latest_version = normalize_version(&info.tag_name);
    info.release_notes = release.body.unwrap_or_default().trim().to_string();
    info.release_url = release.html_url.unwrap_or_default().trim().to_string();
    info.published_at = release.published_at.unwrap_or_default().trim().to_string();

    // Prefer NSIS .exe setup, fallback to .msi
    let mut exe_asset: Option<&GithubAsset> = None;
    let mut msi_asset: Option<&GithubAsset> = None;
    for asset in &release.assets {
        let lower = asset.name.trim().to_ascii_lowercase();
        if lower.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME) {
            info.sha256_url = asset.browser_download_url.trim().to_string();
        } else if lower.ends_with(".exe") {
            exe_asset = Some(asset);
        } else if lower.ends_with(".msi") {
            msi_asset = Some(asset);
        }
    }

    let chosen = exe_asset.or(msi_asset);
    let Some(asset) = chosen else {
        return Ok(info);
    };

    info.asset_name = asset.name.trim().to_string();
    info.download_url = asset.browser_download_url.trim().to_string();
    info.asset_size = asset.size;

    if !is_allowed_github_download_url(&info.download_url) {
        return Err(format!(
            "URL de descarga fuera de dominio GitHub permitido: {}",
            info.download_url
        ));
    }

    if !is_newer_version(&info.tag_name, CURRENT_VERSION) {
        return Ok(info);
    }

    if !info.sha256_url.is_empty() {
        if !is_allowed_github_download_url(&info.sha256_url) {
            return Err("URL de SHA256SUMS fuera de dominio GitHub permitido".to_string());
        }
        let sums_client = build_github_client(Duration::from_secs(20))?;
        if let Ok(sums_resp) = sums_client.get(&info.sha256_url).send().await {
            if sums_resp.status().is_success() {
                if let Ok(sums_text) = sums_resp.text().await {
                    if let Some(hash) = parse_sha256_sums(&sums_text, &info.asset_name) {
                        info.expected_sha256 = hash;
                    }
                }
            }
        }
    }

    info.available = true;
    Ok(info)
}

pub async fn download_and_verify(app: &AppHandle, info: &UpdateInfo) -> Result<PathBuf, String> {
    if !is_allowed_github_download_url(&info.download_url) {
        return Err("Dominio de descarga no permitido".to_string());
    }
    let asset_name = if info.asset_name.is_empty() {
        "Sonora_Setup.exe".to_string()
    } else {
        Path::new(&info.asset_name)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Sonora_Setup.exe")
            .to_string()
    };

    let dest_dir = std::env::temp_dir().join("Sonora-Update");
    fs::create_dir_all(&dest_dir)
        .map_err(|e| format!("No se pudo crear directorio temporal: {e}"))?;
    let dest_path = dest_dir.join(&asset_name);
    let tmp_path = dest_dir.join(format!("{asset_name}.part"));
    let _ = fs::remove_file(&tmp_path);

    let client = build_github_client(Duration::from_secs(15 * 60))?;
    let resp = client
        .get(&info.download_url)
        .send()
        .await
        .map_err(|e| format!("Error descargando actualización: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("Descarga falló con HTTP {}", resp.status()));
    }

    let total_bytes = resp.content_length().unwrap_or(info.asset_size);
    let mut file = File::create(&tmp_path)
        .map_err(|e| format!("Error creando archivo temporal: {e}"))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit_pct: f64 = -1.0;

    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("Descarga interrumpida: {e}")
        })?;
        file.write_all(&chunk).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("Error escribiendo instalador: {e}")
        })?;
        hasher.update(&chunk);
        downloaded += chunk.len() as u64;

        let pct = if total_bytes > 0 {
            ((downloaded as f64 / total_bytes as f64) * 100.0).min(100.0)
        } else {
            0.0
        };
        if (pct - last_emit_pct).abs() >= 1.5 || downloaded == total_bytes {
            last_emit_pct = pct;
            let _ = app.emit(
                "update:progress",
                UpdateProgressPayload {
                    stage: "downloading".to_string(),
                    downloaded_bytes: downloaded,
                    total_bytes,
                    percent: pct,
                },
            );
        }
    }
    file.sync_all()
        .map_err(|e| format!("Error sincronizando instalador: {e}"))?;
    drop(file);

    let _ = app.emit(
        "update:progress",
        UpdateProgressPayload {
            stage: "verifying".to_string(),
            downloaded_bytes: downloaded,
            total_bytes,
            percent: 100.0,
        },
    );

    if !info.expected_sha256.trim().is_empty() {
        let actual_hash = hex::encode(hasher.finalize()).to_ascii_lowercase();
        let expected = info.expected_sha256.trim().to_ascii_lowercase();
        if actual_hash != expected {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!(
                "Verificación SHA-256 fallida (esperado {expected}, obtenido {actual_hash})"
            ));
        }
    }

    let _ = fs::remove_file(&dest_path);
    fs::rename(&tmp_path, &dest_path)
        .map_err(|e| format!("No se pudo finalizar archivo del instalador: {e}"))?;

    Ok(dest_path)
}

#[cfg(target_os = "windows")]
pub fn launch_silent_installer(installer_path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    if !installer_path.exists() {
        return Err("Instalador no encontrado".to_string());
    }
    let ext = installer_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let quote = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let installer = quote(installer_path);
    let current_exe = std::env::current_exe().ok();

    let install_cmd = if ext == "msi" {
        format!(
            "Start-Process -Wait -FilePath 'msiexec' -ArgumentList '/i','\"{installer}\"','/qn','/norestart'"
        )
    } else {
        format!("Start-Process -Wait -FilePath '{installer}' -ArgumentList '/S'")
    };
    let relaunch_cmd = current_exe
        .as_deref()
        .map(|exe| format!("; Start-Process -FilePath '{}'", quote(exe)))
        .unwrap_or_default();

    // Detached helper: waits for Sonora to exit, installs silently, then reopens the app.
    let script = format!("Start-Sleep -Seconds 2; {install_cmd}{relaunch_cmd}");
    std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("No se pudo iniciar el instalador: {e}"))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn launch_silent_installer(_installer_path: &Path) -> Result<(), String> {
    Err("Auto-instalador soportado solo en Windows".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert!(is_newer_version("v0.2.0", "0.1.0"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0-beta.1", "0.1.0"));
    }

    #[test]
    fn test_github_allowlist() {
        assert!(is_allowed_github_download_url(
            "https://github.com/J7pultra/SonoraMusic/releases/download/v0.2.0/Sonora_0.2.0_x64-setup.exe"
        ));
        assert!(is_allowed_github_download_url(
            "https://objects.githubusercontent.com/abc/installer.exe"
        ));
        assert!(!is_allowed_github_download_url("http://github.com/a/b.exe"));
        assert!(!is_allowed_github_download_url("https://evil.example.com/a.exe"));
    }

    #[test]
    fn test_parse_sha256_sums() {
        let content = "# comment\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  Sonora_0.2.0_x64-setup.exe\n";
        assert_eq!(
            parse_sha256_sums(content, "Sonora_0.2.0_x64-setup.exe").as_deref(),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );
        assert!(parse_sha256_sums(content, "other.exe").is_none());
    }
}
