use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use ureq::tls::{TlsConfig, TlsProvider};
use ureq::{Agent, Proxy};
use winreg::enums::*;
use winreg::RegKey;

pub const GITHUB_REPO: &str = "Timehsw/markdown-preview";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub has_update: bool,
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub download_url: Option<String>,
    pub release_notes: String,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    html_url: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

fn detect_windows_registry_proxy() -> Option<String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    let enabled: u32 = key.get_value("ProxyEnable").unwrap_or(0);
    if enabled == 0 {
        return None;
    }
    let server: String = key.get_value("ProxyServer").ok()?;
    let trimmed = server.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Handle multi-protocol format like "http=127.0.0.1:7890;https=127.0.0.1:7890"
    let chosen = if trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        for part in trimmed.split(';') {
            let part = part.trim();
            if let Some(v) = part.strip_prefix("https=") {
                https_val = Some(v.trim());
            } else if let Some(v) = part.strip_prefix("http=") {
                http_val = Some(v.trim());
            }
        }
        https_val.or(http_val)?
    } else {
        trimmed
    };
    if chosen.contains("://") {
        Some(chosen.to_string())
    } else {
        Some(format!("http://{chosen}"))
    }
}

fn build_system_agent(timeout_secs: u64) -> Agent {
    let mut builder = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build());
    let proxy = Proxy::try_from_env()
        .or_else(|| detect_windows_registry_proxy().and_then(|u| Proxy::new(&u).ok()));
    if let Some(p) = proxy {
        builder = builder.proxy(Some(p));
    }
    builder.build().into()
}

fn build_direct_agent(timeout_secs: u64) -> Agent {
    Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .tls_config(TlsConfig::builder().provider(TlsProvider::NativeTls).build())
        .proxy(None)
        .build()
        .into()
}

fn http_get_with_fallback(
    url: &str,
    accept: &str,
    timeout_secs: u64,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let ua = format!("MarkLite/{CURRENT_VERSION}");
    let sys_agent = build_system_agent(timeout_secs);
    match sys_agent
        .get(url)
        .header("User-Agent", &ua)
        .header("Accept", accept)
        .call()
    {
        Ok(resp) => Ok(resp),
        Err(first_err) => {
            let direct_agent = build_direct_agent(timeout_secs);
            direct_agent
                .get(url)
                .header("User-Agent", &ua)
                .header("Accept", accept)
                .call()
                .map_err(|second_err| {
                    format!("网络请求失败（系统代理：{first_err}；直连回退：{second_err}）")
                })
        }
    }
}

pub fn parse_semver(ver: &str) -> (u64, u64, u64) {
    let clean = ver
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or("0.0.0");
    let mut parts = clean.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    parse_semver(latest) > parse_semver(current)
}

pub fn check_for_update() -> Result<UpdateInfo, String> {
    check_for_update_with_version(CURRENT_VERSION)
}

pub fn check_for_update_with_version(current_ver: &str) -> Result<UpdateInfo, String> {
    let api_url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let mut resp = http_get_with_fallback(&api_url, "application/vnd.github+json", 20)?;
    let body_text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("读取更新响应失败：{e}"))?;
    let release: GitHubRelease =
        serde_json::from_str(&body_text).map_err(|e| format!("解析 Release JSON 失败：{e}"))?;

    let latest_version = release
        .tag_name
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_string();
    let download_url = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("MarkLite.exe"))
        .map(|a| a.browser_download_url.clone())
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with(".exe") && !a.name.to_ascii_lowercase().contains("setup"))
                .map(|a| a.browser_download_url.clone())
        });

    Ok(UpdateInfo {
        has_update: is_newer_version(current_ver, &release.tag_name),
        current_version: current_ver.to_string(),
        latest_version,
        release_url: release.html_url,
        download_url,
        release_notes: release.body,
    })
}

pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_binary_path(&exe);
        if old.exists() {
            let _ = fs::remove_file(old);
        }
    }
}

fn old_binary_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".old");
    PathBuf::from(os)
}

fn new_binary_path(exe: &Path) -> PathBuf {
    let mut os = exe.as_os_str().to_os_string();
    os.push(".new");
    PathBuf::from(os)
}

pub fn validate_windows_pe(path: &Path, min_bytes: u64) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("读取下载文件元数据失败：{e}"))?;
    if meta.len() < min_bytes {
        return Err(format!(
            "下载文件体积异常（{} 字节），低于安全阈值 {min_bytes} 字节",
            meta.len()
        ));
    }
    let mut f = File::open(path).map_err(|e| format!("打开下载文件失败：{e}"))?;
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic)
        .map_err(|e| format!("读取 PE 文件头失败：{e}"))?;
    if &magic != b"MZ" {
        return Err("下载文件不是有效的 Windows 可执行文件（缺少 MZ 头）".to_string());
    }
    Ok(())
}

