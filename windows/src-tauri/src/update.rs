// Windows 更新只接受当前版别的完整 NSIS 安装包。GitHub HTTPS 是哈希的可信来源。
// NAS 安装包只从用户配置的 NAS 拉取，GitHub 上发布其版本、大小和哈希，不发布私有安装包。
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        OnceLock,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use reqwest::{blocking::{Client, Response}, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tauri::Emitter;

use crate::AppState;

#[path = "../../shared/upgrade_marker.rs"]
mod upgrade_marker;
use upgrade_marker::{version, Version};

const REPO: &str = "cgeek-dev/shandian-download";
const FEED: &str = "https://api.github.com/repos/cgeek-dev/shandian-download/releases?per_page=50";
const ATOM_FEED: &str = "https://github.com/cgeek-dev/shandian-download/releases.atom";
static API_RETRY_AT: AtomicU64 = AtomicU64::new(0);
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const EDITION: &str = if cfg!(feature = "nas") {
    "nas"
} else {
    "plain"
};
const MAX_INSTALLER: u64 = 512 * 1024 * 1024;
#[cfg(feature = "nas")]
const UPDATE_PATH: &str = "/nas/windows-update/";
static INSTALLING: AtomicBool = AtomicBool::new(false);
static CHECK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

pub(crate) fn is_installing() -> bool {
    INSTALLING.load(Ordering::SeqCst)
}

fn check_lock() -> &'static tokio::sync::Mutex<()> {
    CHECK.get_or_init(|| tokio::sync::Mutex::new(()))
}

#[derive(Clone, Serialize, Deserialize)]
struct Release {
    version: String,
    file: String,
    sha256: String,
    bytes: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache {
    checked_at: u64,
    checked_for: Option<String>,
    latest: Option<Release>,
    notified: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRelease {
    version: String,
    can_install: bool,
    message: Option<String>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

const CHANGELOG: &str = include_str!("../../CHANGELOG.md");
const UPGRADE_NOTE: &str = "upgrade-version.txt";

fn last_release_path(base: &Path) -> PathBuf {
    base.join("last-announced-version.txt")
}

fn installed_upgrade_from() -> Option<(Version, Option<Version>)> {
    let path = std::env::current_exe().ok()?.parent()?.join(UPGRADE_NOTE);
    let text = fs::read_to_string(path).ok()?;
    let (replaced, earlier) = upgrade_marker::read(&text, CURRENT)?;
    Some((version(replaced)?, earlier.and_then(version)))
}

#[derive(Serialize)]
pub struct ReleaseHighlights {
    version: String,
    points: Vec<String>,
}

fn release_highlights(changelog: &str, from: [u32; 3], to: [u32; 3]) -> Vec<ReleaseHighlights> {
    let mut current = None;
    let mut sections = std::collections::BTreeMap::<[u32; 3], ReleaseHighlights>::new();
    for line in changelog.lines().map(str::trim) {
        if line.starts_with('#') {
            current = line.strip_prefix("## Windows ").and_then(|s| s.split_whitespace().next())
                .and_then(|s| version(s).filter(|v| *v > from && *v <= to).map(|v| (s, v)));
        } else if let (Some((label, v)), Some(text)) = (current, line.strip_prefix("- ")) {
            sections.entry(v).or_insert_with(|| ReleaseHighlights { version: label.to_owned(), points: Vec::new() })
                .points.push(text.to_owned());
        }
    }
    sections.into_values().rev().collect()
}

#[derive(Serialize)]
pub struct UpgradeNotice {
    version: &'static str,
    releases: Vec<ReleaseHighlights>,
}

fn update_notes_from(
    current: Version,
    seen: Option<Version>,
    upgrade: Option<(Version, Option<Version>)>,
) -> Option<Version> {
    let upgrade = upgrade.filter(|(replaced, _)| *replaced < current);
    match seen {
        Some(seen) if seen >= current => None,
        // Include unread intermediate versions, and still include the whole jump
        // if this installer replaced a build older than the shared read marker.
        Some(seen) => Some(upgrade.map_or(seen, |(replaced, _)| seen.min(replaced))),
        // Without a read marker, a connected installer chain provides the baseline.
        None => upgrade.map(|(replaced, earlier)| earlier.unwrap_or(replaced)),
    }
}

#[tauri::command]
pub fn update_history() -> Vec<ReleaseHighlights> {
    version(CURRENT).map(|to| release_highlights(CHANGELOG, [0, 0, 0], to)).unwrap_or_default()
}

#[tauri::command]
pub fn update_notes(state: tauri::State<'_, AppState>) -> Option<UpgradeNotice> {
    let current = version(CURRENT)?;
    let path = last_release_path(&state.base);
    let last = fs::read_to_string(&path).ok().and_then(|s| version(s.trim()));
    if last.is_some_and(|v| v >= current) { return None; }
    let previous = update_notes_from(current, last, installed_upgrade_from())
        .or_else(|| {
            // 老便携版没有阅读记录，更新检查记录仍可表明用户上一版实际运行过。
            let bytes = fs::read(cache_path(&state.base)).ok()?;
            let cache: Cache = serde_json::from_slice(&bytes).ok()?;
            cache.checked_for.as_deref().and_then(version)
        });
    if previous.is_some_and(|v| v >= current) { return None; }
    let releases = previous.map_or_else(Vec::new, |from| release_highlights(CHANGELOG, from, current));
    if releases.is_empty() {
        let _ = fs::write(path, CURRENT);
        return None;
    }
    Some(UpgradeNotice { version: CURRENT, releases })
}

#[tauri::command]
pub fn update_notes_seen(state: tauri::State<'_, AppState>) -> Result<(), String> {
    fs::write(last_release_path(&state.base), CURRENT).map_err(|_| "无法保存更新说明阅读记录".into())
}

fn setup_name(version: &str, edition: &str) -> String {
    let suffix = if edition == "nas" { "-NAS" } else { "" };
    format!("Shandian-{version}-Windows{suffix}-x64-setup.exe")
}

fn tag(version: &str, edition: &str) -> String {
    if edition == "nas" {
        format!("v{version}-windows-nas")
    } else {
        format!("v{version}-windows")
    }
}

fn github_asset(tag: &str, filename: &str) -> String {
    format!("https://github.com/{REPO}/releases/download/{tag}/{filename}")
}

fn checked(release: &Release, edition: &str) -> bool {
    version(&release.version).is_some()
        && release.file == setup_name(&release.version, edition)
        && release.sha256.len() == 64
        && release.sha256.bytes().all(|c| c.is_ascii_hexdigit())
        && (1..=MAX_INSTALLER).contains(&release.bytes)
}

fn candidates(feed: &Value, edition: &str) -> Vec<(String, Value)> {
    let suffix = if edition == "nas" {
        "-windows-nas"
    } else {
        "-windows"
    };
    let mut result = Vec::new();
    for entry in feed.as_array().into_iter().flatten() {
        if entry["draft"].as_bool() != Some(false) || entry["prerelease"].as_bool() != Some(false) {
            continue;
        }
        let Some(tag) = entry["tag_name"].as_str() else {
            continue;
        };
        let Some(raw) = tag.strip_prefix('v').and_then(|v| v.strip_suffix(suffix)) else {
            continue;
        };
        if version(raw) <= version(CURRENT) {
            continue;
        }
        let file = if edition == "nas" {
            record_name(raw, edition)
        } else {
            setup_name(raw, edition)
        };
        let asset = entry["assets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|asset| asset["name"].as_str() == Some(file.as_str())).cloned().unwrap_or(Value::Null);
        result.push((raw.to_owned(), asset));
    }
    result.sort_by_key(|(raw, _)| std::cmp::Reverse(version(raw)));
    result
}

fn plain_release(raw: String, asset: &Value) -> Option<Release> {
    let release = Release {
        version: raw,
        file: asset["name"].as_str()?.into(),
        sha256: asset["digest"].as_str()?.strip_prefix("sha256:")?.into(),
        bytes: asset["size"].as_u64()?,
    };
    checked(&release, "plain").then_some(release)
}

fn response_body(response: Response, limit: u64) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut body)
        .map_err(|_| "没有读完更新信息")?;
    if body.len() as u64 > limit {
        return Err("更新信息超出预期大小".into());
    }
    Ok(body)
}

fn json_body<T: serde::de::DeserializeOwned>(response: Response, limit: u64) -> Result<T, String> {
    serde_json::from_slice(&response_body(response, limit)?)
        .map_err(|_| "更新信息格式不正确".into())
}

fn official_download_host(url: &Url) -> bool {
    matches!(url.host_str(), Some("github.com" | "release-assets.githubusercontent.com"
        | "objects.githubusercontent.com"))
}

fn https_download_url(url: &Url) -> bool {
    url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
        && url.port().is_none()
}

#[cfg(not(feature = "nas"))]
pub(crate) fn update_download_redirect(attempt: reqwest::redirect::Attempt<'_>) -> reqwest::redirect::Action {
    let url = attempt.url();
    let same_host = attempt.previous().first().is_some_and(|source| source.host_str() == url.host_str());
    if attempt.previous().len() < 5 && https_download_url(url) && (official_download_host(url) || same_host) {
        attempt.follow()
    } else {
        attempt.stop()
    }
}

fn client(url: &str, private: bool) -> Result<Client, String> {
    let mut builder = Client::builder()
        .user_agent("shandian-windows-update")
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(15 * 60));
    if private {
        builder = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none());
    } else {
        builder = builder.redirect(reqwest::redirect::Policy::custom(|attempt| {
            let url = attempt.url();
            if attempt.previous().len() < 5 && https_download_url(url) && official_download_host(url) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }));
        if let Some(proxy) =
            crate::proxy::url_for(url).and_then(|url| reqwest::Proxy::all(url).ok())
        {
            builder = builder.proxy(proxy);
        }
    }
    builder.build().map_err(|_| "无法建立更新连接".into())
}

