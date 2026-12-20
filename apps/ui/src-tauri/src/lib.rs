//! Tauri backend exposing ClipaAe recorder IPC, config/autostart, clip library, waveforms, and editor commands.
mod tray;
mod lifecycle;
#[cfg(target_os = "linux")]
#[path = "platform/linux_clipboard.rs"]
mod linux_clipboard;
#[cfg(any(windows, target_os = "macos"))]
#[path = "platform/updater.rs"]
mod updater;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "platform/portable/updater.rs"]
mod updater;
#[cfg(windows)]
#[path = "platform/windows/game_picker.rs"]
mod game_picker;
#[cfg(not(windows))]
#[path = "platform/portable/game_picker.rs"]
mod game_picker;

use encore_common::platform::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use encore_clipstore::{ClipQuery, ClipRecord, ClipStore};
use encore_common::autostart;
use encore_common::ipc::{self, AudioDeviceInfo, IpcRequest, IpcResponse, RecorderStatus};
use encore_common::{ffmpeg_path, Config};
use encore_editor::{
    build_montage, copy_file_to_clipboard, export_share_clip, export_vertical_9_16, trim_clip, TrimOpts,
    VerticalExportOpts,
};
use tauri::{ipc::Channel, AppHandle, Manager, State};


pub struct AppState {
    pub store: Arc<Mutex<ClipStore>>,
}

impl AppState {
    pub fn open() -> Result<Self, String> {
        let store = ClipStore::open_default()?;
        Ok(Self { store: Arc::new(Mutex::new(store)) })
    }
}

fn find_recorder_exe(resource_dir: Option<&Path>) -> Option<PathBuf> {
    encore_common::platform::recorder_path(resource_dir)
}

fn unique_output_path(dir: &Path, stem: &str, suffix: &str) -> PathBuf {
    let first = dir.join(format!("{stem}{suffix}.mp4"));
    if !first.exists() {
        return first;
    }
    for n in 2..=999 {
        let cand = dir.join(format!("{stem}{suffix}_{n}.mp4"));
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{stem}{suffix}_{}.mp4", now_unix()))
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn is_newer(a: &Path, than: &Path) -> bool {
    let ma = std::fs::metadata(a).and_then(|m| m.modified()).ok();
    let mb = std::fs::metadata(than).and_then(|m| m.modified()).ok();
    match (ma, mb) {
        (Some(ta), Some(tb)) => ta >= tb,
        _ => false,
    }
}

/// Lazily stream-copy individual AAC tracks into `.m4a` files so WebView2 can live-mute multi-track clips.
pub fn extract_track_audio_files(
    ffmpeg: &Path,
    clip_id: &str,
    src: &Path,
    tracks: u32,
    cache_dir: &Path,
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(cache_dir).map_err(|e| e.to_string())?;
    let count = tracks.min(3);
    let mut out = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let dst = cache_dir.join(format!("{clip_id}_t{idx}.m4a"));
        let valid = dst.exists()
            && std::fs::metadata(&dst).map(|m| m.len() > 0).unwrap_or(false)
            && is_newer(&dst, src);
        if !valid {
            let map_arg = format!("0:a:{idx}");
            let st = Command::new(ffmpeg)
                .args(["-y", "-v", "error", "-i"])
                .arg(src)
                .args(["-map", &map_arg, "-vn", "-c:a", "copy"])
                .arg(&dst)
                .background()
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("ffmpeg extract track {idx}: {e}"))?;
            if !st.success() {
                return Err(format!("ffmpeg failed extracting audio track {idx}"));
            }
        }
        out.push(dst.to_string_lossy().into_owned());
    }
    Ok(out)
}

async fn run_blocking<F, T>(f: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    let guard = lifecycle::global().begin_task()?;
    tauri::async_runtime::spawn_blocking(move || { let _guard = guard; f() })
        .await
        .map_err(|e| format!("task join error: {e}"))?
}