/// Atomically replace `target_exe` with `new_exe` using NTFS rename-while-running semantics.
pub fn atomic_replace_binary(target_exe: &Path, new_exe: &Path) -> Result<(), String> {
    let old_exe = old_binary_path(target_exe);
    if old_exe.exists() {
        let _ = fs::remove_file(&old_exe);
    }
    fs::rename(target_exe, &old_exe).map_err(|e| format!("备份旧程序失败：{e}"))?;
    if let Err(e) = fs::rename(new_exe, target_exe) {
        // Rollback immediately
        let _ = fs::rename(&old_exe, target_exe);
        return Err(format!("写入新版本失败并已回滚：{e}"));
    }
    Ok(())
}

fn update_uninstall_display_version(new_version: &str) {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key_path = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MarkLite";
    if let Ok(key) = hkcu.open_subkey_with_flags(key_path, KEY_SET_VALUE) {
        let clean = new_version.trim().trim_start_matches(['v', 'V']);
        let _ = key.set_value("DisplayVersion", &clean);
    }
}

pub fn perform_self_update<F>(
    download_url: &str,
    new_version: &str,
    mut progress_cb: F,
) -> Result<(), String>
where
    F: FnMut(u8),
{
    let current_exe =
        std::env::current_exe().map_err(|e| format!("获取当前程序路径失败：{e}"))?;
    let new_exe = new_binary_path(&current_exe);

    let mut resp = http_get_with_fallback(download_url, "application/octet-stream", 180)?;
    let total_len: u64 = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    let mut out_file = File::create(&new_exe).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;
    progress_cb(0);

    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = out_file.write_all(&buf[..n]) {
                    drop(out_file);
                    let _ = fs::remove_file(&new_exe);
                    return Err(format!("写入更新文件失败：{e}"));
                }
                downloaded += n as u64;
                if total_len > 0 {
                    let pct = ((downloaded.saturating_mul(95)) / total_len).min(95) as u8;
                    if pct > last_pct {
                        last_pct = pct;
                        progress_cb(pct);
                    }
                }
            }
            Err(e) => {
                drop(out_file);
                let _ = fs::remove_file(&new_exe);
                return Err(format!("下载更新流中断：{e}"));
            }
        }
    }
    out_file
        .flush()
        .map_err(|e| format!("刷新更新文件缓冲失败：{e}"))?;
    drop(out_file);

    if let Err(e) = validate_windows_pe(&new_exe, 500_000) {
        let _ = fs::remove_file(&new_exe);
        return Err(e);
    }

    progress_cb(98);
    atomic_replace_binary(&current_exe, &new_exe)?;
    update_uninstall_display_version(new_version);
    progress_cb(100);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_semver_comparison() {
        assert!(is_newer_version("0.1.0", "v0.1.1"));
        assert!(is_newer_version("0.1.0", "0.2.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0", "v0.1.0"));
        assert!(!is_newer_version("0.2.0", "v0.1.9"));
        assert_eq!(parse_semver("v1.2.3-beta.1"), (1, 2, 3));
    }

    #[test]
    fn test_validate_pe_and_atomic_replace() {
        let dir = std::env::temp_dir().join(format!("marklite_upd_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let target = dir.join("MarkLite.exe");
        let new_file = dir.join("MarkLite.exe.new");
        let bad_file = dir.join("bad.exe");

        let mut old_bytes = b"MZ".to_vec();
        old_bytes.extend_from_slice(&vec![1u8; 64]);
        fs::write(&target, &old_bytes).unwrap();

        let mut new_bytes = b"MZ".to_vec();
        new_bytes.extend_from_slice(&vec![2u8; 1024]);
        fs::write(&new_file, &new_bytes).unwrap();

        fs::write(&bad_file, b"NOT_A_PE").unwrap();
        assert!(validate_windows_pe(&bad_file, 10).is_err());
        assert!(validate_windows_pe(&new_file, 500).is_ok());
        assert!(validate_windows_pe(&new_file, 5000).is_err());

        atomic_replace_binary(&target, &new_file).unwrap();
        assert_eq!(fs::read(&target).unwrap(), new_bytes);
        assert_eq!(fs::read(old_binary_path(&target)).unwrap(), old_bytes);
        assert!(!new_file.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "联网测试：仅在 GitHub Release 发布后手动运行"]
    fn test_live_github_update_check() {
        let cur = check_for_update_with_version("0.1.0").expect("检查 0.1.0 失败");
        println!("Live check (0.1.0): {cur:?}");
        assert!(!cur.has_update);

        let old = check_for_update_with_version("0.0.9").expect("检查 0.0.9 失败");
        println!("Live check (0.0.9): {old:?}");
        assert!(old.has_update);
        assert!(old.download_url.is_some());
    }
}