fn record_name(version: &str, edition: &str) -> String {
    setup_name(version, edition).replace("-setup.exe", "-update.json")
}

fn atom_versions(body: &[u8], edition: &str) -> Result<Vec<String>, String> {
    use quick_xml::events::Event;

    let mut reader = quick_xml::Reader::from_reader(body);
    let prefix = format!("https://github.com/{REPO}/releases/tag/v");
    let suffix = if edition == "nas" {
        "-windows-nas"
    } else {
        "-windows"
    };
    let mut entry = false;
    let mut closed_feed = false;
    let mut versions = Vec::new();
    loop {
        match reader.read_event().map_err(|_| "备用发布列表格式不正确")? {
            Event::Start(node) | Event::Empty(node) => match node.local_name().as_ref() {
                "entry" => entry = true,
                "link" if entry => {
                    for attribute in node
                        .attributes()
                        .flatten()
                        .filter(|item| item.key.as_ref() == "href")
                    {
                        let Ok(href) =
                            attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        else {
                            continue;
                        };
                        let Some(raw) = href
                            .strip_prefix(&prefix)
                            .and_then(|v| v.strip_suffix(suffix))
                        else {
                            continue;
                        };
                        if version(raw) > version(CURRENT) {
                            versions.push(raw.to_owned());
                        }
                    }
                }
                _ => {}
            },
            Event::End(node) => match node.local_name().as_ref() {
                "entry" => entry = false,
                "feed" => closed_feed = true,
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    if !closed_feed {
        return Err("备用发布列表不完整".into());
    }
    versions.sort_by_key(|raw| std::cmp::Reverse(version(raw)));
    versions.dedup();
    Ok(versions)
}

// A release record is explicitly published for stable clients. The Atom list
// alone does not identify prereleases or carry the installer SHA-256.
fn fetch_record(raw: &str, edition: &str, cached: Option<&Release>) -> Result<Option<Release>, String> {
    // The feed must still advertise this tag. Only the validated, exact-version
    // asset metadata can be reused; a new or withdrawn tag follows the feed.
    if let Some(release) = cached.filter(|release| release.version == raw && checked(release, edition)) {
        return Ok(Some(release.clone()));
    }
    let url = github_asset(&tag(raw, edition), &record_name(raw, edition));
    let response = client(&url, false)?
        .get(url)
        .timeout(Duration::from_secs(18))
        .send()
        .map_err(|_| "无法读取更新校验信息")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err("更新校验信息暂不可用".into());
    }
    let release: Release = json_body(response, 16 * 1024)?;
    if release.version != raw || !checked(&release, edition) {
        return Err("发布的更新校验信息与安装包不一致".into());
    }
    Ok(Some(release))
}

fn fetch_from_atom(cached: Option<&Release>) -> Result<Option<Release>, String> {
    let response = client(ATOM_FEED, false)?
        .get(ATOM_FEED)
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .timeout(Duration::from_secs(18))
        .send()
        .map_err(|_| "连不上备用发布列表")?;
    if !response.status().is_success() {
        return Err("备用发布列表暂不可用".into());
    }
    let versions = atom_versions(&response_body(response, 4 * 1024 * 1024)?, EDITION)?;
    match versions.first() {
        None => Ok(None),
        Some(raw) => fetch_record(raw, EDITION, cached)?
            .map(Some)
            .ok_or_else(|| format!("{raw} 的更新清单暂不可用，请稍后重试")),
    }
}

fn retry_after(headers: &reqwest::header::HeaderMap, current: u64) -> u64 {
    let number = |name: &str| -> Option<u64> { headers.get(name)?.to_str().ok()?.parse().ok() };
    if let Some(delay) = number("retry-after") {
        return current.saturating_add(delay.max(60));
    }
    if number("x-ratelimit-remaining") == Some(0) {
        if let Some(reset) = number("x-ratelimit-reset") {
            return reset.max(current + 60);
        }
    }
    current + 60
}

fn fetch_latest(cached: Option<&Release>) -> Result<Option<Release>, String> {
    if now() < API_RETRY_AT.load(Ordering::Relaxed) {
        return fetch_from_atom(cached)
            .map_err(|error| format!("GitHub 暂时限制更新查询。{error}，请稍后再试"));
    }
    let request = client(FEED, false)?
        .get(FEED)
        .header(reqwest::header::CACHE_CONTROL, "no-cache")
        .timeout(Duration::from_secs(18));
    let res = request.send().map_err(|_| "连不上更新服务器，请稍后重试")?;
    if matches!(res.status().as_u16(), 403 | 429) {
        API_RETRY_AT.store(retry_after(res.headers(), now()), Ordering::Relaxed);
        return fetch_from_atom(cached)
            .map_err(|error| format!("GitHub 暂时限制更新查询。{error}，请稍后再试"));
    }
    if !res.status().is_success() {
        return Err(format!("更新服务器返回 HTTP {}", res.status().as_u16()));
    }
    let feed: Value = json_body(res, 4 * 1024 * 1024)?;
    if !feed.is_array() {
        return Err("更新服务器返回的列表无法识别".into());
    }
    let Some((raw, asset)) = candidates(&feed, EDITION).into_iter().next() else {
        return Ok(None);
    };
    if asset.is_null() {
        return Err(format!("{raw} 的更新附件尚未发布，请稍后重试"));
    }
    if EDITION == "plain" {
        if let Some(release) = plain_release(raw.clone(), &asset) {
            return Ok(Some(release));
        }
    }
    fetch_record(&raw, EDITION, cached)?.map(Some)
        .ok_or_else(|| format!("{raw} 的更新校验信息暂不可用，请稍后重试"))
}

fn cache_path(base: &Path) -> PathBuf {
    base.join(format!("update-windows-{EDITION}.json"))
}

fn load_version_cache(text: &[u8], current: &str) -> Cache {
    serde_json::from_slice::<Cache>(text)
        .ok()
        .filter(|cache| cache.checked_for.as_deref() == Some(current))
        .unwrap_or_default()
}

fn load(base: &Path) -> Cache {
    fs::read(cache_path(base))
        .ok()
        .map(|text| load_version_cache(&text, CURRENT))
        .unwrap_or_default()
}

fn saved_dir() -> Result<PathBuf, String> {
    use winreg::{
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
        RegKey,
    };
    let exe = std::env::current_exe().map_err(|_| "找不到正在运行的程序")?;
    let current = exe.parent().ok_or("找不到程序目录")?;
    let key = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\闪电全能下载";
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let Ok(entry) = RegKey::predef(root).open_subkey(key) else {
            continue;
        };
        let dir: String = entry.get_value("InstallLocation").unwrap_or_default();
        let edition: String = entry.get_value("ShandianEdition").unwrap_or_default();
        let version: String = entry.get_value("DisplayVersion").unwrap_or_default();
        if edition != EDITION || version != CURRENT {
            continue;
        }
        let matches = dir.eq_ignore_ascii_case(&current.to_string_lossy())
            || fs::canonicalize(&dir)
                .ok()
                .zip(fs::canonicalize(current).ok())
                .is_some_and(|(a, b)| {
                    a.to_string_lossy()
                        .eq_ignore_ascii_case(&b.to_string_lossy())
                });
        if matches {
            return Ok(current.to_owned());
        }
    }
    Err("当前运行的是便携版或未登记的版本，请手动下载新版".into())
}

fn availability(local: &Path) -> Result<(), String> {
    saved_dir()?;
    #[cfg(feature = "nas")]
    crate::nas::windows_update_connection(local)?;
    #[cfg(not(feature = "nas"))]
    let _ = local;
    Ok(())
}

#[tauri::command]
pub async fn update_check(
    force: bool,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<UpdateRelease>, String> {
    let _guard = check_lock().lock().await;
    if is_installing() {
        return Err("更新正在进行".into());
    }
    let base = state.base.clone();
    let mut cache = load(&base);
    refresh_cache(&mut cache, force).await?;
    if is_installing() {
        return Err("更新正在进行".into());
    }
    let release = cache.latest.as_ref().filter(|release| {
        checked(release, EDITION) && version(&release.version) > version(CURRENT)
    });
    #[allow(unused_mut)]
    let mut availability_message = release.and_then(|_| availability(&state.local).err());
    #[cfg(feature = "nas")]
    if let Some(release) = release.filter(|_| availability_message.is_none()) {
        let (local, release) = (state.local.clone(), release.clone());
        availability_message = tauri::async_runtime::spawn_blocking(move || {
            let request = nas_installer_request(&local, &release, reqwest::Method::HEAD)?;
            let response = request
                .timeout(Duration::from_secs(8))
                .send()
                .map_err(|_| "连不上 NAS 更新服务")?;
            if !response.status().is_success()
                || response
                    .headers()
                    .get(reqwest::header::CONTENT_LENGTH)
                    .and_then(|size| size.to_str().ok()?.parse::<u64>().ok())
                    != Some(release.bytes)
            {
                return Err("NAS 上还没有可安装的新版安装包".into());
            }
            Ok::<_, String>(())
        })
        .await
        .map_err(|_| "检查 NAS 安装包未完成")?
        .err();
    }
    let result = release.map(|release| UpdateRelease {
        version: release.version.clone(),
        can_install: availability_message.is_none(),
        message: availability_message,
    });
    let available = result.as_ref().filter(|r| r.can_install).map(|r| r.version.as_str());
    let show = !force && available.is_some() && cache.notified.as_deref() != available;
    if show {
        cache.notified = available.map(str::to_owned);
    }
    save_cache(&base, &cache)?;
    if !is_installing() {
        crate::float::sync_update_notice(&app, available, show);
    }
    Ok(result)
}

async fn refresh_cache(cache: &mut Cache, force: bool) -> Result<(), String> {
    let cached = cache.latest.clone();
    let previous = cached.as_ref().and_then(|r| version(&r.version));
    let latest = tauri::async_runtime::spawn_blocking(move || {
        if force { fetch_latest(cached.as_ref()) } else { fetch_from_atom(cached.as_ref()) }
    })
    .await
    .map_err(|_| "检查更新未完成")??;
    if !force && latest.as_ref().is_some_and(|r| version(&r.version) < previous) {
        return Err("更新列表暂未同步，请稍后重试".into());
    }
    cache.latest = latest;
    cache.checked_at = now();
    cache.checked_for = Some(CURRENT.into());
    Ok(())
}

fn save_cache(base: &Path, cache: &Cache) -> Result<(), String> {
    let value = serde_json::to_vec(cache).map_err(|_| "无法生成更新检查记录")?;
    fs::write(cache_path(base), value).map_err(|_| "无法保存更新检查记录".into())
}

fn confirmed_release(latest: Option<Release>, requested: &str) -> Result<Release, String> {
    latest.filter(|r| version(&r.version) >= version(requested))
        .ok_or_else(|| "原提示中的更新已不可用，请重新检查".into())
}

async fn confirm_install_release(
    app: &tauri::AppHandle,
    base: &Path,
    requested: &str,
) -> Result<Release, String> {
    let _guard = check_lock().lock().await;
    let mut cache = load(base);
    let minimum = cache.latest.as_ref().filter(|r| version(&r.version) > version(requested))
        .map(|r| r.version.clone()).unwrap_or_else(|| requested.to_owned());
    refresh_cache(&mut cache, true).await?;
    let result = confirmed_release(cache.latest.clone(), &minimum);
    if let Ok(release) = &result {
        cache.notified = Some(release.version.clone());
    }
    save_cache(base, &cache)?;
    if let Ok(release) = &result {
        crate::float::sync_update_notice(app, Some(&release.version), false);
    } else {
        crate::float::sync_update_notice(app, None, false);
        let _ = app.emit("update-progress", json!({
            "phase": "unavailable", "version": requested,
            "message": "原提示中的更新已不可用，请重新检查",
        }));
    }
    result
}

fn update_dir(local: &Path) -> PathBuf {
    local.join("update-installers")
}

fn sha256(path: &Path) -> Option<String> {
    let mut file = fs::File::open(path).ok()?;
    let mut hash = Sha256::new();
    std::io::copy(&mut file, &mut hash).ok()?;
    Some(format!("{:x}", hash.finalize()))
}

#[cfg(feature = "nas")]
fn nas_installer_request(
    local: &Path,
    release: &Release,
    method: reqwest::Method,
) -> Result<reqwest::blocking::RequestBuilder, String> {
    let (base, token) = crate::nas::windows_update_connection(local)?;
    let mut url = Url::parse(&base).map_err(|_| "NAS 地址无效")?;
    let path = format!(
        "{}{UPDATE_PATH}{}",
        url.path().trim_end_matches('/'),
        release.file
    );
    url.set_path(&path);
    url.set_query(None);
    url.set_fragment(None);
    Ok(client(url.as_str(), true)?
        .request(method, url)
        .header("X-Api-Token", token))
}

#[derive(Clone, Copy)]
struct DownloadProgress {
    at: Instant,
    bytes: u64,
    speed: u64,
}

impl DownloadProgress {
    fn new(bytes: u64) -> Self {
        Self { at: Instant::now(), bytes, speed: 0 }
    }

    fn report(&mut self, bytes: u64, total: u64, emit: &impl Fn(&str, u64, Option<u64>)) -> bool {
        let elapsed = self.at.elapsed();
        if elapsed < Duration::from_secs(1) {
            return false;
        }
        self.speed = (bytes.saturating_sub(self.bytes) as f64 / elapsed.as_secs_f64()) as u64;
        self.bytes = bytes;
        self.at = Instant::now();
        emit("downloading", download_percent(bytes, total), Some(self.speed));
        true
    }
}

fn download_percent(bytes: u64, total: u64) -> u64 {
    (bytes * 100 / total).min(99)
}

#[cfg(not(feature = "nas"))]
use crate::asset_http::{IDLE_TIMEOUT as DOWNLOAD_IDLE, SLOW_BPS as SLOW_DOWNLOAD_BPS,
    SLOW_FOR as SLOW_DOWNLOAD_FOR, SWITCH_REMAINING as MIN_SWITCH_REMAINING};

#[cfg(not(feature = "nas"))]
fn faster_mirror(live_speed: u64, candidate_speed: u64, remaining: u64) -> bool {
    live_speed < SLOW_DOWNLOAD_BPS
        && remaining >= MIN_SWITCH_REMAINING
        && crate::ghmirror::material_gain(live_speed, candidate_speed)
}

#[cfg(not(feature = "nas"))]
async fn public_installer_response(
    origin: &str, request_url: String, offset: u64, total: u64,
) -> Result<reqwest::Response, String> {
    let url = Url::parse(&request_url).map_err(|_| "安装包下载地址无效")?;
    let mirror = request_url != origin;
    if !https_download_url(&url)
        || if mirror {
            !crate::ghmirror::split(&request_url).is_some_and(|(_, source)| source == origin)
        } else {
            !official_download_host(&url)
        }
    {
        return Err("安装包下载地址无效".into());
    }
    let mut builder = reqwest::Client::builder()
        .user_agent("shandian-windows-update")
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(15 * 60))
        .redirect(reqwest::redirect::Policy::custom(update_download_redirect));
    if mirror {
        // 与下载器测速走同一条直连；公开镜像上不带代理凭据或 NAS 凭据。
        builder = builder.no_proxy();
    } else if let Some(proxy) = crate::proxy::url_for(origin).and_then(|u| reqwest::Proxy::all(u).ok()) {
        builder = builder.proxy(proxy);
    }
    let mut request = builder.build().map_err(|_| "无法建立更新连接")?
        .get(url).header(reqwest::header::ACCEPT_ENCODING, "identity");
    if offset != 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
    }
    let response = tokio::time::timeout(Duration::from_secs(15), request.send()).await
        .map_err(|_| "连接安装包下载源超时")?
        .map_err(|_| "无法下载更新包，请稍后重试")?;
    check_download_response(&response, offset, total)?;
    Ok(response)
}

