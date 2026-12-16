//! GitHub self-update for the Windows build.
//!
//! CI publishes `yumyum-gg.exe` on the rolling `latest` release (and on `v*` tags).
//! A check reads that release, compares its commit with the commit stamped into this
//! binary, and the install path copies the verified exe into place before restarting.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const OWNER: &str = "ItsYuma";
const REPO: &str = "yumyum-gg";
const ROLLING_TAG: &str = "latest";
const MAX_UPDATE_BYTES: usize = 100 * 1024 * 1024;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

#[cfg(any(windows, test))]
const RELAUNCH_SCRIPT: &str = r#"param(
    [Parameter(Mandatory = $true)][uint32]$WaitPid,
    [Parameter(Mandatory = $true)][string]$Target
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$running = Get-Process -Id $WaitPid -ErrorAction SilentlyContinue
if ($null -ne $running) {
    try {
        Wait-Process -Id $WaitPid -Timeout 120 -ErrorAction Stop
    } catch {
        exit 1
    }
}
Start-Sleep -Milliseconds 400
$workDir = Split-Path -Parent $Target
$started = $false
for ($attempt = 0; $attempt -lt 20; $attempt++) {
    try {
        Start-Process -FilePath $Target -WorkingDirectory $workDir
        $started = $true
        break
    } catch {
        Start-Sleep -Milliseconds 250
    }
}
if (-not $started) { exit 1 }
Remove-Item -LiteralPath ($Target + ".old") -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UpdateStatus {
    UpToDate,
    Available,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UpdateOffer {
    pub status: UpdateStatus,
    pub summary: String,
    pub exe_url: String,
    pub sha256: Option<String>,
    pub sha256_url: Option<String>,
    pub remote_commit: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum UpdatePhase {
    #[default]
    Idle,
    Checking {
        quiet: bool,
    },
    Ready(UpdateOffer),
    Downloading(UpdateOffer),
    Failed {
        message: String,
        retry: Option<UpdateOffer>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DownloadOutcome {
    Stale,
    ReadyToInstall {
        path: PathBuf,
        retry: Option<UpdateOffer>,
    },
    Failed,
}

/// Update check/download phase plus the request id that rejects stale replies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateState {
    phase: UpdatePhase,
    request: u64,
}

impl UpdateState {
    pub(crate) fn phase(&self) -> &UpdatePhase {
        &self.phase
    }

    /// Starts a check unless a download or a non-preemptible check is already running.
    /// A loud check replaces an in-flight quiet check and bumps the request id.
    pub(crate) fn begin_check(&mut self, quiet: bool) -> Option<u64> {
        let blocked = match &self.phase {
            UpdatePhase::Downloading(_) | UpdatePhase::Checking { quiet: false } => true,
            UpdatePhase::Checking { quiet: true } => quiet,
            UpdatePhase::Idle | UpdatePhase::Ready(_) | UpdatePhase::Failed { .. } => false,
        };
        if blocked {
            return None;
        }
        self.request = self.request.wrapping_add(1);
        self.phase = UpdatePhase::Checking { quiet };
        Some(self.request)
    }

    /// Applies a check result for `request`. Quiet failures return to idle.
    pub(crate) fn finish_check(
        &mut self,
        request: u64,
        result: Result<UpdateOffer, String>,
    ) -> bool {
        if request != self.request {
            return false;
        }
        let quiet = matches!(self.phase, UpdatePhase::Checking { quiet: true });
        match result {
            Ok(offer) => self.phase = UpdatePhase::Ready(offer),
            Err(_) if quiet => self.phase = UpdatePhase::Idle,
            Err(message) => {
                self.phase = UpdatePhase::Failed {
                    message,
                    retry: None,
                };
            }
        }
        true
    }

    /// Starts a download when the current phase can install.
    pub(crate) fn begin_download(&mut self) -> Option<(u64, UpdateOffer)> {
        if phase_busy(&self.phase) || !phase_can_install(&self.phase) {
            return None;
        }
        let offer = phase_offer(&self.phase)?.clone();
        self.request = self.request.wrapping_add(1);
        self.phase = UpdatePhase::Downloading(offer.clone());
        Some((self.request, offer))
    }

    /// Applies a download result. A successful path stays in `Downloading` until relaunch.
    pub(crate) fn finish_download(
        &mut self,
        request: u64,
        result: Result<PathBuf, String>,
    ) -> DownloadOutcome {
        if request != self.request {
            return DownloadOutcome::Stale;
        }
        let retry = match &self.phase {
            UpdatePhase::Downloading(offer) => Some(offer.clone()),
            UpdatePhase::Idle
            | UpdatePhase::Checking { .. }
            | UpdatePhase::Ready(_)
            | UpdatePhase::Failed { .. } => None,
        };
        match result {
            Ok(path) => DownloadOutcome::ReadyToInstall { path, retry },
            Err(message) => {
                self.phase = UpdatePhase::Failed { message, retry };
                DownloadOutcome::Failed
            }
        }
    }

    pub(crate) fn fail_relaunch(&mut self, message: String, retry: Option<UpdateOffer>) {
        self.phase = UpdatePhase::Failed { message, retry };
    }

    pub(crate) fn note_error(&mut self, message: String) {
        let retry = phase_offer(&self.phase).cloned();
        self.phase = UpdatePhase::Failed { message, retry };
    }
}

pub(crate) fn local_commit() -> &'static str {
    env!("YUMYUM_GIT_SHA")
}

pub(crate) fn local_dirty() -> bool {
    env!("YUMYUM_GIT_DIRTY") == "1"
}

pub(crate) fn version_label() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let sha = local_commit();
    if sha.is_empty() {
        format!("{version} · local build")
    } else if local_dirty() {
        format!("{version} · {} · local changes", short_sha(sha))
    } else {
        format!("{version} · {}", short_sha(sha))
    }
}

pub(crate) fn release_page_url() -> String {
    format!("https://github.com/{OWNER}/{REPO}/releases")
}

pub(crate) fn phase_summary(phase: &UpdatePhase) -> String {
    match phase {
        UpdatePhase::Idle => "Check GitHub for a newer Windows build.".into(),
        UpdatePhase::Checking { .. } => "Checking GitHub…".into(),
        UpdatePhase::Downloading(_) => {
            "Downloading the update. YumBao will restart when it finishes.".into()
        }
        UpdatePhase::Failed { message, .. } => message.clone(),
        UpdatePhase::Ready(offer) => offer.summary.clone(),
    }
}

pub(crate) fn phase_failed(phase: &UpdatePhase) -> bool {
    matches!(phase, UpdatePhase::Failed { .. })
}

pub(crate) fn phase_busy(phase: &UpdatePhase) -> bool {
    matches!(
        phase,
        UpdatePhase::Checking { .. } | UpdatePhase::Downloading(_)
    )
}

pub(crate) fn phase_offer(phase: &UpdatePhase) -> Option<&UpdateOffer> {
    match phase {
        UpdatePhase::Ready(offer) | UpdatePhase::Downloading(offer) => Some(offer),
        UpdatePhase::Failed { retry, .. } => retry.as_ref(),
        UpdatePhase::Idle | UpdatePhase::Checking { .. } => None,
    }
}

pub(crate) fn phase_can_install(phase: &UpdatePhase) -> bool {
    phase_offer(phase).is_some_and(|offer| offer.status == UpdateStatus::Available)
        && !phase_busy(phase)
}

pub(crate) fn phase_update_ready(phase: &UpdatePhase) -> bool {
    phase_offer(phase).is_some_and(|offer| offer.status == UpdateStatus::Available)
}

pub(crate) fn phase_highlight(phase: &UpdatePhase) -> bool {
    matches!(
        phase,
        UpdatePhase::Ready(offer) if offer.status == UpdateStatus::Available
    )
}

pub(crate) async fn check_github(local_sha: &str, dirty: bool) -> Result<UpdateOffer, String> {
    check_github_inner(local_sha, dirty)
        .await
        .map_err(user_message)
}

pub(crate) async fn download_update(offer: &UpdateOffer) -> Result<PathBuf, String> {
    download_update_inner(offer).await.map_err(user_message)
}

pub(crate) fn schedule_relaunch(staged: &Path) -> Result<(), String> {
    schedule_relaunch_inner(staged).map_err(user_message)
}

pub(crate) fn open_release_page() -> Result<(), String> {
    let url = release_page_url();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("explorer")
            .arg(&url)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map(|_| ())
            .map_err(|_| "Couldn't open the GitHub releases page.".to_string())
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Err("Opening GitHub is supported on Windows.".into())
    }
}

