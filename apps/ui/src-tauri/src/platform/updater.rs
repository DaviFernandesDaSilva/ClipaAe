//! Update checks against ClipaAe's own GitHub releases.
//!
//! The check reads the latest release from the GitHub API for version
//! and notes. Installing uses the Tauri updater plugin: it downloads
//! the signed NSIS installer named by the release's `latest.json`,
//! verifies the minisign signature against the pubkey in
//! tauri.conf.json, installs silently and restarts the app. When the
//! signed channel is unavailable (older release without latest.json,
//! placeholder pubkey in a dev build), installing falls back to
//! opening the release download in the browser.
use std::sync::Mutex;
use tauri::{ipc::Channel, AppHandle, State};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;

const RELEASES_API: &str =
    "https://api.github.com/repos/DaviFernandesDaSilva/ClipaAe/releases/latest";
const RELEASES_PAGE: &str = "https://github.com/DaviFernandesDaSilva/ClipaAe/releases/latest";

#[derive(Default)]
pub struct UpdateState {
    download_url: Mutex<Option<String>>,
}

#[derive(serde::Serialize)]
pub struct AvailableUpdate {
    version: String,
    notes: Option<String>,
}

#[derive(Clone, serde::Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum UpdateProgress {
    Downloading {
        downloaded: usize,
        total: Option<u64>,
    },
    Preparing,
    Installing,
}

struct LatestRelease {
    version: String,
    notes: Option<String>,
    download_url: String,
}

/// Parse `1.2.3` (ignoring a leading `v` and any suffix) into a tuple.
fn parse_version(value: &str) -> Option<(u32, u32, u32)> {
    let core = value.trim().trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(c), Some(cur)) => c > cur,
        _ => false,
    }
}

fn parse_release(json: &serde_json::Value) -> Option<LatestRelease> {
    let tag = json.get("tag_name")?.as_str()?;
    let version = tag.trim().trim_start_matches('v').to_string();
    let notes = json
        .get("body")
        .and_then(|b| b.as_str())
        .map(|body| body.chars().take(1200).collect::<String>())
        .filter(|body| !body.trim().is_empty());
    let download_url = json
        .get("assets")
        .and_then(|a| a.as_array())
        .and_then(|assets| {
            assets.iter().find_map(|asset| {
                let name = asset.get("name")?.as_str()?;
                if name.to_ascii_lowercase().ends_with(".exe") {
                    asset
                        .get("browser_download_url")?
                        .as_str()
                        .map(str::to_string)
                } else {
                    None
                }
            })
        })
        .or_else(|| {
            json.get("html_url")
                .and_then(|u| u.as_str())
                .map(str::to_string)
        })?;
    Some(LatestRelease { version, notes, download_url })
}

fn fetch_latest_release() -> Result<LatestRelease, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build()
        .into();
    let mut response = agent
        .get(RELEASES_API)
        .header("User-Agent", "ClipaAe")
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Could not check for updates: {e}"))?;
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Could not read the update response: {e}"))?;
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("Unexpected update response: {e}"))?;
    parse_release(&json).ok_or_else(|| "No published ClipaAe release found yet.".to_string())
}