#[cfg(not(feature = "nas"))]
fn check_download_response(response: &reqwest::Response, offset: u64, total: u64) -> Result<(), String> {
    if offset >= total { return Err("安装包续传范围无效".into()); }
    crate::asset_http::response_total(response.status(), response.headers(), response.content_length(),
        offset, Some(total), total, None).map(|_| ())
}

#[cfg(not(feature = "nas"))]
async fn stream_public_installer<Open, ResponseFuture, Pick, PickFuture>(
    origin: &str,
    release: &Release,
    partial: &Path,
    emit: &impl Fn(&str, u64, Option<u64>),
    open: &Open,
    mut pick: Option<Pick>,
) -> Result<bool, String>
where
    Open: Fn(String, u64) -> ResponseFuture,
    ResponseFuture: std::future::Future<Output = Result<reqwest::Response, String>>,
    Pick: FnOnce() -> PickFuture,
    PickFuture: std::future::Future<Output = Option<(String, u64)>> + Send + 'static,
{
    let mut last_error = None;
    let mut response = match open(origin.to_owned(), 0).await {
        Ok(response) => Some(response),
        Err(error) => { last_error = Some(error); None }
    };
    let mut mirror_active = false;
    let mut mirror_used = false;
    let mut probe: Option<tokio::task::JoinHandle<Option<(String, u64)>>> = None;
    let mut file = fs::File::create(partial).map_err(|_| "无法写入安装包")?;
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut progress = DownloadProgress::new(0);
    let mut last_data = Instant::now();
    let mut slow_since = last_data;
    loop {
        if let Some(current) = &mut response {
            match tokio::time::timeout(Duration::from_secs(1), current.chunk()).await {
                Ok(Ok(Some(chunk))) if !chunk.is_empty() => {
                    last_data = Instant::now();
                    bytes += chunk.len() as u64;
                    if bytes > release.bytes {
                        return if mirror_used { Ok(false) } else { Err("安装包大小与发布记录不一致".into()) };
                    }
                    file.write_all(&chunk).map_err(|_| "写入安装包失败")?;
                    hash.update(&chunk);
                }
                Ok(Ok(None)) if bytes == release.bytes => break,
                Ok(Ok(None) | Err(_)) => {
                    last_error = Some("下载安装包中断，请重试".into());
                    response = None;
                }
                _ if last_data.elapsed() >= DOWNLOAD_IDLE => {
                    last_error = Some("下载安装包超时，请重试".into());
                    response = None;
                }
                _ => {}
            }
        }

        if progress.report(bytes, release.bytes, emit) && progress.speed >= SLOW_DOWNLOAD_BPS {
            slow_since = progress.at;
        }

        if response.is_none() && mirror_active {
            // 镜像途中过载时，尽量用官方源从已写入的位置继续，不重建可用进度。
            mirror_active = false;
            response = open(origin.to_owned(), bytes).await.ok();
            if response.is_none() {
                return Ok(false);
            }
            last_data = Instant::now();
            continue;
        }

        let remaining = release.bytes - bytes;
        if !mirror_used && remaining >= MIN_SWITCH_REMAINING
            && (response.is_none() || slow_since.elapsed() >= SLOW_DOWNLOAD_FOR)
        {
            if let Some(pick) = pick.take() {
                probe = Some(tokio::spawn(pick()));
            }
        }

        // 测速时官方连接继续输送数据。没有活动连接才等测速结果。
        if probe.as_ref().is_some_and(|p| p.is_finished() || response.is_none()) {
            let speed = if response.is_none() { 0 } else { progress.speed };
            if let Ok(Some((url, measured))) = probe.take().unwrap().await {
                if faster_mirror(speed, measured, remaining) {
                    if let Ok(next) = open(url, bytes).await {
                        response = Some(next);
                        mirror_active = true;
                        mirror_used = true;
                        last_data = Instant::now();
                        progress = DownloadProgress::new(bytes);
                        crate::app_log::record("update", "公开安装包已切换到较快下载源");
                    }
                }
            }
        }
        if response.is_none() {
            return Err(last_error.unwrap_or_else(|| "无法下载更新包，请稍后重试".into()));
        }
    }

    if let Some(probe) = probe {
        probe.abort();
    }
    file.sync_all().map_err(|_| "无法保存安装包")?;
    emit("verifying", 100, None);
    if format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&release.sha256) {
        Ok(true)
    } else if mirror_used {
        // 镜像数据不符时，绝不运行，允许干净地重试一次官方源。
        Ok(false)
    } else {
        Err("安装包校验未通过，更新未开始".into())
    }
}