pub(crate) fn remove_previous_install_leftovers() {
    let Ok(current) = std::env::current_exe() else {
        return;
    };
    let Some(parent) = current.parent() else {
        return;
    };
    let Some(name) = current.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    for suffix in [".old", ".incoming"] {
        let path = parent.join(format!("{name}{suffix}"));
        if path.exists()
            && let Err(err) = std::fs::remove_file(&path)
        {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "leftover update file stayed in place"
            );
        }
    }
}

#[derive(Debug)]
struct ParsedRelease {
    tag: String,
    version: Option<String>,
    commit: Option<String>,
    sha256: Option<String>,
    exe_url: String,
    sha256_url: Option<String>,
}

async fn check_github_inner(local_sha: &str, dirty: bool) -> Result<UpdateOffer> {
    let client = http_client()?;
    let document = fetch_release_document(&client).await?;
    let release = parse_release_json(&document)?;
    let offer = decide(local_sha, dirty, &release);
    tracing::info!(
        tag = %release.tag,
        commit = release.commit.as_deref().unwrap_or(""),
        available = offer.status == UpdateStatus::Available,
        "github update check"
    );
    Ok(offer)
}

async fn download_update_inner(offer: &UpdateOffer) -> Result<PathBuf> {
    if offer.status != UpdateStatus::Available {
        bail!("This build already matches GitHub.");
    }
    let client = http_client()?;
    let expected = expected_sha256(&client, offer).await?;
    ensure_trusted(&offer.exe_url)?;
    if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("The published checksum was unreadable.");
    }
    let path = std::env::temp_dir().join(format!(
        "yumyum-gg-update-{}-{}.exe",
        &expected[..12],
        std::process::id()
    ));
    let partial = path.with_extension("partial");
    if let Err(err) = download_verified(&client, &offer.exe_url, &expected, &partial).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(err);
    }
    if let Err(err) = tokio::fs::rename(&partial, &path).await {
        let _ = tokio::fs::remove_file(&partial).await;
        return Err(err).context("Couldn't save the update on this PC.");
    }
    Ok(path)
}

