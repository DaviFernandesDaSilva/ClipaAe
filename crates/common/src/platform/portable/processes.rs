//! Native application routing, queried through the background recorder.
#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

pub fn snapshot() -> Vec<ProcessInfo> {
    Vec::new()
}
pub fn application_loopback_supported() -> bool {
    crate::platform::native_runtime().is_some()
}

/// Equivalente portavel de `os_version_string` do Windows: so o nome
/// do sistema, sem dado da maquina ou do usuario.
pub fn os_version_string() -> String {
    std::env::consts::OS.into()
}

pub fn valid_executable(exe: &str) -> bool {
    !exe.trim().is_empty()
        && exe.trim() == exe
        && !exe
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

#[derive(serde::Serialize)]
pub struct ApplicationAudioOptions {
    pub supported: bool,
    pub executables: Vec<String>,
}

pub fn application_audio_options() -> ApplicationAudioOptions {
    let answer = crate::platform::native_query("audio_applications").unwrap_or_default();
    ApplicationAudioOptions {
        supported: answer["supported"].as_bool().unwrap_or(false),
        executables: answer["applications"].as_array().into_iter().flatten()
            .filter_map(|item| item["value"].as_str().map(str::to_owned)).collect(),
    }
}

/// Argument appended when ClipaAe relaunches itself elevated (Windows).
pub const ADMIN_RELAUNCH_ARG: &str = "--clipaae-admin-relaunch";
/// Set by the UI when the user declines the UAC prompt at startup.
pub const ADMIN_RELAUNCH_DECLINED_ENV: &str = "CLIPAAE_ADMIN_RELAUNCH_DECLINED";

/// Whether a process token is elevated (Windows concept; portable stub).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessElevation {
    Elevated,
    NotElevated,
    AccessDenied,
    Unknown,
}

pub fn current_process_elevated() -> bool {
    false
}

pub fn process_elevation(_pid: u32) -> ProcessElevation {
    ProcessElevation::Unknown
}

/// Why an elevated relaunch did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminRelaunchError {
    Cancelled,
    Failed(String),
}

pub fn relaunch_as_administrator(
    _exe: &std::path::Path,
    _args: &[String],
) -> Result<(), AdminRelaunchError> {
    Err(AdminRelaunchError::Failed(
        "administrator relaunch is only available on Windows".into(),
    ))
}
