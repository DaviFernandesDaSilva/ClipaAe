//! Shared platform services. Capture backends report their own capabilities.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub const RECORDING_UNAVAILABLE: &str = "Recording is not available in this platform preview yet. You can browse, edit and export existing clips.";

#[derive(Debug, serde::Serialize)]
pub struct PlatformCapabilities {
    pub os: &'static str,
    pub recording: bool,
    pub application_audio: bool,
    pub autostart: bool,
    pub updates: bool,
    pub portal_capture: bool,
    /// The recorder can announce finished saves with a system notification.
    pub clip_notifications: bool,
}

pub fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        os: std::env::consts::OS,
        recording: cfg!(windows) || native_runtime().is_some(),
        application_audio: crate::processes::application_loopback_supported(),
        autostart: cfg!(windows) || native_runtime().is_some(),
        updates: updates_supported(),
        portal_capture: cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some(),
        // Windows announces saves from the recorder's tray icon. macOS and Linux
        // need their own notification backends before this can turn on there.
        clip_notifications: cfg!(windows),
    }
}

/// Windows and stable Apple Silicon macOS releases share the signed production feed.
/// macOS betas, Linux and Flatpak are updated by download page or package manager.
fn updates_supported() -> bool {
    cfg!(windows) || (cfg!(target_os = "macos") && is_stable_version(env!("CARGO_PKG_VERSION")))
}

fn is_stable_version(version: &str) -> bool {
    !version.contains('-')
}

pub fn config_dir() -> PathBuf {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(windows))]
    let base = dirs::config_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default());
    let dir = base.join("ClipaAe");
    migrate_legacy_config_dir(&base.join("Encore"), &dir);
    dir
}

/// ClipaAe began as a fork of Encore: on first run, copy the Encore data
/// directory (config, clip library, logs) so nothing is lost. The old
/// directory is left in place; migration runs at most once per process.
///
/// A marker file in the legacy directory makes the migration one-shot for
/// good: deleting or renaming the ClipaAe directory later (clean-install
/// test, fresh start) must not resurrect the stale Encore config, whose
/// clips folder still points at Videos\\Encore.
fn migrate_legacy_config_dir(legacy: &Path, dir: &Path) {
    static MIGRATED: OnceLock<()> = OnceLock::new();
    MIGRATED.get_or_init(|| {
        if !legacy.is_dir() {
            return;
        }
        let marker = legacy.join(".clipaae-migrated");
        if dir.exists() || marker.exists() {
            // Already migrated (or ClipaAe data exists): never copy again.
            let _ = std::fs::write(&marker, b"migrated to ClipaAe\n");
            return;
        }
        if copy_dir_recursive(legacy, dir).is_err() {
            // A partial copy must not shadow the intact legacy data.
            let _ = std::fs::remove_dir_all(dir);
            return;
        }
        let _ = std::fs::write(&marker, b"migrated to ClipaAe\n");
    });
}

fn copy_dir_recursive(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

pub fn videos_dir() -> PathBuf {
    #[cfg(windows)]
    return std::env::var_os("USERPROFILE")
        .map(|p| PathBuf::from(p).join("Videos"))
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(not(windows))]
    dirs::video_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Videos"))
}

static RESOURCE_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn set_resource_dir(path: PathBuf) {
    let _ = RESOURCE_DIR.set(path);
}

pub fn recorder_path(resources: Option<&Path>) -> Option<PathBuf> {
    let name = if cfg!(windows) { "clipaae-recorder.exe" } else { "clipaae-recorder" };
    for root in resources.into_iter().chain(RESOURCE_DIR.get().map(PathBuf::as_path)) {
        for relative in [PathBuf::from(name), Path::new("ClipaAe Recorder.app/Contents/MacOS").join(name)] {
            let candidate = root.join(relative);
            if candidate.is_file() { return Some(candidate); }
        }
    }
    if let Ok(executable) = std::env::current_exe() {
        for ancestor in executable.ancestors().skip(1) {
            for relative in [PathBuf::from(name), Path::new("resources").join(name),
                Path::new("target/release").join(name), Path::new("target/debug").join(name),
                Path::new("../Resources/ClipaAe Recorder.app/Contents/MacOS").join(name)] {
                let candidate = ancestor.join(relative);
                if candidate.is_file() { return Some(candidate); }
            }
        }
    }
    None
}