fn schedule_relaunch_inner(staged: &Path) -> Result<()> {
    if !staged.is_file() {
        bail!("The downloaded update is missing.");
    }
    let target = std::env::current_exe().context("Couldn't find the running program.")?;
    ensure_can_replace(&target)?;
    replace_executable(staged, &target)?;
    if let Err(err) = spawn_relaunch_helper(&target) {
        match restore_backup(&target) {
            Ok(()) => return Err(err),
            Err(restore_err) => {
                tracing::error!(error = %restore_err, "update rollback failed");
                bail!(
                    "The update is in place, but the restart helper didn't start. Start YumBao again."
                );
            }
        }
    }
    let _ = std::fs::remove_file(staged);
    Ok(())
}

fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("YumBao.gg/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(120))
        .redirect(redirect_policy())
        .build()
        .context("Couldn't start the update client.")
}

fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 8 {
            return attempt.error(std::io::Error::other("too many redirects"));
        }
        if trusted_download_url(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.error(std::io::Error::other("refused redirect"))
        }
    })
}

async fn fetch_release_document(client: &reqwest::Client) -> Result<String> {
    let tag_url =
        format!("https://api.github.com/repos/{OWNER}/{REPO}/releases/tags/{ROLLING_TAG}");
    let response = github_api(client, &tag_url).await?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        let latest = format!("https://api.github.com/repos/{OWNER}/{REPO}/releases/latest");
        return read_release_response(github_api(client, &latest).await?).await;
    }
    read_release_response(response).await
}

async fn github_api(client: &reqwest::Client, url: &str) -> Result<reqwest::Response> {
    ensure_trusted(url)?;
    client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .context("Couldn't reach GitHub. Check your connection and try again.")
}

async fn read_release_response(response: reqwest::Response) -> Result<String> {
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        bail!("No GitHub release is published yet.");
    }
    if status == reqwest::StatusCode::FORBIDDEN || status == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        bail!("GitHub rate-limited the update check. Try again in a little while.");
    }
    if !status.is_success() {
        bail!("GitHub returned {status} for the update check.");
    }
    response
        .text()
        .await
        .context("GitHub returned an unreadable release.")
}

