//! Shared recorder protocol; the transport is selected separately for each platform.
use serde::{Deserialize, Serialize};
use crate::CaptureMode;

#[cfg(windows)]
#[path = "platform/windows/ipc.rs"]
mod transport;
#[cfg(not(windows))]
#[path = "platform/unix_ipc.rs"]
mod transport;
pub use transport::*;

pub const PIPE_NAME: &str = r"\\.\pipe\ClipaAeRecorderIpc";
pub const UI_WAKE_PIPE: &str = r"\\.\pipe\ClipaAeUiWake";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RecorderState {
    Idle,
    Recording,
    Saving,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenRecordingState {
    #[default]
    Idle,
    Starting,
    Recording,
    Paused,
    Saving,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScreenRecordingStatus {
    pub state: ScreenRecordingState,
    pub target: Option<String>,
    pub capture_method: Option<String>,
    pub last_file: Option<String>,
    pub error: Option<String>,
    pub audio_warnings: [Option<String>; 3],
    #[serde(default)]
    pub audio_peaks: [u16; 3],
    #[serde(default)]
    pub elapsed_ms: u64,
    pub shortcut_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecorderStatus {
    pub state: RecorderState,
    /// None for recorders that cannot stop replay capture independently.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipper_enabled: Option<bool>,
    pub target: Option<String>,
    pub mode: CaptureMode,
    pub fps: u32,
    pub height: u32,
    pub buffer_secs: u32,
    pub hotkey: String,
    pub last_clip: Option<String>,
    pub error: Option<String>,
    /// Game / Chat / Microphone routing problems, independent of recording errors.
    #[serde(default)]
    pub audio_warnings: [Option<String>; 3],
    #[serde(default)]
    pub screen_recording: ScreenRecordingStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcRequest {
    GetStatus,
    ListAudioDevices,
    ReloadConfig,
    SaveClip,
    #[cfg(windows)]
    StartScreenRecording,
    #[cfg(windows)]
    SetClipperEnabled(bool),
    #[cfg(windows)]
    StopScreenRecording,
    #[cfg(windows)]
    PauseScreenRecording(bool),
    /// Play a clip confirmation sound once so Settings can preview it.
    #[cfg(windows)]
    PreviewClipSound(crate::ClipSound),
    PreviewOverlay,
    SetTrayVisible(bool),
    Shutdown,
    #[cfg(unix)]
    Native(NativeCommand),
}

#[cfg(unix)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum NativeCommand {
    ListCaptureApplications,
    ListAudioApplications,
    SelectCaptureSource,
    GetDiagnostics,
    SetAutostart(bool),
    GetAutostartPermission,
    /// macOS privacy permissions held by the recorder, which is the only process that captures.
    GetPermissions,
    /// Ask the recorder to show the system prompt for `screen`, `microphone` or `input_monitoring`.
    RequestPermission(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum IpcResponse {
    Status(RecorderStatus),
    AudioDevices(Vec<AudioDeviceInfo>),
    Ok,
    Err(String),
    #[cfg(unix)]
    NativeData(serde_json::Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioDeviceKind {
    Output,
    Input,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub kind: AudioDeviceKind,
    pub is_default: bool,
}