/// Query the running native recorder, or a short-lived helper which never starts capture.
#[cfg(unix)]
pub fn native_query(action: &str) -> Result<serde_json::Value, String> {
    use crate::ipc::{self, IpcRequest, IpcResponse, NativeCommand};
    let request = match action {
        "applications" => IpcRequest::Native(NativeCommand::ListCaptureApplications),
        "audio_applications" => IpcRequest::Native(NativeCommand::ListAudioApplications),
        "audio_devices" => IpcRequest::ListAudioDevices,
        "diagnostics" => IpcRequest::Native(NativeCommand::GetDiagnostics),
        _ => return Err("Unsupported native query".into()),
    };
    match ipc::send_request(&request) {
        Ok(IpcResponse::NativeData(value)) => return Ok(value),
        Ok(IpcResponse::AudioDevices(devices)) => return Ok(serde_json::json!({"devices": devices})),
        Ok(IpcResponse::Err(error)) => return Err(error),
        _ => {},
    }
    native_helper_request(&["--query", action])
}

#[cfg(unix)]
pub fn native_helper_request(arguments: &[&str]) -> Result<serde_json::Value, String> {
    let executable = recorder_path(None).ok_or("Native recorder helper is missing")?;
    let output = Command::new(executable).args(arguments)
        .stdin(std::process::Stdio::null()).output().map_err(|e| e.to_string())?;
    if !output.status.success() {
        let log = String::from_utf8_lossy(&output.stderr);
        let error = log.lines().rev().find_map(|line| line.strip_prefix("ClipaAe recorder: ")).unwrap_or("The native helper failed; check the recorder log");
        return Err(error.chars().take(512).collect());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let response = text.lines().rev().find_map(|line| line.strip_prefix("ENCORE_QUERY "))
        .ok_or("Native query did not return a framed response")?;
    serde_json::from_str(response).map_err(|e| format!("Invalid native query response: {e}"))
}

/// Locate the bundled native engine without depending on an installed OBS frontend.
pub fn native_runtime() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let library = if cfg!(target_os = "macos") {
        "libencore_capture.dylib"
    } else {
        "libencore_capture.so"
    };
    let valid = |path: &Path| path.join("lib").join(library).is_file();
    if let Some(path) = std::env::var_os("ENCORE_NATIVE_RUNTIME").map(PathBuf::from) {
        if valid(&path) {
            return Some(path);
        }
    }
    if let Some(resources) = RESOURCE_DIR.get() {
        let path = resources.join("obs-runtime");
        if valid(&path) {
            return Some(path);
        }
    }
    if let Ok(executable) = std::env::current_exe() {
        for ancestor in executable.ancestors().skip(1) {
            if valid(ancestor) { return Some(ancestor.to_path_buf()); }
            for relative in [
                "obs-runtime",
                "resources/obs-runtime",
                "tools/obs-runtime",
                "../Resources/obs-runtime",
            ] {
                let path = ancestor.join(relative);
                if valid(&path) {
                    return Some(path);
                }
            }
        }
    }
    None
}