async fn expected_sha256(client: &reqwest::Client, offer: &UpdateOffer) -> Result<String> {
    if let Some(sha) = &offer.sha256 {
        return Ok(sha.clone());
    }
    let Some(url) = &offer.sha256_url else {
        bail!("This GitHub release has no checksum, so it wasn't installed.");
    };
    ensure_trusted(url)?;
    let response = client
        .get(url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .context("Couldn't download the checksum.")?;
    if !response.status().is_success() {
        bail!("Couldn't download the checksum.");
    }
    let text = response
        .text()
        .await
        .context("Couldn't read the checksum.")?;
    find_bounded_hex(&text, 64).context("The published checksum was unreadable.")
}

async fn download_verified(
    client: &reqwest::Client,
    url: &str,
    expected: &str,
    path: &Path,
) -> Result<()> {
    let response = client
        .get(url)
        .timeout(Duration::from_secs(120))
        .send()
        .await
        .context("Couldn't download the GitHub build.")?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        bail!("The GitHub build is no longer available. Check again.");
    }
    if !response.status().is_success() {
        bail!("GitHub returned {} for the download.", response.status());
    }
    if let Some(length) = response.content_length()
        && length > MAX_UPDATE_BYTES as u64
    {
        bail!("The published build is larger than this updater will install.");
    }

    let mut file = tokio::fs::File::create(path)
        .await
        .context("Couldn't save the update on this PC.")?;
    let mut hasher = Sha256::new();
    let mut total = 0usize;
    let stream = response.bytes_stream();
    tokio::pin!(stream);
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.context("The download from GitHub was interrupted.")?;
        total = total.saturating_add(chunk.len());
        if total > MAX_UPDATE_BYTES {
            bail!("The published build is larger than this updater will install.");
        }
        hasher.update(&chunk);
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .context("Couldn't save the update on this PC.")?;
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .context("Couldn't save the update on this PC.")?;
    file.sync_all()
        .await
        .context("Couldn't save the update on this PC.")?;
    drop(file);

    let actual = hex::encode(hasher.finalize());
    if actual != expected {
        bail!("The download didn't match the published checksum.");
    }
    if total == 0 {
        bail!("The GitHub build was empty.");
    }
    Ok(())
}

fn replace_executable(staged: &Path, target: &Path) -> Result<()> {
    let backup = backup_path(target);
    if backup.exists() {
        std::fs::remove_file(&backup).with_context(|| {
            format!(
                "Couldn't remove the previous backup at {}.",
                backup.display()
            )
        })?;
    }
    std::fs::rename(target, &backup).context("Couldn't move the current program aside.")?;
    let copied = match std::fs::copy(staged, target) {
        Ok(bytes) => bytes,
        Err(err) => {
            restore_or_explain(target)?;
            return Err(err).context("Couldn't put the update in place.");
        }
    };
    if copied == 0 {
        restore_or_explain(target)?;
        bail!("The downloaded update was empty.");
    }
    let staged_len = std::fs::metadata(staged)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let new_len = std::fs::metadata(target)
        .map(|meta| meta.len())
        .unwrap_or(0);
    if staged_len != new_len {
        restore_or_explain(target)?;
        bail!("The update copy was incomplete, so the current program was restored.");
    }
    Ok(())
}

fn restore_or_explain(target: &Path) -> Result<()> {
    restore_backup(target)
        .context("The previous program could not be restored. Start the .old file next to YumBao.")
}

fn restore_backup(target: &Path) -> Result<()> {
    let backup = backup_path(target);
    if target.exists() {
        std::fs::remove_file(target).context("Couldn't restore the previous program.")?;
    }
    std::fs::rename(&backup, target).context("Couldn't restore the previous program.")?;
    Ok(())
}

fn ensure_can_replace(target: &Path) -> Result<()> {
    let Some(parent) = target.parent().filter(|path| !path.as_os_str().is_empty()) else {
        bail!(
            "YumBao can't write next to its own program. Move the app to a folder you can write to, or use View on GitHub."
        );
    };
    let probe = parent.join(format!(".yumyum-update-probe-{}", std::process::id()));
    std::fs::write(&probe, b"ok").context(
        "YumBao can't write next to its own program. Move the app to a folder you can write to, or use View on GitHub.",
    )?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

fn spawn_relaunch_helper(target: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        spawn_relaunch_helper_windows(target)
    }
    #[cfg(not(windows))]
    {
        let _ = target;
        bail!("Installing updates is supported on Windows.");
    }
}

#[cfg(windows)]
fn spawn_relaunch_helper_windows(target: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;

    let script = std::env::temp_dir().join(format!("yumyum-gg-update-{}.ps1", std::process::id()));
    std::fs::write(&script, RELAUNCH_SCRIPT).context("Couldn't write the restart helper.")?;
    let mut command = std::process::Command::new("powershell.exe");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&script)
        .arg("-WaitPid")
        .arg(std::process::id().to_string())
        .arg("-Target")
        .arg(target)
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    match command.spawn() {
        Ok(_) => Ok(()),
        Err(err) => {
            let _ = std::fs::remove_file(script);
            Err(err).context("Couldn't start the updater that finishes the install after restart.")
        }
    }
}

fn backup_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    target.with_file_name(name)
}