#[cfg(not(feature = "nas"))]
fn download_installer(
    _local: &Path, release: &Release, partial: &Path, accelerate: bool,
    emit: &impl Fn(&str, u64, Option<u64>),
) -> Result<(), String> {
    let origin = github_asset(&tag(&release.version, EDITION), &release.file);
    let chase_origin = origin.clone();
    let size = release.bytes;
    let open = |url, offset| public_installer_response(&origin, url, offset, size);
    let pick = move || async move { crate::ghmirror::pick_update_mirror(&chase_origin, size).await };
    tauri::async_runtime::block_on(async {
        if !stream_public_installer(&origin, release, partial, emit, &open, accelerate.then_some(pick)).await? {
            emit("downloading", 0, None);
            let verified = stream_public_installer::<_, _, fn() -> std::future::Ready<_>, _>(
                &origin, release, partial, emit, &open, None,
            ).await?;
            if !verified {
                return Err("安装包校验未通过，更新未开始".into());
            }
        }
        Ok(())
    })
}

#[cfg(feature = "nas")]
fn download_installer(
    local: &Path, release: &Release, partial: &Path, _accelerate: bool,
    emit: &impl Fn(&str, u64, Option<u64>),
) -> Result<(), String> {
    let mut response = nas_installer_request(local, release, reqwest::Method::GET)?
        .send().map_err(|_| "无法从 NAS 下载更新包")?;
    if !response.status().is_success() {
        if response.status().as_u16() == 404 {
            return Err("NAS 上还没有这个版本的安装包".into());
        }
        return Err(format!("安装包下载返回 HTTP {}", response.status().as_u16()));
    }
    let mut file = fs::File::create(partial).map_err(|_| "无法写入安装包")?;
    let mut hash = Sha256::new();
    let mut bytes = 0;
    let mut progress = DownloadProgress::new(0);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = response.read(&mut buf).map_err(|_| "下载安装包中断，请重试")?;
        if n == 0 { break; }
        bytes += n as u64;
        if bytes > release.bytes {
            return Err("安装包大小与发布记录不一致".into());
        }
        file.write_all(&buf[..n]).map_err(|_| "写入安装包失败")?;
        hash.update(&buf[..n]);
        progress.report(bytes, release.bytes, emit);
    }
    file.sync_all().map_err(|_| "无法保存安装包")?;
    emit("verifying", 100, None);
    if bytes != release.bytes || !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(&release.sha256) {
        return Err("安装包校验未通过，更新未开始".into());
    }
    Ok(())
}