/// Explicit exports finish before the library exits. Read-only polling is not an exit blocker.
async fn run_export<F, T>(f: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String> + Send + 'static,
    T: Send + 'static,
{
    let guard = lifecycle::global().begin_export()?;
    tauri::async_runtime::spawn_blocking(move || { let _guard = guard; f() })
        .await.map_err(|e| format!("export task join error: {e}"))?
}

#[tauri::command]
async fn get_recorder_status() -> Option<RecorderStatus> {
    run_blocking(|| match ipc::send_request(&IpcRequest::GetStatus) {
        Ok(IpcResponse::Status(s)) => Ok(s),
        Ok(IpcResponse::Err(e)) => Err(e),
        _ => Err("offline".into()),
    })
    .await
    .ok()
}

/// Exit code the recorder's stall watchdog uses when the capture loop
/// stops answering (see recorder.rs). The interface relaunches the
/// recorder on this code only, never on a normal shutdown.
const RECORDER_WATCHDOG_EXIT: i32 = 75;

/// Allow at most 3 watchdog restarts in any 5-minute window, so a
/// recorder that hangs on every start cannot loop forever.
fn watchdog_restart_allowed() -> bool {
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
    static RESTARTS: AtomicU32 = AtomicU32::new(0);
    static WINDOW_START: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if now.saturating_sub(WINDOW_START.load(Ordering::Relaxed)) >= 300 {
        WINDOW_START.store(now, Ordering::Relaxed);
        RESTARTS.store(1, Ordering::Relaxed);
        return true;
    }
    RESTARTS.fetch_add(1, Ordering::Relaxed) < 3
}

pub fn launch_recorder_blocking(res_dir: Option<&Path>) -> Result<(), String> {
    launch_recorder_with_args(res_dir, &[])
}

fn launch_recorder_with_args(res_dir: Option<&Path>, args: &[&str]) -> Result<(), String> {
    if !encore_common::platform::capabilities().recording {
        return Err(encore_common::platform::RECORDING_UNAVAILABLE.into());
    }
    if let Ok(IpcResponse::Status(status)) = ipc::send_request(&IpcRequest::GetStatus) {
        // An elevated UI must not keep an unelevated recorder: it cannot
        // capture elevated games nor write into admin-created folders.
        // Replace it with an elevated child (it inherits our token). An
        // elevated recorder under a regular UI is kept as-is.
        #[cfg(windows)]
        let replace_recorder = !status.elevated && encore_common::processes::current_process_elevated();
        #[cfg(not(windows))]
        let replace_recorder = false;
        #[cfg(not(windows))]
        let _ = &status;
        if replace_recorder {
            stop_recorder_blocking();
        } else {
            let _ = ipc::send_request(&IpcRequest::SetTrayVisible(true));
            return Ok(());
        }
    }
    let exe = find_recorder_exe(res_dir)
        .ok_or_else(|| "Could not find the ClipaAe recorder helper".to_string())?;
    let log_path = Config::dir().join("recorder.log");
    let _ = std::fs::create_dir_all(Config::dir());
    rotate_log(&log_path);
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&log_path)
        .map_err(|e| format!("Cannot create recorder log: {e}"))?;
    #[cfg(target_os = "macos")]
    if let Some(bundle) = macos_permissions::recorder_bundle(&exe) {
        drop(log);
        return macos_permissions::launch_recorder_bundle(&bundle, &log_path);
    }
    let mut child = Command::new(&exe)
        .args(args)
        .background()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .map_err(|e| format!("Failed to start {}: {e}", exe.display()))?;
    for _ in 0..100 {
        if matches!(ipc::send_request(&IpcRequest::GetStatus), Ok(IpcResponse::Status(_))) {
            let res_dir_owned: Option<PathBuf> = res_dir.map(|p| p.to_path_buf());
            std::thread::spawn(move || {
                use std::io::Write;
                let exit = child.wait();
                let code = exit.as_ref().ok().and_then(|status| status.code());
                if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(&log_path) {
                    let _ = writeln!(log, "ClipaAe recorder process ended: {exit:?}");
                }
                if code == Some(RECORDER_WATCHDOG_EXIT) {
                    if watchdog_restart_allowed() {
                        if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(&log_path) {
                            let _ = writeln!(log, "Recorder watchdog exit; relaunching recorder");
                        }
                        if let Err(error) = launch_recorder_with_args(res_dir_owned.as_deref(), clipper_launch_args()) {
                            if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(&log_path) {
                                let _ = writeln!(log, "Recorder watchdog relaunch failed: {error}");
                            }
                        }
                    } else if let Ok(mut log) = std::fs::OpenOptions::new().append(true).open(&log_path) {
                        let _ = writeln!(log, "Recorder watchdog restart limit reached; not relaunching");
                    }
                }
            });
            return Ok(());
        }
        if let Ok(Some(exit_status)) = child.try_wait() {
            return Err(format!(
                "Recorder exited immediately (status {exit_status}). Details: {}", log_path.display()
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    Err(format!("Recorder launched but did not respond. Details: {}", log_path.display()))
}

/// Recorder arguments for a fresh launch, honoring the user's clipper preference.
fn clipper_launch_args() -> &'static [&'static str] {
    if Config::load().start_clipper_on_launch {
        &[]
    } else {
        &["--no-clipper"]
    }
}

/// Share copies under `Config/shares/` must outlive the copy
/// command (Discord/Explorer open the file later through CF_HDROP),
/// but nothing ever removed them, so the folder grew by one full
/// MP4 per share forever. Prune entries older than a week at
/// startup; a week is far beyond any clipboard consumer's reach.
fn prune_old_shares() {
    const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 60 * 60);
    let shares = Config::dir().join("shares");
    let Ok(entries) = std::fs::read_dir(&shares) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let expired = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|modified| share_expired(modified, now, MAX_AGE));
        if expired {
            let path = entry.path();
            if path.is_dir() {
                let _ = std::fs::remove_dir_all(&path);
            } else {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

fn share_expired(modified: SystemTime, now: SystemTime, max_age: std::time::Duration) -> bool {
    now.duration_since(modified).is_ok_and(|age| age > max_age)
}

/// Keep one previous generation of a log once it grows past 5 MiB.
fn rotate_log(path: &Path) {
    const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
    if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let old = path.with_extension("old.log");
        let _ = std::fs::rename(path, old);
    }
}

/// Format unix seconds as `YYYY-MM-DD HH:MM:SS UTC` without a date crate.
fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    // Civil-from-days (Howard Hinnant's algorithm), epoch 1970-01-01.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", tod / 3600, (tod % 3600) / 60, tod % 60)
}

fn now_stamp() -> String {
    utc_stamp(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
}

/// Append one line to the interface log kept next to the recorder log.
pub(crate) fn log_ui(message: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(Config::dir());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(Config::dir().join("ui.log")) {
        let _ = writeln!(f, "[{}] {message}", now_stamp());
    }
}

#[cfg(windows)]
fn windows_version() -> Option<String> {
    use windows::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ};
    use windows::core::{HSTRING, PCWSTR};
    unsafe {
        let mut key = HKEY::default();
        let subkey = HSTRING::from(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, PCWSTR(subkey.as_ptr()), None, KEY_READ, &mut key).is_err() {
            return None;
        }
        let read = |name: &str| -> Option<String> {
            let name = HSTRING::from(name);
            let mut len = 0u32;
            if RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, None, None, Some(&mut len)).is_err() {
                return None;
            }
            let mut buf = vec![0u16; (len as usize).div_ceil(2)];
            if RegQueryValueExW(key, PCWSTR(name.as_ptr()), None, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)).is_err() {
                return None;
            }
            while buf.last() == Some(&0) {
                buf.pop();
            }
            Some(String::from_utf16_lossy(&buf))
        };
        let product = read("ProductName").unwrap_or_else(|| "Windows".into());
        let display = read("DisplayVersion").unwrap_or_default();
        let build = read("CurrentBuildNumber").unwrap_or_default();
        let _ = RegCloseKey(key);
        Some(format!("{product} {display} (build {build})").trim().to_string())
    }
}