#[tauri::command]
pub async fn check_for_updates(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> Result<Option<AvailableUpdate>, String> {
    let _ = app;
    let current = env!("CARGO_PKG_VERSION");
    let release = tauri::async_runtime::spawn_blocking(fetch_latest_release)
        .await
        .map_err(|e| format!("Update check failed: {e}"))??;
    if is_newer(&release.version, current) {
        *state.download_url.lock().unwrap() = Some(release.download_url);
        Ok(Some(AvailableUpdate { version: release.version, notes: release.notes }))
    } else {
        Ok(None)
    }
}

/// Install the available update. Returns true when the signed
/// auto-install ran (the app restarts itself), false when it fell
/// back to opening the download in the browser.
#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    on_progress: Channel<UpdateProgress>,
) -> Result<bool, String> {
    // Hold the lifecycle update guard for the whole install: exports and
    // previews register with the lifecycle, so the guard keeps the update
    // from killing an export halfway (partial file, orphan ffmpeg holding
    // the bundled binary the installer must replace). It releases itself
    // on every path out of this command.
    let update_guard = crate::lifecycle::global().begin_update()?;
    match install_signed(&app, &on_progress, update_guard).await {
        Ok(()) => Ok(true),
        Err(reason) if is_signature_failure(&reason) => {
            // A signature mismatch is the one failure that must never
            // downgrade quietly to a manual installer download: the
            // bytes that arrived are not the bytes that were signed.
            crate::log_ui(&format!("Signed update rejected ({reason}); refusing the manual fallback"));
            Err(format!(
                "A atualização baixada não passou na verificação de assinatura e foi descartada. Não instala esse arquivo; baixa o instalador só da página oficial de releases do ClipaAe. Detalhe: {reason}"
            ))
        }
        Err(reason) => {
            crate::log_ui(&format!("Signed update unavailable ({reason}); opening the download page"));
            eprintln!("signed update unavailable ({reason}); opening the download page");
            let _ = on_progress.send(UpdateProgress::Preparing);
            let url = state
                .download_url
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| RELEASES_PAGE.to_string());
            app.opener()
                .open_url(url, None::<&str>)
                .map_err(|e| format!("Could not open the download page: {e}"))?;
            let _ = on_progress.send(UpdateProgress::Installing);
            Ok(false)
        }
    }
}

/// Whether an updater error reports a signature verification
/// failure (minisign mismatch), as opposed to a network or
/// availability problem the manual download can legitimately solve.
fn is_signature_failure(reason: &str) -> bool {
    let lower = reason.to_lowercase();
    lower.contains("signature") || lower.contains("minisign")
}

async fn install_signed(
    app: &AppHandle,
    on_progress: &Channel<UpdateProgress>,
    update_guard: crate::lifecycle::UpdateGuard,
) -> Result<(), String> {
    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "no signed update offered".to_string())?;
    // Download first, stop things later: the recorder used to be
    // stopped before the download, so a network failure left the app
    // running with the clipper dead until the next launch.
    let _ = on_progress.send(UpdateProgress::Preparing);
    let downloaded = std::sync::atomic::AtomicUsize::new(0);
    let progress = on_progress.clone();
    let bytes = update
        .download(
            |chunk, total| {
                let done = downloaded.fetch_add(chunk, std::sync::atomic::Ordering::Relaxed) + chunk;
                let _ = progress.send(UpdateProgress::Downloading {
                    downloaded: done,
                    total,
                });
            },
            || {
                let _ = on_progress.send(UpdateProgress::Installing);
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    // The installer replaces files the recorder and ffmpeg run from:
    // wait for running exports/previews, then stop the recorder. The
    // restarted app starts the clipper again when configured to.
    let update_guard = tauri::async_runtime::spawn_blocking(move || {
        update_guard.wait_for_jobs();
        update_guard
    })
    .await
    .map_err(|e| format!("Não foi possível preparar a atualização: {e}"))?;
    crate::stop_recorder_blocking();
    update.install(&bytes).map_err(|e| e.to_string())?;
    drop(update_guard);
    app.restart();
}

pub fn resume_after_update(app: &AppHandle) {
    let _ = app;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_comparison_handles_tags_and_suffixes() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("v1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("banana", "0.1.0"));
    }

    #[test]
    fn signature_failures_are_recognized() {
        assert!(is_signature_failure("signature verification failed"));
        assert!(is_signature_failure("Minisign signature mismatch"));
        assert!(!is_signature_failure("network error: connection reset"));
        assert!(!is_signature_failure("no signed update offered"));
    }

    #[test]
    fn release_parsing_picks_the_exe_asset() {
        let json = serde_json::json!({
            "tag_name": "v0.2.0",
            "body": "Novidades",
            "html_url": "https://github.com/DaviFernandesDaSilva/ClipaAe/releases/tag/v0.2.0",
            "assets": [
                { "name": "notes.txt", "browser_download_url": "https://example.com/notes.txt" },
                { "name": "ClipaAe_0.2.0_x64-setup.exe", "browser_download_url": "https://example.com/setup.exe" }
            ]
        });
        let release = parse_release(&json).unwrap();
        assert_eq!(release.version, "0.2.0");
        assert_eq!(release.download_url, "https://example.com/setup.exe");
        assert_eq!(release.notes.as_deref(), Some("Novidades"));
    }
}