fn install(
    app: &tauri::AppHandle,
    local: &Path,
    release: Release,
    accelerate: bool,
) -> Result<std::process::Child, String> {
    let dir = saved_dir()?;
    availability(local)?;
    let expected = &release.version;
    let updates = update_dir(local);
    fs::create_dir_all(&updates).map_err(|_| "无法创建更新缓存目录")?;
    let package = updates.join(&release.file);
    let emit = |phase: &str, percent: u64, bytes_per_second: Option<u64>| {
        let _ = app.emit(
            "update-progress",
            json!({"phase": phase, "percent": percent, "bytesPerSecond": bytes_per_second, "version": expected}),
        );
    };
    let matches = fs::metadata(&package).is_ok_and(|m| m.len() == release.bytes)
        && sha256(&package).is_some_and(|hash| hash.eq_ignore_ascii_case(&release.sha256));
    if !matches {
        emit("downloading", 0, None);
        let partial = package.with_extension("part");
        let outcome = (|| {
            download_installer(local, &release, &partial, accelerate, &emit)?;
            if package.exists() {
                fs::remove_file(&package).map_err(|_| "旧安装包正在使用")?;
            }
            fs::rename(&partial, &package).map_err(|_| "无法保存已校验的安装包")?;
            Ok::<_, String>(())
        })();
        if outcome.is_err() {
            let _ = fs::remove_file(&partial);
        }
        outcome?;
    }
    emit("installing", 100, None);
    Command::new(&package)
        .arg("--in-app-update")
        .arg("--auto-dir")
        .arg(dir)
        .spawn()
        .map_err(|_| "安装程序未能启动，请重试".into())
}