/// Bundle logs, config and system info into a zip the user can send for support.
#[tauri::command]
async fn export_diagnostics() -> Result<Option<String>, String> {
    run_blocking(|| {
        let stamp = now_stamp().replace(['-', ':', ' '], "").replace("UTC", "");
        let default_name = format!("clipaae-diagnostico-{}-{}.zip", &stamp[..8], &stamp[8..12]);
        let Some(path) = rfd::FileDialog::new()
            .set_title("Salvar diagnóstico do ClipaAe")
            .set_file_name(&default_name)
            .add_filter("ZIP", &["zip"])
            .save_file()
        else {
            return Ok(None);
        };
        write_diagnostics_zip(&path)?;
        log_ui(&format!("Diagnostics exported to {}", path.display()));
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
}

fn write_diagnostics_zip(path: &Path) -> Result<(), String> {
    use std::io::Write;
    let cfg = Config::load();
    let file = std::fs::File::create(path).map_err(|e| format!("Cannot create {}: {e}", path.display()))?;
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let mut system = String::new();
    system.push_str(&format!("ClipaAe {}
", env!("CARGO_PKG_VERSION")));
    system.push_str(&format!("Gerado em: {}
", now_stamp()));
    system.push_str(&format!("Sistema: {} {}
", std::env::consts::OS, std::env::consts::ARCH));
    #[cfg(windows)]
    if let Some(v) = windows_version() {
        system.push_str(&format!("Windows: {v}
"));
    }
    system.push_str(&format!("Modo de captura: {:?}
", cfg.mode));
    system.push_str(&format!("FPS: {} | Altura: {} | Buffer: {}s
", cfg.fps, cfg.height, cfg.buffer_secs));
    system.push_str(&format!("Atalho de clip: {} | Gravação: {}
", cfg.hotkey, cfg.recording_hotkey));
    system.push_str(&format!("Idioma: {:?} | Clipper ao abrir: {}
", cfg.language, cfg.start_clipper_on_launch));
    system.push_str(&format!("Pasta de clips: {}
", cfg.clips_dir.display()));
    zip.start_file("sistema.txt", options).map_err(|e| e.to_string())?;
    zip.write_all(system.as_bytes()).map_err(|e| e.to_string())?;

    for name in ["config.json", "recorder.log", "recorder.old.log", "ui.log"] {
        let p = Config::dir().join(name);
        if let Ok(bytes) = std::fs::read(&p) {
            zip.start_file(name, options).map_err(|e| e.to_string())?;
            zip.write_all(&bytes).map_err(|e| e.to_string())?;
        }
    }

    let mut listing = String::new();
    if let Ok(entries) = std::fs::read_dir(&cfg.clips_dir) {
        let mut rows: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let meta = e.metadata().ok()?;
                let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs();
                Some(format!("{} | {} bytes | {}", e.file_name().to_string_lossy(), meta.len(), utc_stamp(modified)))
            })
            .collect();
        rows.sort();
        listing = rows.join("\n");
    }
    zip.start_file("clips.txt", options).map_err(|e| e.to_string())?;
    zip.write_all(listing.as_bytes()).map_err(|e| e.to_string())?;

    let detection = match collect_detection_diagnostic() {
        Ok(text) => text,
        Err(error) => format!("Detection diagnostic collection failed: {error}\n"),
    };
    zip.start_file("deteccao.txt", options).map_err(|e| e.to_string())?;
    zip.write_all(detection.as_bytes()).map_err(|e| e.to_string())?;

    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// Copyable game-detection diagnostic: config header, the recorder's
/// per-window verdicts and audio routing (via IPC), and the game
/// picker's per-window verdicts. A partial failure still returns the
/// rest with a `[collection errors]` section; only a total failure
/// is an error, so the UI never copies a silently incomplete report.
#[cfg(windows)]
fn collect_detection_diagnostic() -> Result<String, String> {
    let cfg = Config::load();
    let mut out = String::new();
    out.push_str("ClipaAe detection diagnostic\n");
    out.push_str(&format!("app_version: {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("generated: {}\n", now_stamp()));
    out.push_str(&format!("mode: {:?}\n", cfg.mode));
    out.push_str(&format!("games_count: {}\n", cfg.games.len()));
    out.push_str(&format!(
        "cs2.exe in games: {}\n",
        encore_common::diagnostics::exe_in_games("cs2.exe", &cfg.games)
    ));
    out.push_str(&format!(
        "cs2.exe in ignored_games: {}\n",
        encore_common::diagnostics::exe_in_games("cs2.exe", &cfg.ignored_games)
    ));
    out.push_str(&format!("defaults_version: {}\n", cfg.defaults_version));

    let mut errors: Vec<String> = Vec::new();
    let recorder = match ipc::send_request(&IpcRequest::GetDetectionDiagnostic) {
        Ok(IpcResponse::DetectionDiagnostic(text)) => Some(text),
        Ok(IpcResponse::Err(e)) => {
            errors.push(format!("recorder: {e}"));
            None
        }
        Ok(_) => {
            errors.push("recorder: unexpected response".into());
            None
        }
        Err(e) => {
            errors.push(format!("recorder: {e}"));
            None
        }
    };
    let picker = match game_picker::detection_diagnostic(&cfg.games) {
        Ok(text) => Some(text),
        Err(e) => {
            errors.push(format!("game picker: {e}"));
            None
        }
    };
    if recorder.is_none() && picker.is_none() {
        return Err(format!(
            "Could not collect the detection diagnostic: {}",
            errors.join("; ")
        ));
    }
    if let Some(text) = recorder {
        out.push('\n');
        out.push_str(&text);
    }
    if let Some(text) = picker {
        out.push('\n');
        out.push_str(&text);
    }
    if !errors.is_empty() {
        out.push_str("\n[collection errors]\n");
        for error in &errors {
            out.push_str(&format!("- {error}\n"));
        }
    }
    Ok(out)
}

#[cfg(not(windows))]
fn collect_detection_diagnostic() -> Result<String, String> {
    Err("Detection diagnostics are only available on Windows".into())
}

#[tauri::command]
async fn get_detection_diagnostic() -> Result<String, String> {
    run_blocking(collect_detection_diagnostic).await
}

#[tauri::command]
fn reveal_config_dir() -> Result<(), String> {
    let _ = std::fs::create_dir_all(Config::dir());
    encore_common::platform::reveal_path(&Config::dir())
}

#[tauri::command]
async fn start_recorder(app: AppHandle) -> Result<(), String> {
    let _work = lifecycle::global().begin_export()?;
    let res_dir = app.path().resource_dir().ok();
    run_blocking(move || {
        launch_recorder_blocking(res_dir.as_deref())?;
        #[cfg(windows)]
        if matches!(ipc::send_request(&IpcRequest::GetStatus), Ok(IpcResponse::Status(s)) if s.clipper_enabled == Some(false)) {
            return recorder_control(IpcRequest::SetClipperEnabled(true));
        }
        Ok(())
    }).await
}

#[tauri::command]
async fn stop_recorder() -> Result<(), String> {
    run_blocking(|| {
        #[cfg(windows)]
        match ipc::send_request(&IpcRequest::GetStatus) {
            Ok(IpcResponse::Status(s)) if s.clipper_enabled.is_some() => {
                return recorder_control(IpcRequest::SetClipperEnabled(false));
            }
            Err(_) => return Ok(()),
            _ => {}
        }
        match ipc::send_request(&IpcRequest::Shutdown) {
            Ok(IpcResponse::Ok) | Err(_) => Ok(()),
            Ok(IpcResponse::Err(e)) => Err(e),
            _ => Err("unexpected response".into()),
        }
    })
    .await
}

#[cfg(windows)]
fn recorder_control(request: IpcRequest) -> Result<(), String> {
    match ipc::send_request(&request) {
        Ok(IpcResponse::Ok) => Ok(()),
        Ok(IpcResponse::Err(error)) => Err(error),
        Ok(_) => Err("Unexpected recorder response".into()),
        Err(error) => Err(format!("Could not contact the recorder: {error}")),
    }
}

#[tauri::command]
async fn trigger_save_clip() -> Result<(), String> {
    let _work = lifecycle::global().begin_export()?;
    run_blocking(|| match ipc::send_request(&IpcRequest::SaveClip) {
        Ok(IpcResponse::Ok) => Ok(()),
        Ok(IpcResponse::Err(e)) => Err(e),
        Err(e) => Err(format!("Recorder is offline: {e}")),
        _ => Err("unexpected response".into()),
    })
    .await
}

#[tauri::command]
async fn preview_clip_sound(sound: encore_common::ClipSound) -> Result<(), String> {
    #[cfg(windows)]
    {
        run_blocking(move || match ipc::send_request(&IpcRequest::PreviewClipSound(sound)) {
            Ok(IpcResponse::Ok) => Ok(()),
            Ok(IpcResponse::Err(e)) => Err(e),
            Err(e) => Err(format!("Recorder is offline: {e}")),
            _ => Err("unexpected response".into()),
        })
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = sound;
        Err("Clip sounds are only available on Windows".into())
    }
}

#[tauri::command]
async fn add_game_to_recorder(exe: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        run_blocking(move || match ipc::send_request(&IpcRequest::AddGame(exe)) {
            Ok(IpcResponse::Ok) => Ok(()),
            Ok(IpcResponse::Err(e)) => Err(e),
            Err(e) => Err(format!("Recorder is offline: {e}")),
            _ => Err("unexpected response".into()),
        })
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = exe;
        Err("Game detection prompts are only available on Windows".into())
    }
}

#[tauri::command]
async fn ignore_game_in_recorder(exe: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        run_blocking(move || match ipc::send_request(&IpcRequest::IgnoreGame(exe)) {
            Ok(IpcResponse::Ok) => Ok(()),
            Ok(IpcResponse::Err(e)) => Err(e),
            Err(e) => Err(format!("Recorder is offline: {e}")),
            _ => Err("unexpected response".into()),
        })
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = exe;
        Err("Game detection prompts are only available on Windows".into())
    }
}

/// Relaunch argument marking the elevated successor of an admin restart,
/// and the env var set when the user declined the startup UAC prompt (so
/// this process and anything it spawns does not ask again in a loop).
pub use encore_common::processes::{ADMIN_RELAUNCH_ARG, ADMIN_RELAUNCH_DECLINED_ENV};
/// Sentinel error the frontend translates into a calm "you cancelled" toast.
#[cfg(windows)]
const ADMIN_RESTART_CANCELLED: &str = "admin_restart_cancelled";

#[cfg(windows)]
fn has_admin_relaunch_arg() -> bool {
    std::env::args().any(|arg| arg == ADMIN_RELAUNCH_ARG)
}

/// Restart the whole app elevated. Already-elevated UI: only the recorder
/// is relaunched (the child inherits our token). Regular UI: relaunch
/// ourselves through UAC, then exit so the elevated instance can take the
/// single-instance mutex. Shared by the Tauri command and the recorder's
/// "restart-admin" wake command.
pub fn restart_as_administrator_internal(app: &AppHandle) -> Result<(), String> {
    #[cfg(windows)]
    {
        use encore_common::processes::{current_process_elevated, relaunch_as_administrator, AdminRelaunchError};
        if current_process_elevated() {
            stop_recorder_blocking();
            let res_dir = app.path().resource_dir().ok();
            return launch_recorder_with_args(res_dir.as_deref(), clipper_launch_args());
        }
        let exe = std::env::current_exe().map_err(|e| format!("Could not locate the ClipaAe executable: {e}"))?;
        match relaunch_as_administrator(&exe, &[ADMIN_RELAUNCH_ARG.to_string()]) {
            Ok(()) => {
                stop_recorder_blocking();
                app.exit(0);
                Ok(())
            }
            Err(AdminRelaunchError::Cancelled) => Err(ADMIN_RESTART_CANCELLED.into()),
            Err(AdminRelaunchError::Failed(message)) => Err(message),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = app;
        Err("Restarting as administrator is only available on Windows".into())
    }
}

#[tauri::command]
async fn restart_as_administrator(app: AppHandle) -> Result<(), String> {
    run_blocking(move || restart_as_administrator_internal(&app)).await
}

#[tauri::command]
async fn ignore_admin_game_in_recorder(ignore_key: String) -> Result<(), String> {
    #[cfg(windows)]
    {
        run_blocking(move || match ipc::send_request(&IpcRequest::IgnoreAdminGame(ignore_key)) {
            Ok(IpcResponse::Ok) => Ok(()),
            Ok(IpcResponse::Err(e)) => Err(e),
            Err(e) => Err(format!("Recorder is offline: {e}")),
            _ => Err("unexpected response".into()),
        })
        .await
    }
    #[cfg(not(windows))]
    {
        let _ = ignore_key;
        Err("Game detection prompts are only available on Windows".into())
    }
}

/// Honor "open as administrator" before taking the single-instance mutex:
/// relaunch elevated and exit, or continue regular when the user declines
/// the UAC prompt (marked so nothing asks again this session).
#[cfg(windows)]
fn maybe_relaunch_as_administrator_on_startup() {
    use encore_common::processes::{current_process_elevated, relaunch_as_administrator, AdminRelaunchError};
    if std::env::var_os(ADMIN_RELAUNCH_DECLINED_ENV).is_some() {
        return;
    }
    if !Config::load().open_as_administrator || current_process_elevated() || has_admin_relaunch_arg() {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        log_ui("Admin startup relaunch skipped: could not locate the ClipaAe executable");
        return;
    };
    match relaunch_as_administrator(&exe, &[ADMIN_RELAUNCH_ARG.to_string()]) {
        Ok(()) => std::process::exit(0),
        Err(AdminRelaunchError::Cancelled) => {
            std::env::set_var(ADMIN_RELAUNCH_DECLINED_ENV, "1");
            log_ui("Admin startup relaunch declined at UAC; continuing as a regular process");
        }
        Err(AdminRelaunchError::Failed(message)) => {
            eprintln!("Could not relaunch ClipaAe as administrator: {message}");
            log_ui(&format!("Admin startup relaunch failed: {message}; continuing as a regular process"));
        }
    }
}

#[tauri::command]
async fn preview_overlay() -> Result<(), String> {
    #[cfg(windows)]
    {
        run_blocking(move || match ipc::send_request(&IpcRequest::PreviewOverlay) {
            Ok(IpcResponse::Ok) => Ok(()),
            Ok(IpcResponse::Err(e)) => Err(e),
            Err(e) => Err(format!("Recorder is offline: {e}")),
            _ => Err("unexpected response".into()),
        })
        .await
    }
    #[cfg(not(windows))]
    {
        Err("The on-screen notice is only available on Windows".into())
    }
}

#[tauri::command]
async fn set_screen_recording(app: AppHandle, enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        let _work = lifecycle::global().begin_export()?;
        let res_dir = app.path().resource_dir().ok();
        run_blocking(move || {
            let request = if enabled {
                launch_recorder_with_args(res_dir.as_deref(), clipper_launch_args())?;
                IpcRequest::StartScreenRecording
            } else {
                IpcRequest::StopScreenRecording
            };
            recorder_control(request)
        }).await
    }
    #[cfg(not(windows))]
    {
        let _ = (app, enabled);
        Err("Manual screen recording is available on Windows".into())
    }
}

#[tauri::command]
async fn pause_screen_recording(paused: bool) -> Result<(), String> {
    #[cfg(windows)]
    return run_blocking(move || recorder_control(IpcRequest::PauseScreenRecording(paused))).await;
    #[cfg(not(windows))]
    { let _ = paused; Err("Manual screen recording is available on Windows".into()) }
}

#[tauri::command]
async fn list_audio_devices() -> Vec<AudioDeviceInfo> {
    run_blocking(|| match ipc::send_request(&IpcRequest::ListAudioDevices) {
        Ok(IpcResponse::AudioDevices(devs)) => Ok(devs),
        _ => {
            #[cfg(windows)]
            return Ok(ipc::list_audio_devices());
            #[cfg(unix)]
            {
                let value = encore_common::platform::native_query("audio_devices")?;
                serde_json::from_value(value["devices"].clone()).map_err(|e| e.to_string())
            }
        },
    })
    .await
    .unwrap_or_default()
}

#[tauri::command]
async fn list_audio_applications() -> Result<encore_common::processes::ApplicationAudioOptions, String> {
    run_blocking(|| Ok(encore_common::processes::application_audio_options())).await
}

#[tauri::command]
async fn list_capture_applications() -> Result<Vec<game_picker::CaptureApplication>, String> {
    run_blocking(game_picker::running_applications).await
}

#[tauri::command]
async fn pick_game_executable() -> Result<Option<String>, String> {
    run_blocking(|| {
        let dialog = rfd::FileDialog::new().set_title("Choose your game application");
        #[cfg(windows)]
        let dialog = dialog.add_filter("Windows game executable", &["exe"]);
        #[cfg(target_os = "macos")]
        let dialog = dialog.add_filter("macOS application", &["app"]);
        dialog.pick_file()
            .map(|path| game_picker::executable_filename(&path)).transpose()
    }).await
}

#[tauri::command]
async fn select_capture_source(app: AppHandle) -> Result<(), String> {
    #[cfg(unix)]
    return run_blocking(move || {
        launch_recorder_blocking(app.path().resource_dir().ok().as_deref())?;
        match ipc::send_request(&IpcRequest::Native(ipc::NativeCommand::SelectCaptureSource)) {
            Ok(IpcResponse::NativeData(value)) if value["error"].as_str().unwrap_or_default().is_empty() => Ok(()),
            Ok(IpcResponse::NativeData(value)) => Err(value["error"].as_str().unwrap_or("Could not select capture source").into()),
            Ok(IpcResponse::Err(error)) | Err(error) => Err(error),
            _ => Err("Unexpected recorder response".into()),
        }
    }).await;
    #[cfg(windows)]
    { let _ = app; Err("Use the running application picker on Windows".into()) }
}

#[tauri::command]
fn get_config() -> Config {
    let mut cfg = Config::load();
    cfg.start_with_windows = encore_common::platform::capabilities().autostart
        && (cfg.start_with_windows || autostart::is_autostart_enabled());
    cfg
}

#[tauri::command]
async fn save_config(app: AppHandle, mut cfg: Config) -> Result<(), String> {
    // Mic gain is clamped on save, mirroring the load-time clamp.
    cfg.mic_gain_percent = encore_common::clamp_mic_gain_percent(cfg.mic_gain_percent);
    if let Some(percent) = cfg.recording.mic_gain_percent {
        cfg.recording.mic_gain_percent = Some(encore_common::clamp_mic_gain_percent(percent));
    }
    if encore_common::platform::capabilities().recording {
        encore_common::validate_hotkey(&cfg.hotkey)?;
        #[cfg(windows)]
        cfg.validate_recording_shortcut()?;
        cfg.validate_audio()?;
    }
    let res_dir = app.path().resource_dir().ok();
    run_blocking(move || {
        let prev_cfg = Config::load();
        std::fs::create_dir_all(&cfg.clips_dir).map_err(|e| e.to_string())?;
        let target_exe = find_recorder_exe(res_dir.as_deref());
        let sync_startup = cfg.start_with_windows != prev_cfg.start_with_windows
            || (std::env::var_os("FLATPAK_ID").is_none() && (cfg.start_with_windows || autostart::is_autostart_enabled()));
        if encore_common::platform::capabilities().autostart && sync_startup {
            // Disabling only removes the registration; it must still work if the
            // helper went missing. Enabling must never fall back to the library UI.
            let exe = match target_exe.as_deref() {
                Some(exe) => exe,
                None if !cfg.start_with_windows => Path::new(""),
                None => return Err("Could not find the ClipaAe recorder helper for login startup".into()),
            };
            autostart::set_autostart(exe, cfg.start_with_windows)
                .map_err(|e| format!("Failed updating startup setting: {e}"))?;
        }
        cfg.save().map_err(|e| e.to_string())?;
        match ipc::send_request(&IpcRequest::ReloadConfig) {
            Ok(IpcResponse::Ok) | Err(_) => Ok(()),
            Ok(IpcResponse::Err(e)) => {
                let _ = prev_cfg.save();
                if let Some(exe) = target_exe.as_deref().filter(|_| encore_common::platform::capabilities().autostart) {
                    let _ = autostart::set_autostart(exe, prev_cfg.start_with_windows);
                }
                Err(e)
            }
            _ => Ok(()),
        }
    })
    .await
}

#[tauri::command]
async fn pick_clips_folder(current: Option<String>) -> Option<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut dlg = rfd::FileDialog::new().set_title("Select ClipaAe Clips Folder");
        if let Some(ref cur) = current {
            let p = Path::new(cur);
            if p.exists() {
                dlg = dlg.set_directory(p);
            }
        }
        dlg.pick_folder().map(|p| p.to_string_lossy().into_owned())
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
async fn sync_and_list_clips(state: State<'_, AppState>, query: ClipQuery) -> Result<Vec<ClipRecord>, String> {
    let store = state.store.clone();
    run_blocking(move || {
        let cfg = Config::load();
        let ff = ffmpeg_path();
        let guard = store.lock().map_err(|_| "store mutex poisoned".to_string())?;
        guard.sync_dir(&cfg.clips_dir, &ff)?;
        guard.list(&query)
    })
    .await
}

#[tauri::command]
async fn mark_clip_seen(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let store = state.store.clone();
    run_blocking(move || {
        store.lock().map_err(|_| "store mutex poisoned".to_string())?.set_seen(&id)
    })
    .await
}

#[tauri::command]
async fn mark_all_clips_seen(state: State<'_, AppState>) -> Result<(), String> {
    let store = state.store.clone();
    run_blocking(move || {
        store.lock().map_err(|_| "store mutex poisoned".to_string())?.mark_all_seen()
    })
    .await
}

#[tauri::command]
async fn toggle_favorite(state: State<'_, AppState>, id: String, favorite: bool) -> Result<(), String> {
    let store = state.store.clone();
    run_blocking(move || {
        store.lock().map_err(|_| "store mutex poisoned".to_string())?.set_favorite(&id, favorite)
    })
    .await
}

#[tauri::command]
async fn update_clip_details(
    state: State<'_, AppState>,
    id: String,
    title: String,
    tag: String,
    description: String,
) -> Result<(), String> {
    let store = state.store.clone();
    run_blocking(move || {
        store
            .lock()
            .map_err(|_| "store mutex poisoned".to_string())?
            .update_details(&id, &title, &tag, &description)
    })
    .await
}

#[tauri::command]
async fn delete_clip(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let store = state.store.clone();
    run_blocking(move || {
        store.lock().map_err(|_| "store mutex poisoned".to_string())?.delete(&id)
    })
    .await
}

#[tauri::command]
async fn get_clip_waveforms(state: State<'_, AppState>, id: String) -> Result<Vec<Vec<f32>>, String> {
    let store = state.store.clone();
    run_blocking(move || {
        let ff = ffmpeg_path();
        store.lock().map_err(|_| "store mutex poisoned".to_string())?.get_waveforms(&id, &ff)
    })
    .await
}

#[tauri::command]
async fn get_clip_audio_tracks(state: State<'_, AppState>, id: String) -> Result<Vec<String>, String> {
    let store = state.store.clone();
    run_blocking(move || {
        let rec = store.lock().map_err(|_| "store mutex poisoned".to_string())?.get(&id)?;
        if rec.audio_tracks <= 1 {
            return Ok(Vec::new());
        }
        let cache = Config::dir().join("waveforms");
        let ff = ffmpeg_path();
        extract_track_audio_files(&ff, &rec.id, Path::new(&rec.path), rec.audio_tracks, &cache)
    })
    .await
}

fn progress_sender(channel: Channel<u8>) -> impl Fn(u8) + Send {
    move |pct| {
        let _ = channel.send(pct);
    }
}

#[tauri::command]
async fn trim_clip_cmd(
    state: State<'_, AppState>,
    id: String,
    start_secs: f64,
    end_secs: f64,
    muted_tracks: Vec<bool>,
    track_volumes: Option<Vec<f64>>,
    on_progress: Channel<u8>,
) -> Result<ClipRecord, String> {
    let store = state.store.clone();
    let volumes = track_volumes.unwrap_or_default();
    let send_progress = progress_sender(on_progress);
    run_export(move || {
        let rec = store.lock().map_err(|_| "store mutex poisoned".to_string())?.get(&id)?;
        let src = PathBuf::from(&rec.path);
        let dir = src.parent().ok_or("invalid clip path")?;
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("Clip");
        let dst = unique_output_path(dir, stem, "_trim");
        let ff = ffmpeg_path();
        trim_clip(
            &ff,
            &src,
            &dst,
            &TrimOpts {
                start_secs,
                end_secs,
                audio_tracks: rec.audio_tracks,
                muted_tracks: &muted_tracks,
                track_volumes: &volumes,
                target_bytes: 0,
            },
            &send_progress,
        )?;

        let cfg = Config::load();
        let guard = store.lock().map_err(|_| "store mutex poisoned".to_string())?;
        guard.sync_dir(&cfg.clips_dir, &ff)?;
        let created = guard
            .list(&ClipQuery::default())?
            .into_iter()
            .find(|c| c.path == dst.to_string_lossy())
            .ok_or_else(|| "Trimmed clip created but not indexed".to_string())?;
        let _ = guard.update_details(&created.id, &format!("{} (Trim)", rec.title), &rec.tag, &rec.description);
        guard.get(&created.id)
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Keep the existing flat Tauri command arguments compatible.
async fn export_vertical_cmd(
    state: State<'_, AppState>,
    id: String,
    blur_bg: bool,
    crop: Option<[f64; 4]>,
    start_secs: Option<f64>,
    end_secs: Option<f64>,
    muted_tracks: Vec<bool>,
    track_volumes: Option<Vec<f64>>,
    on_progress: Channel<u8>,
) -> Result<ClipRecord, String> {
    let store = state.store.clone();
    let volumes = track_volumes.unwrap_or_default();
    let send_progress = progress_sender(on_progress);
    run_export(move || {
        let rec = store.lock().map_err(|_| "store mutex poisoned".to_string())?.get(&id)?;
        let src = PathBuf::from(&rec.path);
        let dir = src.parent().ok_or("invalid clip path")?;
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("Clip");
        let dst = unique_output_path(dir, stem, if crop.is_some() { "_crop" } else { "_9x16" });
        let ff = ffmpeg_path();
        let total_secs = match (start_secs, end_secs) {
            (Some(start), Some(end)) if end > start => end - start,
            _ => rec.duration_ms as f64 / 1000.0,
        };
        export_vertical_9_16(
            &ff,
            &src,
            &dst,
            total_secs,
            &send_progress,
            &VerticalExportOpts {
                blur_bg,
                crop,
                start_secs,
                end_secs,
                audio_tracks: rec.audio_tracks,
                muted_tracks: &muted_tracks,
                track_volumes: &volumes,
            },
        )?;

        let cfg = Config::load();
        let guard = store.lock().map_err(|_| "store mutex poisoned".to_string())?;
        guard.sync_dir(&cfg.clips_dir, &ff)?;
        let created = guard
            .list(&ClipQuery::default())?
            .into_iter()
            .find(|c| c.path == dst.to_string_lossy())
            .ok_or_else(|| "Vertical export created but not indexed".to_string())?;
        let _ = guard.update_details(&created.id, &format!("{} ({})", rec.title, if crop.is_some() { "Crop" } else { "9:16" }), &rec.tag, &rec.description);
        guard.get(&created.id)
    })
    .await
}

#[tauri::command]
async fn build_montage_cmd(
    state: State<'_, AppState>,
    ids: Vec<String>,
    title: String,
    on_progress: Channel<u8>,
) -> Result<ClipRecord, String> {
    let store = state.store.clone();
    let send_progress = progress_sender(on_progress);
    run_export(move || {
        let (inputs, total_secs): (Vec<PathBuf>, f64) = {
            let guard = store.lock().map_err(|_| "store mutex poisoned".to_string())?;
            let records = ids
                .iter()
                .map(|id| guard.get(id))
                .collect::<Result<Vec<_>, _>>()?;
            let total = records.iter().map(|r| r.duration_ms as f64 / 1000.0).sum();
            (records.into_iter().map(|r| PathBuf::from(r.path)).collect(), total)
        };
        let cfg = Config::load();
        let stem = format!("ClipaAe_Montage_{}", now_unix());
        let dst = unique_output_path(&cfg.clips_dir, &stem, "");
        let ff = ffmpeg_path();
        build_montage(&ff, &inputs, &dst, total_secs, &send_progress)?;

        let guard = store.lock().map_err(|_| "store mutex poisoned".to_string())?;
        guard.sync_dir(&cfg.clips_dir, &ff)?;
        let created = guard
            .list(&ClipQuery::default())?
            .into_iter()
            .find(|c| c.path == dst.to_string_lossy())
            .ok_or_else(|| "Montage created but not indexed".to_string())?;
        let final_title = if title.trim().is_empty() { "Highlight Montage" } else { title.trim() };
        let _ = guard.update_details(&created.id, final_title, "Montage", "");
        guard.get(&created.id)
    })
    .await
}

#[tauri::command]
async fn copy_clip_to_clipboard(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    start_secs: Option<f64>,
    end_secs: Option<f64>,
    muted_tracks: Option<Vec<bool>>,
    track_volumes: Option<Vec<f64>>,
    on_progress: Channel<u8>,
) -> Result<u64, String> {
    let store = state.store.clone();
    let send_progress = progress_sender(on_progress);
    let target_bytes = Config::load().share_target_mb as u64 * 1_000_000;
    run_export(move || {
        let rec = store.lock().map_err(|_| "store mutex poisoned".to_string())?.get(&id)?;
        let src = PathBuf::from(&rec.path);
        // Keep successful exports on disk after exit: CF_HDROP references the
        // file itself, and Discord/Explorer may open it well after this command.
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
        let dir = Config::dir().join("shares").join(format!("{}_{nonce}", rec.id));
        let dst = dir.join(src.file_name().ok_or("invalid clip path")?);
        let muted = muted_tracks.unwrap_or_default();
        let volumes = track_volumes.unwrap_or_default();
        let result = export_share_clip(
            &ffmpeg_path(), &src, &dst,
            &TrimOpts {
                start_secs: start_secs.unwrap_or(0.0),
                end_secs: end_secs.unwrap_or(rec.duration_ms as f64 / 1000.0),
                audio_tracks: rec.audio_tracks,
                muted_tracks: &muted,
                track_volumes: &volumes,
                target_bytes,
            },
            &send_progress,
        ).and_then(|path| {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            copy_shared_file(&app, &path).map(|()| size)
        });
        if result.is_err() {
            let _ = std::fs::remove_file(&dst);
            let _ = std::fs::remove_dir(&dir);
        }
        result
    }).await
}

fn copy_shared_file(app: &AppHandle, path: &Path) -> Result<(), String> {
    #[cfg(not(target_os = "linux"))]
    { let _ = app; copy_file_to_clipboard(path) }
    #[cfg(target_os = "linux")]
    {
        let prepared = linux_clipboard::Prepared::new(path)?;
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        app.run_on_main_thread(move || { let _ = sender.send(prepared.copy()); }).map_err(|e| e.to_string())?;
        receiver.recv_timeout(std::time::Duration::from_secs(15)).map_err(|_| "Desktop clipboard did not respond".to_string())?
    }
}

#[tauri::command]
fn reveal_in_explorer(path: String) -> Result<(), String> {
    encore_common::platform::reveal_path(Path::new(&path))
}

#[cfg(target_os = "macos")]
mod macos_permissions;

/// macOS privacy permissions are owned by the recorder bundle, so every query and
/// request goes through the running recorder rather than the library process.
#[tauri::command]
async fn get_macos_permissions(app: AppHandle) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "macos")]
    {
        let res_dir = app.path().resource_dir().ok();
        return run_blocking(move || macos_permissions::status(res_dir.as_deref())).await;
    }
    #[cfg(not(target_os = "macos"))]
    { let _ = app; Err("Permissions are managed by the operating system on this platform".into()) }
}

#[tauri::command]
async fn request_macos_permission(app: AppHandle, kind: String) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "macos")]
    {
        let res_dir = app.path().resource_dir().ok();
        return run_blocking(move || macos_permissions::request(res_dir.as_deref(), &kind)).await;
    }
    #[cfg(not(target_os = "macos"))]
    { let _ = (app, kind); Err("Permissions are managed by the operating system on this platform".into()) }
}

#[tauri::command]
fn open_macos_privacy_settings(kind: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    return macos_permissions::open_settings(&kind);
    #[cfg(not(target_os = "macos"))]
    { let _ = kind; Err("Privacy settings are only available on macOS".into()) }
}

#[tauri::command]
async fn reset_macos_permissions(app: AppHandle) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "macos")]
    {
        let _work = lifecycle::global().begin_export()?;
        let res_dir = app.path().resource_dir().ok();
        return run_blocking(move || macos_permissions::reset(res_dir.as_deref())).await;
    }
    #[cfg(not(target_os = "macos"))]
    { let _ = app; Err("Permissions are managed by the operating system on this platform".into()) }
}

#[tauri::command]
async fn restart_recorder(app: AppHandle) -> Result<(), String> {
    let _work = lifecycle::global().begin_export()?;
    let res_dir = app.path().resource_dir().ok();
    run_blocking(move || {
        stop_recorder_blocking();
        launch_recorder_blocking(res_dir.as_deref())
    }).await
}

/// Ask a running recorder to exit and wait until its IPC endpoint disappears.
pub fn stop_recorder_blocking() {
    if !matches!(ipc::send_request(&IpcRequest::Shutdown), Ok(IpcResponse::Ok)) { return; }
    for _ in 0..100 {
        if ipc::send_request(&IpcRequest::GetStatus).is_err() { return; }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

#[tauri::command]
fn get_platform_capabilities() -> encore_common::platform::PlatformCapabilities {
    encore_common::platform::capabilities()
}

#[cfg(windows)]
const APP_ICO: &[u8] = include_bytes!("../icons/icon.ico");

/// Select the PNG/DIB slice inside an `.ico` payload whose dimension best matches `target_px`.
#[cfg(windows)]
fn pick_ico_entry(ico: &[u8], target_px: u32) -> Option<&[u8]> {
    if ico.len() < 6 || u16::from_le_bytes([ico[0], ico[1]]) != 0 || u16::from_le_bytes([ico[2], ico[3]]) != 1 {
        return None;
    }
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut best: Option<(u32, u32, &[u8])> = None;
    for i in 0..count {
        let off = 6 + i * 16;
        if off + 16 > ico.len() {
            break;
        }
        let w = if ico[off] == 0 { 256 } else { ico[off] as u32 };
        let size = u32::from_le_bytes([ico[off + 8], ico[off + 9], ico[off + 10], ico[off + 11]]) as usize;
        let data_off = u32::from_le_bytes([ico[off + 12], ico[off + 13], ico[off + 14], ico[off + 15]]) as usize;
        if data_off.saturating_add(size) > ico.len() {
            continue;
        }
        let slice = &ico[data_off..data_off + size];
        let diff = w.abs_diff(target_px);
        let prefer_upscale_penalty = u32::from(w < target_px);
        match best {
            Some((bd, bp, _)) if (prefer_upscale_penalty, diff) >= (bp, bd) => {}
            _ => best = Some((diff, prefer_upscale_penalty, slice)),
        }
    }
    best.map(|(_, _, s)| s)
}

#[cfg(windows)]
fn apply_windows_taskbar_icon(app: &AppHandle) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, GetSystemMetrics, SendMessageW, ICON_BIG, ICON_SMALL,
        LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON, WM_SETICON,
    };

    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    let Ok(raw_hwnd) = win.hwnd() else {
        return;
    };
    let hwnd = HWND(raw_hwnd.0);
    unsafe {
        let big_w = GetSystemMetrics(SM_CXICON).max(32);
        let big_h = GetSystemMetrics(SM_CYICON).max(32);
        if let Some(bytes) = pick_ico_entry(APP_ICO, big_w as u32) {
            if let Ok(hicon) = CreateIconFromResourceEx(bytes, true, 0x0003_0000, big_w, big_h, LR_DEFAULTCOLOR) {
                let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_BIG as usize)), Some(LPARAM(hicon.0 as isize)));
            }
        }
        let sm_w = GetSystemMetrics(SM_CXSMICON).max(16);
        let sm_h = GetSystemMetrics(SM_CYSMICON).max(16);
        if let Some(bytes) = pick_ico_entry(APP_ICO, sm_w as u32) {
            if let Ok(hicon) = CreateIconFromResourceEx(bytes, true, 0x0003_0000, sm_w, sm_h, LR_DEFAULTCOLOR) {
                let _ = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(ICON_SMALL as usize)), Some(LPARAM(hicon.0 as isize)));
            }
        }
    }
}

/// Open the clip library database without dying silently: an
/// unreadable database (corruption, mixed-elevation permissions,
/// full disk) used to panic before any window existed, so the app
/// simply did not open. Quarantine the bad files and retry once —
/// the library rebuilds from the clips folder — and only give up
/// with a visible dialog naming the problem.
fn open_app_state_or_report() -> AppState {
    match AppState::open() {
        Ok(state) => state,
        Err(first_error) => {
            log_ui(&format!("Clip database failed to open: {first_error}"));
            let quarantined = quarantine_clip_database();
            match AppState::open() {
                Ok(state) => {
                    log_ui("Clip database rebuilt after quarantine");
                    let backup_note = quarantined
                        .map(|path| format!("\n\nO banco antigo foi guardado em:\n{}", path.display()))
                        .unwrap_or_default();
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Warning)
                        .set_title("Biblioteca de clips reconstruída")
                        .set_description(format!(
                            "O banco da biblioteca estava ilegível ({first_error}) e o ClipaAe reconstruiu ele a partir da pasta de clips. Teus arquivos de clip e configurações estão intactos; favoritos e títulos editados podem ter voltado ao padrão.{backup_note}"
                        ))
                        .show();
                    state
                }
                Err(second_error) => {
                    log_ui(&format!("Clip database still failing after quarantine: {second_error}"));
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Error)
                        .set_title("ClipaAe não conseguiu abrir a biblioteca")
                        .set_description(format!(
                            "Não foi possível abrir o banco da biblioteca de clips.\n\nDetalhe: {second_error}\n\nConfere se a pasta {} está acessível e com espaço livre, ou reinicia o ClipaAe como administrador se ele já rodou elevado antes.",
                            Config::dir().display()
                        ))
                        .show();
                    std::process::exit(1);
                }
            }
        }
    }
}

/// Move `clipaae.db` (and its WAL sidecars) aside with a timestamped
/// suffix so a fresh database can take its place. Returns the
/// quarantined database path when the move happened.
fn quarantine_clip_database() -> Option<PathBuf> {
    let dir = Config::dir();
    let db = dir.join("clipaae.db");
    if !db.exists() {
        return None;
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let quarantined = dir.join(format!("clipaae.db.corrompido-{stamp}"));
    std::fs::rename(&db, &quarantined).ok()?;
    for suffix in ["-wal", "-shm"] {
        let sidecar = dir.join(format!("clipaae.db{suffix}"));
        if sidecar.exists() {
            let _ = std::fs::rename(&sidecar, dir.join(format!("clipaae.db.corrompido-{stamp}{suffix}")));
        }
    }
    Some(quarantined)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    maybe_relaunch_as_administrator_on_startup();
    let Some(_instance_guard) = tray::acquire_single_instance() else {
        return;
    };
    let state = open_app_state_or_report();
    let builder = tauri::Builder::default();
    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(updater::UpdateState::default())
        .manage(state)
        .setup(move |app| {
            if let Ok(resources) = app.path().resource_dir() {
                encore_common::platform::set_resource_dir(resources);
            }
            #[cfg(windows)]
            {
                apply_windows_taskbar_icon(app.handle());
                // Repair registrations from earlier builds (verbatim/stale resource
                // paths) without changing Windows' separate Startup Apps approval.
                if Config::load().start_with_windows {
                    let resources = app.path().resource_dir().ok();
                    if let Some(exe) = find_recorder_exe(resources.as_deref()) {
                        if let Err(error) = autostart::set_autostart(&exe, true) {
                            eprintln!("Could not repair recorder login startup: {error}");
                        }
                    }
                }
            }
            tray::start_wake_listener(app.handle().clone());
            // Restore an older recorder's hidden tray as well. This is not needed for
            // newly launched recorders, which always start with their own visible icon.
            let handle = app.handle().clone();
            let startup = lifecycle::global().begin_task()?;
            tauri::async_runtime::spawn_blocking(move || {
                let _startup = startup;
                updater::resume_after_update(&handle);
                rotate_log(&Config::dir().join("ui.log"));
                prune_old_shares();
                log_ui("ClipaAe interface started");
                #[cfg(windows)]
                {
                    let cfg = Config::load();
                    match launch_recorder_with_args(handle.path().resource_dir().ok().as_deref(), clipper_launch_args()) {
                        Ok(()) => {
                            log_ui("Recorder ready");
                            if cfg.start_clipper_on_launch
                                && matches!(ipc::send_request(&IpcRequest::GetStatus), Ok(IpcResponse::Status(s)) if s.clipper_enabled == Some(false))
                            {
                                let _ = ipc::send_request(&IpcRequest::SetClipperEnabled(true));
                            }
                        }
                        Err(error) => {
                            eprintln!("Could not start recording shortcut service: {error}");
                            log_ui(&format!("Recorder failed to start: {error}"));
                        }
                    }
                }
                let _ = ipc::send_request(&IpcRequest::SetTrayVisible(true));
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    // Closing the library counts as having seen the new
                    // clips: their badges do not come back next launch.
                    if let Some(state) = window.app_handle().try_state::<AppState>() {
                        if let Ok(store) = state.store.lock() {
                            let _ = store.mark_all_seen();
                        }
                    }
                    tray::close_library(window.app_handle());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            updater::check_for_updates,
            updater::install_update,
            get_recorder_status,
            start_recorder,
            stop_recorder,
            trigger_save_clip,
            preview_clip_sound,
            preview_overlay,
            add_game_to_recorder,
            ignore_game_in_recorder,
            restart_as_administrator,
            ignore_admin_game_in_recorder,
            set_screen_recording,
            pause_screen_recording,
            list_audio_devices,
            list_audio_applications,
            list_capture_applications,
            select_capture_source,
            pick_game_executable,
            get_platform_capabilities,
            get_macos_permissions,
            request_macos_permission,
            open_macos_privacy_settings,
            reset_macos_permissions,
            restart_recorder,
            get_config,
            save_config,
            pick_clips_folder,
            sync_and_list_clips,
            toggle_favorite,
            mark_clip_seen,
            mark_all_clips_seen,
            update_clip_details,
            delete_clip,
            get_clip_waveforms,
            get_clip_audio_tracks,
            trim_clip_cmd,
            export_vertical_cmd,
            build_montage_cmd,
            copy_clip_to_clipboard,
            reveal_in_explorer,
            export_diagnostics,
            get_detection_diagnostic,
            reveal_config_dir,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ClipaAe application");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ffmpeg() -> PathBuf { encore_common::ffmpeg_path() }

    #[test]
    fn share_pruning_expires_only_old_entries() {
        let now = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10 * 24 * 60 * 60);
        let max_age = std::time::Duration::from_secs(7 * 24 * 60 * 60);
        let fresh = now - std::time::Duration::from_secs(60);
        let old = now - std::time::Duration::from_secs(8 * 24 * 60 * 60);
        assert!(!share_expired(fresh, now, max_age));
        assert!(share_expired(old, now, max_age));
        // A clock set backwards never expires a share early.
        assert!(!share_expired(now + std::time::Duration::from_secs(60), now, max_age));
    }

    #[test]
    fn unique_output_path_avoids_collisions() {
        let dir = std::env::temp_dir().join(format!("encore_ui_path_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let p1 = unique_output_path(&dir, "Valorant", "_trim");
        assert_eq!(p1.file_name().unwrap(), "Valorant_trim.mp4");
        std::fs::write(&p1, b"x").unwrap();

        let p2 = unique_output_path(&dir, "Valorant", "_trim");
        assert_eq!(p2.file_name().unwrap(), "Valorant_trim_2.mp4");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_three_m4a_tracks_for_editor_preview() {
        let ff = test_ffmpeg();
        let dir = std::env::temp_dir().join(format!("encore_ui_tracks_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let src = dir.join("multi.mp4");
        let st = Command::new(&ff)
            .args([
                "-y", "-v", "error",
                "-f", "lavfi", "-i", "color=c=black:s=320x240:r=30:d=1",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
                "-f", "lavfi", "-i", "sine=frequency=660:duration=1",
                "-f", "lavfi", "-i", "sine=frequency=880:duration=1",
                "-map", "0:v", "-map", "1:a", "-map", "2:a", "-map", "3:a",
                "-c:v", "libx264", "-c:a", "aac",
            ])
            .arg(&src)
            .status()
            .unwrap();
        assert!(st.success());

        let cache = dir.join("cache");
        let files = extract_track_audio_files(&ff, "clip_abc", &src, 3, &cache).unwrap();
        assert_eq!(files.len(), 3);
        for f in files {
            assert!(Path::new(&f).exists());
            assert!(std::fs::metadata(&f).unwrap().len() > 200);
        }

        // Audio endpoint availability belongs to capture integration tests, not media extraction.
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(windows)]
    fn app_ico_builds_taskbar_and_small_hicons() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateIconFromResourceEx, DestroyIcon, LR_DEFAULTCOLOR,
        };
        for px in [16u32, 32, 48, 64] {
            let bytes = pick_ico_entry(APP_ICO, px).expect("ico entry");
            let icon = unsafe {
                CreateIconFromResourceEx(bytes, true, 0x0003_0000, px as i32, px as i32, LR_DEFAULTCOLOR)
            }
            .expect("hicon");
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
    }
}