fn decide(local_sha: &str, dirty: bool, release: &ParsedRelease) -> UpdateOffer {
    let remote = release.commit.as_deref().unwrap_or("");
    let (status, summary) = if same_commit(local_sha, remote) {
        let short = short_sha(remote);
        if dirty {
            (
                UpdateStatus::UpToDate,
                format!("You're on the same GitHub commit · {short}, with local changes."),
            )
        } else {
            (
                UpdateStatus::UpToDate,
                format!("You're on the latest GitHub build · {short}."),
            )
        }
    } else if remote.is_empty() {
        (
            UpdateStatus::Available,
            "A GitHub build is available. Its commit couldn't be read, but you can still install it."
                .into(),
        )
    } else if local_sha.trim().is_empty() {
        (
            UpdateStatus::Available,
            format!(
                "A GitHub build is available ({}). This copy isn't stamped with a commit.",
                github_build_label(release)
            ),
        )
    } else {
        (
            UpdateStatus::Available,
            format!(
                "Update available · GitHub {} · this copy {}",
                github_build_label(release),
                short_sha(local_sha)
            ),
        )
    };
    UpdateOffer {
        status,
        summary,
        exe_url: release.exe_url.clone(),
        sha256: release.sha256.clone(),
        sha256_url: release.sha256_url.clone(),
        remote_commit: release.commit.clone(),
    }
}

fn github_build_label(release: &ParsedRelease) -> String {
    let short = release
        .commit
        .as_deref()
        .map(short_sha)
        .unwrap_or_else(|| "published build".into());
    match release.version.as_deref() {
        Some(version) if !version.is_empty() && version != env!("CARGO_PKG_VERSION") => {
            format!("{version} · {short}")
        }
        _ => short,
    }
}

fn parse_release_json(text: &str) -> Result<ParsedRelease> {
    let release: GhRelease = serde_json::from_str(text)
        .context("GitHub returned a release this version doesn't understand.")?;
    if release.draft {
        bail!("The GitHub release is still a draft.");
    }
    let body = release.body.unwrap_or_default();
    let marker = extract_marker(&body);
    let mut exe_url = None;
    let mut exe_size = None;
    let mut sha256_url = None;
    for asset in &release.assets {
        match asset.name.as_str() {
            "yumyum-gg.exe" => {
                exe_url = Some(asset.browser_download_url.clone());
                exe_size = asset.size;
            }
            "yumyum-gg.exe.sha256" => sha256_url = Some(asset.browser_download_url.clone()),
            _ => {}
        }
    }
    let exe_url = exe_url.context("The latest GitHub release has no Windows build yet.")?;
    if exe_url.is_empty() {
        bail!("The latest GitHub release has no Windows build yet.");
    }
    if let Some(size) = exe_size
        && size > MAX_UPDATE_BYTES as u64
    {
        bail!("The published build is larger than this updater will install.");
    }
    ensure_trusted(&exe_url)?;
    if let Some(url) = &sha256_url {
        ensure_trusted(url)?;
    }
    Ok(ParsedRelease {
        tag: release.tag_name,
        version: marker
            .as_ref()
            .and_then(|marker| normalize_version(marker.version.as_deref())),
        commit: resolve_commit(marker.as_ref(), &body, release.target_commitish.as_deref()),
        sha256: resolve_sha256(marker.as_ref(), &body),
        exe_url,
        sha256_url,
    })
}

fn resolve_commit(marker: Option<&Marker>, body: &str, target: Option<&str>) -> Option<String> {
    if let Some(commit) = marker.and_then(|marker| normalize_sha(marker.commit.as_deref())) {
        return Some(commit);
    }
    if let Some(commit) = find_bounded_hex(body, 40) {
        return Some(commit);
    }
    normalize_sha(target)
}

fn resolve_sha256(marker: Option<&Marker>, body: &str) -> Option<String> {
    if let Some(sha) = marker.and_then(|marker| normalize_sha256(marker.sha256.as_deref())) {
        return Some(sha);
    }
    find_bounded_hex(body, 64)
}

fn extract_marker(body: &str) -> Option<Marker> {
    let rest = body.split_once("yumyum-update:")?.1;
    let start = rest.find('{')?;
    let end = rest[start..].find('}')?;
    serde_json::from_str(&rest[start..start + end + 1]).ok()
}

fn ensure_trusted(url: &str) -> Result<()> {
    if trusted_download_url(url) {
        Ok(())
    } else {
        bail!("The published download URL isn't from GitHub.");
    }
}

fn trusted_download_url(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https" || parsed.port().is_some() {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    parsed.host_str().is_some_and(trusted_host)
}

fn trusted_host(host: &str) -> bool {
    matches!(
        host,
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    ) || host.ends_with(".githubusercontent.com")
}