#[tauri::command]
pub async fn update_install(
    version: String,
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err("更新正在进行".into());
    }
    let (base, local) = (state.base.clone(), state.local.clone());
    let accelerate = state.settings.lock().unwrap().github_mirror;
    let handle = app.clone();
    let mut version = version;
    let _ = app.emit("update-progress", json!({"phase":"checking","version":version}));
    let result = async {
        let release = confirm_install_release(&app, &base, &version).await?;
        version = release.version.clone();
        let _ = app.emit("update-progress", json!({"phase":"selected","version":version}));
        tauri::async_runtime::spawn_blocking(move || install(&handle, &local, release, accelerate))
            .await
            .map_err(|_| "更新未完成".to_string())?
    }.await;
    match result {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
                INSTALLING.store(false, Ordering::SeqCst);
                let _ = app.emit(
                    "update-progress",
                    json!({"phase":"retry","version":version}),
                );
            });
            Ok(())
        }
        Err(error) => {
            INSTALLING.store(false, Ordering::SeqCst);
            let _ = app.emit(
                "update-progress",
                json!({"phase":"failed","message":error,"version":version}),
            );
            Err(error)
        }
    }
}

pub fn cleanup_installers(local: PathBuf) {
    std::thread::spawn(move || {
        let output = update_dir(&local);
        let Ok(entries) = fs::read_dir(output) else {
            return;
        };
        let suffix = if EDITION == "nas" {
            "-Windows-NAS-x64-setup.exe"
        } else {
            "-Windows-x64-setup.exe"
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name
                .to_str()
                .and_then(|name| name.strip_suffix(".part"))
                .is_some_and(|part| {
                    let executable = format!("{part}.exe");
                    executable
                        .strip_prefix("Shandian-")
                        .and_then(|rest| rest.strip_suffix(suffix))
                        .and_then(version)
                        .is_some()
                })
            {
                let _ = fs::remove_file(entry.path());
                continue;
            }
            let Some(raw) = name
                .to_str()
                .and_then(|value| value.strip_prefix("Shandian-"))
                .and_then(|value| value.strip_suffix(suffix))
            else {
                continue;
            };
            if version(raw).is_none() || version(raw) > version(CURRENT) {
                continue;
            }
            for _ in 0..20 {
                if fs::remove_file(entry.path()).is_ok() || !entry.path().exists() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    });
}

/// 更新替换留下的 *.old（旧 exe 改名的产物）启动就删；删不掉说明旧进程还没退干净，
/// 不管它，下次启动再试。
pub fn cleanup_old_backups() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else { return };
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    // 只删自己留下的：绿色版可能放在用户自己的文件夹里，别的 .old 不是我们的
    let exe_name = exe
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let ours = [exe_name.as_str(), "gopeed.exe", "WebView2Loader.dll"];
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name
            .strip_suffix(".old")
            .is_some_and(|n| ours.iter().any(|o| o.eq_ignore_ascii_case(n)))
        {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(feature = "nas"))]
    fn download_fixture<F>(serve: F) -> (String, std::thread::JoinHandle<()>)
    where F: FnOnce(std::net::TcpStream) + Send + 'static {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
            stream.set_write_timeout(Some(Duration::from_secs(20))).unwrap();
            serve(stream);
        });
        (url, thread)
    }

    #[cfg(not(feature = "nas"))]
    fn read_http_headers(stream: &mut std::net::TcpStream) -> String {
        use std::io::BufRead;
        let mut reader = std::io::BufReader::new(stream);
        let mut lines = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" { break; }
            lines.push_str(&line);
        }
        lines.to_ascii_lowercase()
    }

    #[cfg(not(feature = "nas"))]
    #[test]
    fn slower_origin_keeps_its_prefix_and_continues_on_faster_mirror() {
        let total = 9 * 1024 * 1024usize;
        const PREFIX: &[u8] = b"official prefix";
        let mut payload = vec![17u8; total];
        payload[..PREFIX.len()].copy_from_slice(PREFIX);
        let expected_digest = format!("{:x}", Sha256::digest(&payload));
        let mirror_body = payload[PREFIX.len()..].to_vec();
        let (origin, direct) = download_fixture(move |mut stream| {
            assert!(!read_http_headers(&mut stream).contains("range:"));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n\r\n").unwrap();
            stream.write_all(PREFIX).unwrap();
            // Leave the response open with no new bytes, so only the sustained-low
            // path can choose a mirror; a network failure cannot trigger this test.
            let mut unused = [0u8; 1];
            let _ = stream.read(&mut unused);
        });
        let (mirror, resumed) = download_fixture(move |mut stream| {
            assert!(read_http_headers(&mut stream).contains(&format!("range: bytes={}-", PREFIX.len())));
            write!(stream, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{total}\r\n\r\n",
                mirror_body.len(), PREFIX.len(), total - 1).unwrap();
            stream.write_all(&mirror_body).unwrap();
        });
        let path = std::env::temp_dir().join(format!("shandian-update-{}-switch.part", std::process::id()));
        let release = Release { version: "0.2.52".into(), file: "fixture.bin".into(),
            sha256: expected_digest, bytes: total as u64 };
        let phases = std::cell::RefCell::new(Vec::new());
        let open = |url, offset| async move {
            let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(22)).build().unwrap();
            let mut request = client.get(url);
            if offset != 0 {
                request = request.header("Range", format!("bytes={offset}-"));
            }
            let response = request.send().await.map_err(|error| error.to_string())?;
            check_download_response(&response, offset, total as u64)?;
            Ok(response)
        };
        let result = tauri::async_runtime::block_on(stream_public_installer(
            &origin, &release, &path, &|phase, percent, bps| phases.borrow_mut().push((phase.to_owned(), percent, bps)),
            &open, Some(move || async move { Some((mirror, 4 << 20)) }),
        ));
        let actual = fs::read(&path).unwrap();
        let _ = fs::remove_file(&path);
        direct.join().unwrap();
        resumed.join().unwrap();
        assert_eq!(result, Ok(true));
        assert!(actual == payload);
        let phases = phases.into_inner();
        assert!(phases.iter().any(|(phase, _, speed)| phase == "downloading" && speed.is_some()));
        assert_eq!(phases.last().map(|(phase, _, _)| phase.as_str()), Some("verifying"));
        assert!(phases.windows(2).all(|pair| pair[0].1 <= pair[1].1));
    }

    #[cfg(not(feature = "nas"))]
    #[test]
    fn fast_official_download_never_runs_a_probe_and_still_checks_hash() {
        let expected = b"good";
        for (name, data, expect_valid) in [("valid", expected.as_slice(), true), ("invalid", b"evil".as_slice(), false)] {
            let (origin, direct) = download_fixture(move |mut stream| {
                assert!(!read_http_headers(&mut stream).contains("range:"));
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", data.len()).unwrap();
                stream.write_all(data).unwrap();
            });
            let path = std::env::temp_dir().join(format!("shandian-update-{}-{name}.part", std::process::id()));
            let release = Release { version: "0.2.52".into(), file: "fixture.bin".into(),
                sha256: format!("{:x}", Sha256::digest(expected)), bytes: expected.len() as u64 };
            let open = |url, _| async move {
                reqwest::Client::builder().no_proxy().build().unwrap().get(url).send()
                    .await.map_err(|error| error.to_string())
            };
            let result = tauri::async_runtime::block_on(stream_public_installer(
                &origin, &release, &path, &|_, _, _| {}, &open,
                Some(|| async { panic!("fast downloads never invoke the mirror picker") }),
            ));
            direct.join().unwrap();
            let _ = fs::remove_file(&path);
            if expect_valid {
                assert_eq!(result, Ok(true));
            } else {
                assert_eq!(result, Err("安装包校验未通过，更新未开始".into()));
            }
        }
    }

    #[cfg(not(feature = "nas"))]
    #[test]
    fn refuses_a_wrong_range_before_appending_to_existing_bytes() {
        for (code, range, valid) in [
            ("200 OK", "", false),
            ("206 Partial Content", "Content-Range: bytes 1-7/8\r\n", false),
            ("206 Partial Content", "Content-Range: bytes 4-7/9\r\n", false),
            ("206 Partial Content", "Content-Range: bytes 4-7/8\r\n", true),
        ] {
            let (url, thread) = download_fixture(move |mut stream| {
                assert!(read_http_headers(&mut stream).contains("range: bytes=4-"));
                write!(stream, "HTTP/1.1 {code}\r\n{range}Content-Length: 4\r\n\r\nrest").unwrap();
            });
            let accepted = tauri::async_runtime::block_on(async {
                let response = reqwest::Client::builder().no_proxy().build().unwrap()
                    .get(url).header("Range", "bytes=4-").send().await.unwrap();
                check_download_response(&response, 4, 8).is_ok()
            });
            thread.join().unwrap();
            assert_eq!(accepted, valid);
        }
    }

    #[cfg(not(feature = "nas"))]
    #[test]
    fn keeps_direct_if_mirror_gain_is_small_or_download_is_almost_done() {
        assert!(!faster_mirror(2 << 20, 10 << 20, 90 << 20));
        assert!(!faster_mirror(800 << 10, 900 << 10, 90 << 20));
        assert!(!faster_mirror(0, 10 << 20, 2 << 20));
        assert!(faster_mirror(800 << 10, 2 << 20, 90 << 20));
    }

    #[test]
    fn update_highlights_only_cover_crossed_windows_versions() {
        let notes = "# 更新记录\n\n## Windows 0.2.42 · 2026-12-04\n- 新版视频号\n\n## 0.22.32 · 2026-12-04\n- Mac 更新\n\n## Windows 0.2.41\n- 模型连接测试\n\n## Windows 0.2.40\n- 已经用过";
        let releases = release_highlights(notes, [0, 2, 40], [0, 2, 42]);
        assert_eq!(releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["0.2.42", "0.2.41"]);
        assert_eq!(releases[0].points, ["新版视频号"]);
        assert_eq!(releases[1].points, ["模型连接测试"]);
        assert!(release_highlights(notes, [0, 2, 42], [0, 2, 42]).is_empty());
    }

    #[test]
    fn actual_upgrade_from_0240_includes_quark_and_every_crossed_release() {
        let releases = release_highlights(CHANGELOG, [0, 2, 40], [0, 2, 45]);
        let versions: Vec<_> = releases.iter().map(|release| release.version.as_str()).collect();
        assert_eq!(versions, ["0.2.45", "0.2.44", "0.2.43", "0.2.42", "0.2.41"]);
        assert!(releases[0].points.iter().any(|point| point.contains("夸克") && point.contains("直链")));
        assert!(releases[1].points.iter().any(|point| point.contains("续传")));
        let adjacent = release_highlights(CHANGELOG, [0, 2, 44], [0, 2, 45]);
        assert_eq!(adjacent.len(), 1);
        assert_eq!(adjacent[0].version, "0.2.45");
    }

    #[test]
    fn skip_from_0245_includes_both_releases_even_with_0246_read_marker() {
        let current = [0, 2, 47];
        let from = update_notes_from(current, Some([0, 2, 46]), Some(([0, 2, 45], None))).unwrap();
        let releases = release_highlights(CHANGELOG, from, current);
        assert_eq!(releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["0.2.47", "0.2.46"]);
        assert!(releases[1].points.iter().any(|point| point.contains("校对原文")));
        assert!(!releases[0].points.iter().any(|point| point.contains("6 小时")));
        assert_eq!(update_notes_from(current, Some(current), Some((from, None))), None);
        assert_eq!(update_notes_from(current, Some([0, 2, 46]), None), Some([0, 2, 46]));
    }

    #[test]
    fn keeps_unread_intermediate_release_after_consecutive_installations() {
        let current = [0, 2, 47];
        let replaced = [0, 2, 46];
        let earlier = [0, 2, 45];
        // Legacy markers still work when the user's read marker is older.
        let from = update_notes_from(current, Some(earlier), Some((replaced, None))).unwrap();
        let releases = release_highlights(CHANGELOG, from, current);
        assert_eq!(releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["0.2.47", "0.2.46"]);

        let chain = Some((replaced, Some(earlier)));
        assert_eq!(update_notes_from(current, None, chain), Some(earlier));
        assert_eq!(update_notes_from(current, Some(replaced), chain), Some(replaced));
        assert_eq!(update_notes_from(current, Some(current), chain), None);
        assert_eq!(update_notes_from(current, None, None), None);
    }

    #[test]
    fn discards_update_checks_from_other_app_versions() {
        let stored = br#"{"checked_at":1234,"checked_for":"0.2.15","latest":null,"notified":"0.2.16"}"#;
        let same = load_version_cache(stored, "0.2.15");
        assert_eq!(same.checked_at, 1234);
        assert_eq!(same.notified.as_deref(), Some("0.2.16"));

        for current in ["0.2.14", "0.2.16"] {
            let refreshed = load_version_cache(stored, current);
            assert_eq!(refreshed.checked_at, 0);
            assert!(refreshed.notified.is_none());
        }
        let legacy = br#"{"checked_at":1234,"latest":null,"notified":null}"#;
        assert_eq!(load_version_cache(legacy, "0.2.15").checked_at, 0);
    }

    fn entry(version: &str, edition: &str, prerelease: bool, file: &str) -> Value {
        json!({"tag_name":tag(version,edition),"draft":false,"prerelease":prerelease,
               "assets":[{"name":file,"size":75,"digest":format!("sha256:{}", "a".repeat(64))}]})
    }

    #[test]
    fn reuses_the_validated_manifest_for_the_same_version() {
        let cached = Release {
            version: "1.55.1".into(),
            file: setup_name("1.55.1", "plain"),
            sha256: "a".repeat(64),
            bytes: 75,
        };
        let reused = fetch_record("1.55.1", "plain", Some(&cached)).unwrap().unwrap();
        assert_eq!(reused.sha256, cached.sha256);
        assert_eq!(reused.bytes, cached.bytes);
        assert!(!checked(&cached, "nas"));
    }

    #[test]
    fn selects_latest_same_edition_and_never_uses_portable_or_prerelease() {
        let feed = json!([
            entry(
                "1.19.5",
                "plain",
                false,
                "Shandian-1.19.5-Windows-x64-setup.exe"
            ),
            entry(
                "1.40.0",
                "nas",
                false,
                "Shandian-1.40.0-Windows-NAS-x64-update.json"
            ),
            entry(
                "1.25.0",
                "plain",
                false,
                "Shandian-1.25.0-Windows-x64-Portable.zip"
            ),
            entry(
                "1.21.0",
                "plain",
                false,
                "Shandian-1.21.0-Windows-x64-setup.exe"
            ),
            entry(
                "1.23.0",
                "plain",
                true,
                "Shandian-1.23.0-Windows-x64-setup.exe"
            ),
            entry(CURRENT, "plain", false, &setup_name(CURRENT, "plain"))
        ]);
        let plain = candidates(&feed, "plain");
        assert_eq!(
            plain.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(),
            ["1.25.0", "1.21.0", "1.19.5"]
        );
        assert_eq!(candidates(&feed, "nas")[0].0, "1.40.0");
        assert!(plain[0].1.is_null());
        let mut asset = plain[1].1.clone();
        asset["digest"] = Value::Null;
        assert!(plain_release("1.21.0".into(), &asset).is_none());
    }

    #[test]
    fn clicking_an_old_card_uses_only_the_reconfirmed_latest() {
        let release = |v: &str| Release {
            version: v.into(), file: "fixture.exe".into(), sha256: "a".repeat(64), bytes: 1,
        };
        let latest = confirmed_release(Some(release("1.2.8")), "1.2.3").unwrap();
        assert_eq!(latest.version, "1.2.8");
        assert!(confirmed_release(Some(release("1.2.2")), "1.2.3").is_err());
        assert!(confirmed_release(None, "1.2.3").is_err());
    }

    #[test]
    fn fallback_sorts_versions_and_keeps_the_two_editions_separate() {
        let body = br#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry><link href="https://github.com/cgeek-dev/shandian-download/releases/tag/v1.1.9-windows"/></entry>
            <entry><link href="https://github.com/cgeek-dev/shandian-download/releases/tag/v1.1.10-windows"/></entry>
            <entry><link href="https://github.com/cgeek-dev/shandian-download/releases/tag/v1.1.10-windows"/></entry>
            <entry><link href="https://github.com/cgeek-dev/shandian-download/releases/tag/v2.0.0-windows-nas"/></entry>
            <entry><link href="https://github.com/other/shandian-download/releases/tag/v9.0.0-windows"/></entry>
            <entry><link href="https://github.com/cgeek-dev/shandian-download/releases/tag/v9.0.0-rc-windows"/></entry>
        </feed>"#;
        assert_eq!(atom_versions(body, "plain").unwrap(), ["1.1.10", "1.1.9"]);
        assert_eq!(atom_versions(body, "nas").unwrap(), ["2.0.0"]);
        assert!(atom_versions(b"<feed><entry>", "plain").is_err());
        assert_eq!(
            record_name("1.1.10", "plain"),
            "Shandian-1.1.10-Windows-x64-update.json"
        );
    }

    #[test]
    fn respects_the_github_retry_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        assert_eq!(retry_after(&headers, 10), 70);
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert("x-ratelimit-reset", "1600".parse().unwrap());
        assert_eq!(retry_after(&headers, 10), 1600);
        headers.insert("retry-after", "120".parse().unwrap());
        assert_eq!(retry_after(&headers, 10), 130);
    }

    #[test]
    fn private_metadata_requires_exact_filename_version_and_hash() {
        let mut release = Release {
            version: "1.2.3".into(),
            file: setup_name("1.2.3", "nas"),
            sha256: "a".repeat(64),
            bytes: 100,
        };
        assert!(checked(&release, "nas"));
        assert!(!checked(&release, "plain"));
        release.file = "../Shandian-1.2.3-Windows-NAS-x64-setup.exe".into();
        assert!(!checked(&release, "nas"));
        release.file = setup_name("1.2.3", "nas");
        release.sha256 = "not-a-hash".into();
        assert!(!checked(&release, "nas"));
    }
}
