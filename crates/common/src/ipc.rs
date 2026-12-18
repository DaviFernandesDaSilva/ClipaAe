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
    /// Live performance numbers for the Settings "Desempenho" tab.
    /// `None` when no capture session is active (or from an older recorder).
    #[serde(default)]
    pub perf: Option<PerfStats>,
    /// Executable of a fullscreen app the undetected-game prompt is
    /// offering to add; `None` when no prompt is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undetected_game: Option<String>,
}

/// Live recorder performance snapshot, filled while a capture session runs.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PerfStats {
    /// Bytes currently held in the replay ring buffer.
    pub buffer_bytes: u64,
    /// Ring buffer byte cap (512 MiB).
    pub buffer_max_bytes: u64,
    /// Seconds of footage the buffer currently covers.
    pub buffer_secs_held: f32,
    /// Encoder display name inferred from the GPU vendor,
    /// e.g. "NVENC (placa NVIDIA)".
    pub encoder_name: String,
    /// Measured encoded bitrate over a short window; `None` until the
    /// window has at least a second of data.
    pub measured_bitrate_bps: Option<u64>,
    /// Capture frames dropped since the clipper was enabled
    /// (accumulates across watchdog restarts).
    pub dropped_frames: u64,
    /// Working set of the recorder process; `None` off Windows.
    pub process_memory_bytes: Option<u64>,
    /// Output dimensions of the active capture.
    pub out_width: u32,
    pub out_height: u32,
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
    /// Add an executable to the games list and start capturing it.
    #[cfg(windows)]
    AddGame(String),
    /// Never offer this executable in the undetected-game prompt again.
    #[cfg(windows)]
    IgnoreGame(String),
    /// Switch capture to the primary display (full screen).
    #[cfg(windows)]
    UseScreenCapture,
    /// Show a sample on-screen notice so Settings can preview it.
    #[cfg(windows)]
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

#[cfg(test)]
mod perf_tests {
    use super::*;

    #[test]
    fn status_without_perf_still_deserializes() {
        let json = r#"{"state":"Idle","target":null,"mode":"GameDetection","fps":60,"height":1080,"buffer_secs":60,"hotkey":"Alt+S","last_clip":null,"error":null}"#;
        let st: RecorderStatus = serde_json::from_str(json).unwrap();
        assert!(st.perf.is_none());
    }

    #[test]
    fn perf_round_trips() {
        let perf = PerfStats {
            buffer_bytes: 165_000_000,
            buffer_max_bytes: 536_870_912,
            buffer_secs_held: 58.0,
            encoder_name: "NVENC (placa NVIDIA)".into(),
            measured_bitrate_bps: Some(29_800_000),
            dropped_frames: 0,
            process_memory_bytes: Some(174_000_000),
            out_width: 1920,
            out_height: 1080,
        };
        let back: PerfStats = serde_json::from_str(&serde_json::to_string(&perf).unwrap()).unwrap();
        assert_eq!(back.buffer_bytes, 165_000_000);
        assert_eq!(back.measured_bitrate_bps, Some(29_800_000));
        assert_eq!(back.out_width, 1920);
    }
}