fn normalize_sha(value: Option<&str>) -> Option<String> {
    let value = value?.trim().to_ascii_lowercase();
    (value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(value)
}

fn normalize_sha256(value: Option<&str>) -> Option<String> {
    value.and_then(|value| find_bounded_hex(value, 64))
}

fn normalize_version(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty()
        || value.len() > 32
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-'))
    {
        return None;
    }
    Some(value.to_string())
}

fn find_bounded_hex(text: &str, len: usize) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index + len <= bytes.len() {
        let window = &bytes[index..index + len];
        if window.iter().all(|byte| byte.is_ascii_hexdigit()) {
            let start_ok = index == 0 || !bytes[index - 1].is_ascii_hexdigit();
            let end = index + len;
            let end_ok = end == bytes.len() || !bytes[end].is_ascii_hexdigit();
            if start_ok && end_ok {
                return Some(text[index..end].to_ascii_lowercase());
            }
        }
        index += 1;
    }
    None
}

fn same_commit(local: &str, remote: &str) -> bool {
    let local = local.trim().to_ascii_lowercase();
    let remote = remote.trim().to_ascii_lowercase();
    if local.len() < 12
        || remote.len() < 12
        || !local.bytes().all(|byte| byte.is_ascii_hexdigit())
        || !remote.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return false;
    }
    if local.len() == remote.len() {
        return local == remote;
    }
    let (short, full) = if local.len() < remote.len() {
        (local.as_str(), remote.as_str())
    } else {
        (remote.as_str(), local.as_str())
    };
    full.starts_with(short)
}

pub(crate) fn short_sha(sha: &str) -> String {
    let sha = sha.trim();
    let end = sha.len().min(7);
    sha[..end].to_ascii_lowercase()
}