pub fn ffmpeg_path() -> PathBuf {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Some(resources) = RESOURCE_DIR.get() {
        let candidate = resources.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            for relative in [
                PathBuf::from(name),
                Path::new("tools").join(name),
                Path::new("resources").join(name),
                Path::new("resources/tools").join(name),
                Path::new("../Resources").join(name),
            ] {
                let candidate = ancestor.join(relative);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    PathBuf::from(name)
}

/// Hide helper console windows on Windows; use ordinary process spawning elsewhere.
pub trait CommandExt {
    fn background(&mut self) -> &mut Self;
}

impl CommandExt for Command {
    fn background(&mut self) -> &mut Self {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as WindowsCommandExt;
            self.creation_flags(0x0800_0000);
        }
        self
    }
}

#[allow(unreachable_code)] // windows returns early above
pub fn reveal_path(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("Path does not exist: {}", path.display()));
    }
    #[cfg(windows)]
    {
        // explorer.exe's /select switch is parsed by Explorer itself and
        // silently opens an unrelated folder when the path shape is not
        // exactly what it expects (forward slashes, verbatim prefixes,
        // odd spacing). The Shell API takes the path as-is.
        if reveal_with_shell(path).is_ok() {
            return Ok(());
        }
        let mut command = Command::new("explorer.exe");
        // Explorer's /select only understands backslash paths.
        let shown = path.display().to_string().replace('/', "\\");
        if path.is_dir() {
            command.arg(&shown);
        } else {
            command.arg(format!("/select,\"{shown}\""));
        }
        command
            .background()
            .spawn()
            .map_err(|e| format!("Could not open the file manager: {e}"))?;
        return Ok(());
    }
    #[cfg(all(not(windows), target_os = "macos"))]
    let mut command = {
        let mut command = Command::new("open");
        if path.is_file() {
            command.arg("-R");
        }
        command.arg(path);
        command
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(if path.is_dir() {
            path
        } else {
            path.parent().ok_or("Missing parent directory")?
        });
        command
    };
    #[cfg(not(windows))]
    {
        command
            .background()
            .spawn()
            .map_err(|e| format!("Could not open the file manager: {e}"))?;
    }
    Ok(())
}

#[cfg(windows)]
fn reveal_with_shell(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        ILClone, ILCreateFromPathW, ILFindLastID, ILFree, ILRemoveLastID,
        SHOpenFolderAndSelectItems,
    };

    // Absolute path with backslashes. canonicalize returns a verbatim
    // (\\?\\) path on Windows, which the Shell resolves to the
    // Desktop instead of the real folder, so strip that prefix.
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let canonical = {
        let text = canonical.to_string_lossy();
        match text.strip_prefix(r"\\?\") {
            Some(stripped) => PathBuf::from(stripped),
            None => canonical,
        }
    };
    let wide: Vec<u16> = canonical
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
        if pidl.is_null() {
            return Err("Shell could not resolve the path".into());
        }
        // SHOpenFolderAndSelectItems wants the FOLDER pidl plus the child
        // items to select. Passing a file pidl as the folder opens the
        // Desktop instead of the file's folder.
        let result = if path.is_dir() {
            SHOpenFolderAndSelectItems(pidl, None, 0)
        } else {
            let folder = ILClone(pidl);
            if folder.is_null() {
                ILFree(Some(pidl));
                return Err("Shell could not clone the path".into());
            }
            let _ = ILRemoveLastID(Some(folder));
            // The child items must be relative to the folder pidl;
            // an absolute file pidl here makes Explorer open Desktop.
            let child = [ILFindLastID(pidl) as *const _];
            let result = SHOpenFolderAndSelectItems(folder, Some(&child), 0);
            ILFree(Some(folder));
            result
        };
        ILFree(Some(pidl));
        result.map_err(|e| format!("Shell reveal failed: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_requires_the_platform_runtime() {
        assert_eq!(capabilities().recording, cfg!(windows) || native_runtime().is_some());
        assert_eq!(capabilities().updates, updates_supported());
        assert!(!cfg!(target_os = "linux") || !updates_supported());
    }

    #[test]
    fn clip_notifications_follow_the_windows_tray_backend() {
        assert_eq!(capabilities().clip_notifications, cfg!(windows));
    }

    #[test]
    fn beta_previews_stay_off_the_production_feed() {
        assert!(is_stable_version("0.6.2"));
        assert!(!is_stable_version("0.6.2-beta.14"));
    }

    #[test]
    fn file_manager_rejects_nonexistent_paths() {
        let missing = std::env::temp_dir().join(format!("encore-missing-{}", std::process::id()));
        assert!(reveal_path(&missing)
            .unwrap_err()
            .contains("does not exist"));
    }
}