fn user_message(err: anyhow::Error) -> String {
    let detail = format!("{err:#}");
    tracing::info!(error = %detail, "github update failed");
    let message = err.to_string();
    if message.chars().count() <= 220 {
        message
    } else {
        let clipped: String = message.chars().take(220).collect();
        format!("{clipped}…")
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    target_commitish: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Deserialize)]
struct Marker {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    sha256: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "1111111111111111111111111111111111111111";
    const REMOTE: &str = "2222222222222222222222222222222222222222";
    const SHA256: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn release_json(body: &str, exe_url: &str, size: u64, draft: bool) -> String {
        format!(
            r#"{{
                "tag_name": "latest",
                "draft": {draft},
                "target_commitish": "main",
                "body": {body},
                "assets": [
                    {{
                        "name": "yumyum-gg.exe",
                        "browser_download_url": {exe_url},
                        "size": {size}
                    }},
                    {{
                        "name": "yumyum-gg.exe.sha256",
                        "browser_download_url": "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe.sha256",
                        "size": 80
                    }},
                    {{
                        "name": "yumyum-gg-windows-x64.zip",
                        "browser_download_url": "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg-windows-x64.zip",
                        "size": 80
                    }}
                ]
            }}"#,
            draft = if draft { "true" } else { "false" },
            body = serde_json::to_string(body).unwrap(),
            exe_url = serde_json::to_string(exe_url).unwrap(),
        )
    }

    fn ci_body(commit: &str, sha256: &str) -> String {
        format!(
            "yumyum-update: {{\"version\":\"0.1.0\",\"commit\":\"{commit}\",\"sha256\":\"{sha256}\"}}\nAutomated Windows x64 build from commit `{commit}` (`{short}`).\n\n### Checksum\n```\n{sha256}  yumyum-gg.exe\n```\n",
            short = &commit[..7],
        )
    }

    #[test]
    fn release_notes_keep_the_commit_separate_from_the_checksum() {
        let body = ci_body(REMOTE, SHA256);
        let parsed = parse_release_json(&release_json(
            &body,
            "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            4096,
            false,
        ))
        .unwrap();
        assert_eq!(parsed.commit.as_deref(), Some(REMOTE));
        assert_eq!(parsed.sha256.as_deref(), Some(SHA256));
        assert_eq!(parsed.version.as_deref(), Some("0.1.0"));
        assert!(parsed.sha256_url.is_some());
    }

    #[test]
    fn prose_notes_still_parse_when_the_marker_is_absent() {
        let body = format!(
            "Automated Windows x64 build from commit `{REMOTE}` (`2222222`).\n\n### Checksum\n```\n{SHA256}  yumyum-gg.exe\n```\n"
        );
        let parsed = parse_release_json(&release_json(
            &body,
            "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            4096,
            false,
        ))
        .unwrap();
        assert_eq!(parsed.commit.as_deref(), Some(REMOTE));
        assert_eq!(parsed.sha256.as_deref(), Some(SHA256));
        assert!(parsed.version.is_none());
    }

    #[test]
    fn marker_commit_wins_over_a_different_note() {
        let body = format!(
            "yumyum-update: {{\"commit\":\"{REMOTE}\",\"sha256\":\"{SHA256}\"}}\ncommit `{LOCAL}`"
        );
        let parsed = parse_release_json(&release_json(
            &body,
            "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            10,
            false,
        ))
        .unwrap();
        assert_eq!(parsed.commit.as_deref(), Some(REMOTE));
    }

    #[test]
    fn untrusted_or_incomplete_releases_are_refused() {
        let notes = ci_body(REMOTE, SHA256);
        let http = parse_release_json(&release_json(
            &notes,
            "http://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            10,
            false,
        ));
        assert!(http.unwrap_err().to_string().contains("isn't from GitHub"));

        let foreign = parse_release_json(&release_json(
            &notes,
            "https://evil.example/yumyum-gg.exe",
            10,
            false,
        ));
        assert!(foreign.is_err());

        let draft = parse_release_json(&release_json(
            &notes,
            "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            10,
            true,
        ));
        assert!(draft.unwrap_err().to_string().contains("draft"));

        let huge = parse_release_json(&release_json(
            &notes,
            "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            (MAX_UPDATE_BYTES as u64) + 1,
            false,
        ));
        assert!(huge.unwrap_err().to_string().contains("larger"));

        let missing =
            parse_release_json(r#"{"tag_name":"latest","draft":false,"assets":[],"body":""}"#);
        assert!(
            missing
                .unwrap_err()
                .to_string()
                .contains("no Windows build")
        );
    }

    #[test]
    fn decide_compares_commits_and_ignores_a_dirty_tree_on_the_same_commit() {
        let release = parse_release_json(&release_json(
            &ci_body(REMOTE, SHA256),
            "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            10,
            false,
        ))
        .unwrap();

        let same = decide(REMOTE, false, &release);
        assert_eq!(same.status, UpdateStatus::UpToDate);
        assert!(same.summary.contains("2222222"));
        assert!(!phase_can_install(&UpdatePhase::Ready(same)));

        let dirty = decide(REMOTE, true, &release);
        assert_eq!(dirty.status, UpdateStatus::UpToDate);
        assert!(dirty.summary.contains("local changes"));

        let newer = decide(LOCAL, true, &release);
        assert_eq!(newer.status, UpdateStatus::Available);
        assert_eq!(newer.remote_commit.as_deref(), Some(REMOTE));
        assert!(newer.summary.contains("1111111"));
        assert!(newer.summary.contains("2222222"));
        assert!(phase_can_install(&UpdatePhase::Ready(newer.clone())));
        assert!(phase_update_ready(&UpdatePhase::Failed {
            message: "network".into(),
            retry: Some(newer),
        }));

        let abbreviated = format!("{REMOTE}ff");
        assert!(!same_commit(LOCAL, REMOTE));
        assert!(same_commit(&REMOTE.to_ascii_uppercase(), REMOTE));
        assert!(same_commit(&REMOTE[..12], REMOTE));
        assert!(!same_commit(&REMOTE[..7], REMOTE));
        assert!(!same_commit(LOCAL, &abbreviated));
    }

    #[test]
    fn a_different_version_is_named_in_the_summary() {
        let body = format!(
            "yumyum-update: {{\"version\":\"9.9.9\",\"commit\":\"{REMOTE}\",\"sha256\":\"{SHA256}\"}}"
        );
        let release = parse_release_json(&release_json(
            &body,
            "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe",
            10,
            false,
        ))
        .unwrap();
        let offer = decide(LOCAL, false, &release);
        assert!(offer.summary.contains("9.9.9"));
        assert_eq!(offer.sha256.as_deref(), Some(SHA256));
    }

    #[test]
    fn relaunch_script_waits_for_this_process_before_starting_the_new_one() {
        let wait = RELAUNCH_SCRIPT.find("Wait-Process").unwrap();
        let start = RELAUNCH_SCRIPT.find("Start-Process").unwrap();
        assert!(wait < start);
        assert!(RELAUNCH_SCRIPT.contains("$WaitPid"));
        assert!(RELAUNCH_SCRIPT.contains(".old"));
    }

    #[test]
    fn replace_swaps_the_exe_and_restores_a_bad_copy() {
        let dir = std::env::temp_dir().join(format!("yumyum-update-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("yumyum-gg.exe");
        let staged = dir.join("staged.exe");
        std::fs::write(&target, b"old-bytes").unwrap();
        std::fs::write(&staged, b"new-bytes-ok").unwrap();

        replace_executable(&staged, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new-bytes-ok");
        assert_eq!(std::fs::read(backup_path(&target)).unwrap(), b"old-bytes");

        std::fs::write(&staged, b"").unwrap();
        std::fs::write(&target, b"current-bytes").unwrap();
        let error = replace_executable(&staged, &target).unwrap_err();
        assert!(error.to_string().contains("empty"));
        assert_eq!(std::fs::read(&target).unwrap(), b"current-bytes");
        assert!(!backup_path(&target).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_of_hello_matches_the_known_vector() {
        let digest = hex::encode(Sha256::digest(b"hello"));
        assert_eq!(
            digest,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    fn sample_offer(status: UpdateStatus) -> UpdateOffer {
        UpdateOffer {
            status,
            summary: "GitHub build".into(),
            exe_url: "https://github.com/ItsYuma/yumyum-gg/releases/download/latest/yumyum-gg.exe"
                .into(),
            sha256: None,
            sha256_url: None,
            remote_commit: Some("abc123".into()),
        }
    }

    #[test]
    fn update_checks_reject_busy_work_and_let_a_loud_check_preempt_a_quiet_one() {
        let mut state = UpdateState::default();
        assert!(matches!(state.phase(), UpdatePhase::Idle));
        let quiet = state.begin_check(true).expect("quiet check");
        assert_eq!(quiet, 1);
        assert!(state.begin_check(true).is_none());
        let loud = state.begin_check(false).expect("loud replaces quiet");
        assert_eq!(loud, 2);
        assert!(matches!(
            state.phase(),
            UpdatePhase::Checking { quiet: false }
        ));
        assert!(state.begin_check(false).is_none());
        assert!(state.begin_check(true).is_none());

        state.finish_check(quiet, Ok(sample_offer(UpdateStatus::Available)));
        assert!(
            matches!(state.phase(), UpdatePhase::Checking { quiet: false }),
            "stale quiet result must not clobber the loud check"
        );
        state.finish_check(loud, Err("offline".into()));
        assert!(matches!(
            state.phase(),
            UpdatePhase::Failed { retry: None, .. }
        ));

        let again = state.begin_check(true).expect("retry");
        assert!(!state.finish_check(loud, Err("late".into())));
        state.finish_check(again, Err("still offline".into()));
        assert!(matches!(state.phase(), UpdatePhase::Idle));

        let ready = state.begin_check(false).expect("check");
        state.finish_check(ready, Ok(sample_offer(UpdateStatus::UpToDate)));
        assert!(matches!(
            state.phase(),
            UpdatePhase::Ready(offer) if offer.status == UpdateStatus::UpToDate
        ));
    }

    #[test]
    fn downloads_ignore_stale_results_and_keep_a_retry_offer_on_failure() {
        let mut state = UpdateState::default();
        assert!(state.begin_download().is_none());
        let request = state.begin_check(false).expect("check");
        let available = sample_offer(UpdateStatus::Available);
        state.finish_check(request, Ok(available.clone()));
        let (download, offer) = state.begin_download().expect("download");
        assert_eq!(offer, available);
        assert!(state.begin_download().is_none());
        assert!(state.begin_check(false).is_none());
        assert!(matches!(
            state.finish_download(request, Ok(PathBuf::from("stale.exe"))),
            DownloadOutcome::Stale
        ));
        assert!(matches!(state.phase(), UpdatePhase::Downloading(_)));

        let path = PathBuf::from("yumyum-gg.exe");
        match state.finish_download(download, Ok(path.clone())) {
            DownloadOutcome::ReadyToInstall {
                path: staged,
                retry,
            } => {
                assert_eq!(staged, path);
                assert_eq!(retry.as_ref(), Some(&available));
                state.fail_relaunch("couldn't restart".into(), retry);
            }
            other => panic!("expected install path, got {other:?}"),
        }
        assert!(matches!(
            state.phase(),
            UpdatePhase::Failed { retry: Some(offer), .. } if offer.status == UpdateStatus::Available
        ));

        let (again, _) = state.begin_download().expect("retry download");
        assert!(matches!(
            state.finish_download(again, Err("disk full".into())),
            DownloadOutcome::Failed
        ));
        assert!(matches!(
            state.phase(),
            UpdatePhase::Failed { retry: Some(_), .. }
        ));

        state.note_error("manual".into());
        assert!(matches!(
            state.phase(),
            UpdatePhase::Failed { retry: Some(_), .. }
        ));
    }
}
