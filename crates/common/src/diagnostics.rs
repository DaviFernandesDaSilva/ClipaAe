//! Pure diagnostic decisions shared by the recorder, the game picker and
//! the clip library: why a window was (or was not) treated as a game,
//! how a capture session routed its three audio tracks, and the audio
//! metadata persisted inside saved clips.
//!
//! Everything here is platform-independent so the decisions can be unit
//! tested anywhere; the Windows code only collects the raw facts.
use serde::{Deserialize, Serialize};

use crate::{AudioMode, Config};

/// Minimum client-area edge a window needs to count as a game window
/// or a picker entry. Mirrors the gates in the recorder supervisor and
/// the game picker; the diagnostic decisions below must stay in sync
/// with them so a report never disagrees with the live behaviour.
pub const MIN_WINDOW_EDGE: i32 = 200;
/// Coverage at or above which the picker calls a window fullscreen.
pub const PICKER_FULLSCREEN_COVERAGE: f64 = 0.90;
/// Coverage (or memory) at or above which the picker shows a window
/// without "show all".
pub const PICKER_BIG_COVERAGE: f64 = 0.35;
pub const PICKER_BIG_MEMORY_MB: u64 = 200;

/// `WS_CHILD` style bit (windows-capture rejects child windows).
pub const STYLE_CHILD: u32 = 0x4000_0000;
/// `WS_EX_TOOLWINDOW` extended-style bit.
pub const EX_STYLE_TOOLWINDOW: u32 = 0x0000_0080;

// --- Audio routing ---------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoutingTargetKind {
    Window,
    Monitor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Replay,
    ScreenRecording,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackRole {
    Game,
    System,
    Chat,
    Microphone,
}

impl TrackRole {
    /// Canonical MP4 stream title for this role. Stream titles are
    /// language-neutral identifiers; the editor localizes from the
    /// role, never from the title text.
    pub fn title(self) -> &'static str {
        match self {
            TrackRole::Game => "Game",
            TrackRole::System => "System",
            TrackRole::Chat => "Chat",
            TrackRole::Microphone => "Microphone",
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            TrackRole::Game => "game",
            TrackRole::System => "system",
            TrackRole::Chat => "chat",
            TrackRole::Microphone => "microphone",
        }
    }

    pub fn from_title(title: &str) -> Option<Self> {
        match title.trim().to_ascii_lowercase().as_str() {
            "game" => Some(TrackRole::Game),
            "system" => Some(TrackRole::System),
            "chat" => Some(TrackRole::Chat),
            "microphone" => Some(TrackRole::Microphone),
            _ => None,
        }
    }
}

/// One resolved audio source, before the recorder maps it to a WASAPI
/// stream. `None` devices follow the Windows default at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AudioSourceSpec {
    Process { pid: u32 },
    Application { exe: String },
    LoopbackDevice { device: Option<String> },
    CaptureDevice { device: Option<String> },
}

impl AudioSourceSpec {
    /// Human-readable resolved source for logs and diagnostics.
    pub fn describe(&self) -> String {
        match self {
            AudioSourceSpec::Process { pid } => format!("process pid {pid}"),
            AudioSourceSpec::Application { exe } => format!("application {exe}"),
            AudioSourceSpec::LoopbackDevice { device } => match device.as_deref() {
                None | Some("") | Some("default") => "default output device".into(),
                Some(name) => format!("output device \"{name}\""),
            },
            AudioSourceSpec::CaptureDevice { device } => match device.as_deref() {
                None | Some("") | Some("default") => "default input device".into(),
                Some(name) => format!("input device \"{name}\""),
            },
        }
    }

    fn metadata_source(&self) -> (&'static str, String) {
        match self {
            AudioSourceSpec::Process { pid } => ("process", pid.to_string()),
            AudioSourceSpec::Application { exe } => ("application", exe.clone()),
            AudioSourceSpec::LoopbackDevice { device } => (
                "loopback_device",
                device.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| "default".into()),
            ),
            AudioSourceSpec::CaptureDevice { device } => (
                "capture_device",
                device.clone().filter(|d| !d.is_empty()).unwrap_or_else(|| "default".into()),
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackRouting {
    pub index: usize,
    pub role: TrackRole,
    pub sources: Vec<AudioSourceSpec>,
    pub suppressed: bool,
    /// Stable machine-readable suppression reason; `None` when active.
    pub reason: Option<String>,
}

/// The audio routing one capture session actually used. Built once at
/// session start, logged, exposed in the recorder status, and written
/// into every clip the session saves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioRoutingInfo {
    pub target: RoutingTargetKind,
    pub target_name: Option<String>,
    pub session: SessionKind,
    pub audio_mode: AudioMode,
    /// Effective `chat_off_fullscreen` after any recording-profile
    /// override was applied.
    pub chat_off_fullscreen: bool,
    /// `"base"` or `"recording_profile"`: where the effective value
    /// came from.
    pub chat_off_source: String,
    pub tracks: Vec<TrackRouting>,
    pub started_unix_ms: u64,
}

impl AudioRoutingInfo {
    pub fn primary_role(&self) -> TrackRole {
        self.tracks.first().map(|t| t.role).unwrap_or(TrackRole::Game)
    }

    pub fn track_titles(&self, audio_tracks: usize) -> Vec<String> {
        (0..audio_tracks)
            .map(|i| {
                self.tracks
                    .iter()
                    .find(|t| t.index == i)
                    .map(|t| t.role.title().to_string())
                    .unwrap_or_else(|| default_track_role(i, self.primary_role()).title().to_string())
            })
            .collect()
    }

    pub fn clip_metadata(&self) -> AudioClipMetadata {
        AudioClipMetadata {
            v: 1,
            target: match self.target {
                RoutingTargetKind::Window => "window".into(),
                RoutingTargetKind::Monitor => "monitor".into(),
            },
            audio_mode: format!("{:?}", self.audio_mode),
            chat_off_fullscreen: Some(self.chat_off_fullscreen),
            chat_off_source: self.chat_off_source.clone(),
            tracks: self
                .tracks
                .iter()
                .map(|track| {
                    let (source_kind, source) = if track.sources.len() > 1
                        && track.sources.iter().all(|s| matches!(s, AudioSourceSpec::LoopbackDevice { .. }))
                    {
                        (
                            "sonar_loopback".to_string(),
                            track
                                .sources
                                .iter()
                                .map(|s| s.metadata_source().1)
                                .collect::<Vec<_>>()
                                .join(", "),
                        )
                    } else if let Some(first) = track.sources.first() {
                        let (kind, source) = first.metadata_source();
                        (kind.to_string(), source)
                    } else {
                        ("none".to_string(), String::new())
                    };
                    ClipTrackMetadata {
                        i: track.index,
                        role: track.role.code().to_string(),
                        source_kind,
                        source,
                        suppressed: track.suppressed,
                        reason: track.reason.clone(),
                    }
                })
                .collect(),
        }
    }

    /// Compact lines for the copyable detection diagnostic.
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "target={} name={} session={} audio_mode={:?} chat_off_fullscreen={} ({})",
            match self.target {
                RoutingTargetKind::Window => "window",
                RoutingTargetKind::Monitor => "monitor",
            },
            self.target_name.as_deref().unwrap_or("-"),
            match self.session {
                SessionKind::Replay => "replay",
                SessionKind::ScreenRecording => "screen_recording",
            },
            self.audio_mode,
            self.chat_off_fullscreen,
            self.chat_off_source,
        )];
        for track in &self.tracks {
            let sources = if track.sources.is_empty() {
                "none".to_string()
            } else {
                track.sources.iter().map(|s| s.describe()).collect::<Vec<_>>().join(" + ")
            };
            lines.push(format!(
                "track{} role={} sources=[{}] suppressed={} reason={}",
                track.index,
                track.role.code(),
                sources,
                track.suppressed,
                track.reason.as_deref().unwrap_or("-"),
            ));
        }
        lines
    }
}

fn device_enabled(device: &Option<String>) -> bool {
    device
        .as_deref()
        .is_some_and(|d| !d.is_empty() && !d.eq_ignore_ascii_case("off"))
}

/// Resolve the three tracks for a session exactly as the recorder has
/// always routed them. This is the single source of truth for both the
/// live sources and the diagnostic/metadata description, so the two
/// can never disagree. `sonar_outputs` is pre-resolved by the caller
/// (device enumeration is platform work) and only used in the Sonar
/// device branch.
#[allow(clippy::too_many_arguments)]
pub fn build_audio_routing(
    cfg: &Config,
    target: RoutingTargetKind,
    target_name: Option<String>,
    owner_pid: Option<u32>,
    sonar_outputs: &[String],
    session: SessionKind,
    chat_off_from_profile: bool,
) -> AudioRoutingInfo {
    let primary_role = match target {
        RoutingTargetKind::Monitor => TrackRole::System,
        RoutingTargetKind::Window => TrackRole::Game,
    };
    let primary = if cfg.audio_mode == AudioMode::Devices && cfg.audio_device.as_deref() == Some("sonar") {
        let sources: Vec<AudioSourceSpec> = sonar_outputs
            .iter()
            .map(|device| AudioSourceSpec::LoopbackDevice { device: Some(device.clone()) })
            .collect();
        let suppressed = sources.is_empty();
        TrackRouting {
            index: 0,
            role: primary_role,
            sources,
            suppressed,
            reason: suppressed.then(|| "sonar_outputs_unavailable".to_string()),
        }
    } else {
        match cfg.audio_mode {
            AudioMode::Devices => {
                let device_off = cfg
                    .audio_device
                    .as_deref()
                    .is_some_and(|device| device.eq_ignore_ascii_case("off"));
                if device_off {
                    TrackRouting {
                        index: 0,
                        role: primary_role,
                        sources: Vec::new(),
                        suppressed: true,
                        reason: Some("primary_device_off".into()),
                    }
                } else {
                    TrackRouting {
                        index: 0,
                        role: primary_role,
                        sources: vec![AudioSourceSpec::LoopbackDevice { device: cfg.audio_device.clone() }],
                        suppressed: false,
                        reason: None,
                    }
                }
            }
            AudioMode::Applications => {
                if !cfg.game_audio_enabled {
                    TrackRouting {
                        index: 0,
                        role: primary_role,
                        sources: Vec::new(),
                        suppressed: true,
                        reason: Some("game_audio_disabled".into()),
                    }
                } else {
                    match target {
                        RoutingTargetKind::Monitor => TrackRouting {
                            index: 0,
                            role: primary_role,
                            sources: vec![AudioSourceSpec::LoopbackDevice { device: None }],
                            suppressed: false,
                            reason: None,
                        },
                        RoutingTargetKind::Window => match owner_pid {
                            Some(pid) => TrackRouting {
                                index: 0,
                                role: primary_role,
                                sources: vec![AudioSourceSpec::Process { pid }],
                                suppressed: false,
                                reason: None,
                            },
                            None => TrackRouting {
                                index: 0,
                                role: primary_role,
                                sources: Vec::new(),
                                suppressed: true,
                                reason: Some("owner_pid_unavailable".into()),
                            },
                        },
                    }
                }
            }
        }
    };

    // Full-screen capture hears the whole desktop mix, voice chat
    // included; a separate Chat track would record it twice. Game
    // window capture only hears the game, so chat stays there.
    let chat = if cfg.chat_off_fullscreen && target == RoutingTargetKind::Monitor {
        TrackRouting {
            index: 1,
            role: TrackRole::Chat,
            sources: Vec::new(),
            suppressed: true,
            reason: Some("chat_off_fullscreen_monitor".into()),
        }
    } else {
        match cfg.audio_mode {
            AudioMode::Devices => {
                if device_enabled(&cfg.chat_device) {
                    TrackRouting {
                        index: 1,
                        role: TrackRole::Chat,
                        sources: vec![AudioSourceSpec::LoopbackDevice { device: cfg.chat_device.clone() }],
                        suppressed: false,
                        reason: None,
                    }
                } else {
                    TrackRouting {
                        index: 1,
                        role: TrackRole::Chat,
                        sources: Vec::new(),
                        suppressed: true,
                        reason: Some("chat_device_off".into()),
                    }
                }
            }
            AudioMode::Applications => {
                match cfg
                    .chat_application
                    .as_deref()
                    .filter(|exe| crate::processes::valid_executable(exe))
                {
                    Some(exe) => TrackRouting {
                        index: 1,
                        role: TrackRole::Chat,
                        sources: vec![AudioSourceSpec::Application { exe: exe.to_string() }],
                        suppressed: false,
                        reason: None,
                    },
                    None => TrackRouting {
                        index: 1,
                        role: TrackRole::Chat,
                        sources: Vec::new(),
                        suppressed: true,
                        reason: Some("chat_application_missing_or_invalid".into()),
                    },
                }
            }
        }
    };

    let mic = if device_enabled(&cfg.mic_device) {
        TrackRouting {
            index: 2,
            role: TrackRole::Microphone,
            sources: vec![AudioSourceSpec::CaptureDevice { device: cfg.mic_device.clone() }],
            suppressed: false,
            reason: None,
        }
    } else {
        TrackRouting {
            index: 2,
            role: TrackRole::Microphone,
            sources: Vec::new(),
            suppressed: true,
            reason: Some("mic_off".into()),
        }
    };

    AudioRoutingInfo {
        target,
        target_name,
        session,
        audio_mode: cfg.audio_mode,
        chat_off_fullscreen: cfg.chat_off_fullscreen,
        chat_off_source: if chat_off_from_profile { "recording_profile".into() } else { "base".into() },
        tracks: vec![primary, chat, mic],
        started_unix_ms: 0,
    }
}

/// The role a track index has when no metadata says otherwise: the
/// historical Game/Chat/Microphone layout.
pub fn default_track_role(index: usize, primary: TrackRole) -> TrackRole {
    match index {
        0 => primary,
        1 => TrackRole::Chat,
        _ => TrackRole::Microphone,
    }
}

pub fn default_track_titles(audio_tracks: usize, primary: TrackRole) -> Vec<String> {
    (0..audio_tracks)
        .map(|i| default_track_role(i, primary).title().to_string())
        .collect()
}

// --- Clip audio metadata ---------------------------------------------------

/// Global MP4 metadata key carrying the JSON audio routing of a clip.
/// Written with `use_metadata_tags` so the arbitrary key survives the
/// MP4 muxer, and read back from `ffmpeg -i` output by the library.
pub const CLIP_AUDIO_METADATA_KEY: &str = "clipaae_audio";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipTrackMetadata {
    pub i: usize,
    pub role: String,
    pub source_kind: String,
    pub source: String,
    pub suppressed: bool,
    pub reason: Option<String>,
}

/// Audio routing persisted inside a clip file. Absence of this
/// metadata (clips saved before it existed) means the historical
/// behaviour: track 0 is labelled Game and nothing is inferred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioClipMetadata {
    pub v: u32,
    /// `"monitor"` or `"window"` (`"unknown"` when synthesized from
    /// stream titles alone).
    pub target: String,
    pub audio_mode: String,
    pub chat_off_fullscreen: Option<bool>,
    pub chat_off_source: String,
    pub tracks: Vec<ClipTrackMetadata>,
}

impl AudioClipMetadata {
    pub fn to_metadata_value(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_metadata_value(value: &str) -> Option<Self> {
        let parsed: Self = serde_json::from_str(value.trim()).ok()?;
        (parsed.v >= 1 && !parsed.tracks.is_empty()).then_some(parsed)
    }

    pub fn track_role(&self, index: usize) -> Option<TrackRole> {
        self.tracks
            .iter()
            .find(|t| t.i == index)
            .and_then(|t| TrackRole::from_title(&t.role))
    }

    pub fn titles(&self, audio_tracks: usize) -> Vec<String> {
        (0..audio_tracks)
            .map(|i| {
                self.track_role(i)
                    .unwrap_or_else(|| default_track_role(i, TrackRole::Game))
                    .title()
                    .to_string()
            })
            .collect()
    }
}

/// FFmpeg output arguments that label audio streams: a title (and
/// handler name, for players that show it) per track, track 0 as the
/// default disposition and the rest explicitly not default, plus the
/// global clip audio metadata when known. Pure stream-copy safe:
/// metadata and disposition never re-encode.
pub fn audio_stream_ffmpeg_args(titles: &[String], metadata: Option<&AudioClipMetadata>) -> Vec<String> {
    let mut args = Vec::new();
    for (i, title) in titles.iter().enumerate() {
        args.push(format!("-metadata:s:a:{i}"));
        args.push(format!("title={title}"));
        args.push(format!("-metadata:s:a:{i}"));
        args.push(format!("handler_name={title}"));
        args.push(format!("-disposition:a:{i}"));
        args.push(if i == 0 { "default".into() } else { "0".into() });
    }
    if let Some(metadata) = metadata {
        args.push("-metadata".into());
        args.push(format!("{CLIP_AUDIO_METADATA_KEY}={}", metadata.to_metadata_value()));
    }
    args
}

/// What `ffmpeg -i` output says about a clip's audio: the persisted
/// routing metadata (when present) and the per-stream titles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedClipAudio {
    pub metadata: Option<AudioClipMetadata>,
    pub stream_titles: Vec<Option<String>>,
}

impl ParsedClipAudio {
    /// The routing to act on: the persisted metadata when present,
    /// otherwise a minimal synthesis from stream titles (a clip whose
    /// global metadata was stripped still labels track 0 correctly).
    /// `None` for legacy clips with neither: historical behaviour.
    pub fn effective_metadata(&self) -> Option<AudioClipMetadata> {
        if let Some(metadata) = &self.metadata {
            return Some(metadata.clone());
        }
        let roles: Vec<Option<TrackRole>> = self
            .stream_titles
            .iter()
            .map(|title| title.as_deref().and_then(TrackRole::from_title))
            .collect();
        if roles.iter().all(|role| role.is_none()) {
            return None;
        }
        let target = match roles.first().copied().flatten() {
            Some(TrackRole::System) => "monitor",
            Some(_) => "window",
            None => "unknown",
        };
        Some(AudioClipMetadata {
            v: 1,
            target: target.into(),
            audio_mode: "unknown".into(),
            chat_off_fullscreen: None,
            chat_off_source: "unknown".into(),
            tracks: roles
                .iter()
                .enumerate()
                .map(|(i, role)| ClipTrackMetadata {
                    i,
                    role: role
                        .unwrap_or_else(|| default_track_role(i, TrackRole::Game))
                        .code()
                        .to_string(),
                    source_kind: "unknown".into(),
                    source: String::new(),
                    suppressed: false,
                    reason: None,
                })
                .collect(),
        })
    }

    /// Stream titles to write for `audio_tracks` output tracks: the
    /// persisted roles win, then existing stream titles, then the
    /// historical defaults.
    pub fn titles_for(&self, audio_tracks: usize) -> Vec<String> {
        if let Some(metadata) = &self.metadata {
            return metadata.titles(audio_tracks);
        }
        (0..audio_tracks)
            .map(|i| {
                self.stream_titles
                    .get(i)
                    .cloned()
                    .flatten()
                    .filter(|title| !title.trim().is_empty())
                    .unwrap_or_else(|| default_track_role(i, TrackRole::Game).title().to_string())
            })
            .collect()
    }
}

/// Parse the audio parts of `ffmpeg -hide_banner -i` stderr output:
/// the global `clipaae_audio` metadata and each audio stream's title.
pub fn parse_ffmpeg_clip_audio(text: &str) -> ParsedClipAudio {
    let mut parsed = ParsedClipAudio::default();
    let mut current_audio: Option<usize> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(pos) = trimmed.find(CLIP_AUDIO_METADATA_KEY) {
            if let Some(colon) = trimmed[pos + CLIP_AUDIO_METADATA_KEY.len()..].find(':') {
                let value = trimmed[pos + CLIP_AUDIO_METADATA_KEY.len() + colon + 1..].trim();
                if let Some(metadata) = AudioClipMetadata::from_metadata_value(value) {
                    parsed.metadata = Some(metadata);
                }
            }
            continue;
        }
        if trimmed.contains("Stream #") {
            if trimmed.contains("Audio:") {
                let index = parsed.stream_titles.len();
                parsed.stream_titles.push(None);
                current_audio = Some(index);
            } else {
                current_audio = None;
            }
            continue;
        }
        if let Some(index) = current_audio {
            // The MP4 muxer stores a stream title as the track
            // `name`; ffmpeg shows it under that key, not `title`.
            let rest = trimmed
                .strip_prefix("title")
                .or_else(|| trimmed.strip_prefix("name"));
            if let Some(rest) = rest {
                if let Some(colon) = rest.find(':') {
                    let title = rest[colon + 1..].trim();
                    if !title.is_empty() && parsed.stream_titles[index].is_none() {
                        parsed.stream_titles[index] = Some(title.to_string());
                    }
                }
            }
        }
    }
    parsed
}

/// Parse `ffmpeg -i <clip> -f ffmetadata -` output for the global
/// [`CLIP_AUDIO_METADATA_KEY`] value. This is the authoritative read
/// path for the persisted routing: `ffmpeg -i` display output
/// truncates metadata values at 256 characters, which cuts the JSON
/// mid-string, while ffmetadata prints it whole.
pub fn parse_ffmetadata(text: &str) -> Option<AudioClipMetadata> {
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.starts_with('[') {
            break; // global keys end at the first section
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim() == CLIP_AUDIO_METADATA_KEY {
                return AudioClipMetadata::from_metadata_value(&unescape_ffmetadata(value.trim()));
            }
        }
    }
    None
}

/// Undo ffmetadata escaping (`\=`, `\;`, `\#`, `\\`, `\<newline>`).
fn unescape_ffmetadata(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(escaped) => out.push(escaped),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

// --- Window detection decisions --------------------------------------------

/// Raw facts about one top-level window, collected by the Windows
/// scan. Decisions below are pure functions of these facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowFacts {
    pub hwnd: usize,
    pub pid: u32,
    /// Resolved executable: first snapshot, second snapshot, or the
    /// image-name fallback for top-level candidates. `None` when no
    /// source could name the pid.
    pub exe: Option<String>,
    pub pid_in_first_snapshot: bool,
    /// The pid appeared in a second snapshot taken after enumeration
    /// (evidence of a snapshot race when the first missed it).
    pub pid_in_second_snapshot: bool,
    pub visible: bool,
    pub minimized: bool,
    pub zoomed: bool,
    /// Client size `(width, height)`; `None` when GetClientRect failed.
    pub client_rect: Option<(i32, i32)>,
    pub window_rect: Option<(i32, i32, i32, i32)>,
    pub placement_show_cmd: Option<u32>,
    pub normal_rect: Option<(i32, i32, i32, i32)>,
    pub style: u32,
    pub ex_style: u32,
    pub owned: bool,
    pub title: String,
    /// The window appeared in windows-capture's `Window::enumerate`.
    pub enumerated: bool,
    pub monitor_area: u64,
    pub memory_mb: Option<u64>,
}

impl WindowFacts {
    pub fn client_area(&self) -> u64 {
        self.client_rect
            .map(|(w, h)| w.max(0) as u64 * h.max(0) as u64)
            .unwrap_or(0)
    }

    /// Size the window will have once restored, from
    /// `GetWindowPlacement`'s `rcNormalPosition`.
    pub fn restored_size(&self) -> Option<(i32, i32)> {
        self.normal_rect.map(|(l, t, r, b)| (r - l, b - t))
    }

    /// The size every gate must judge: the restored size for a
    /// minimized window (its client rect is empty or a stub), the
    /// live client size otherwise.
    pub fn effective_size(&self) -> Option<(i32, i32)> {
        if self.minimized {
            self.restored_size()
        } else {
            self.client_rect
        }
    }

    pub fn effective_area(&self) -> u64 {
        self.effective_size()
            .map(|(w, h)| w.max(0) as u64 * h.max(0) as u64)
            .unwrap_or(0)
    }

    pub fn coverage(&self) -> f64 {
        if self.monitor_area > 0 {
            self.effective_area() as f64 / self.monitor_area as f64
        } else {
            0.0
        }
    }

    /// The size gate's verdict for this window, naming which rect
    /// failed so a minimized game never reports a client-rect reason.
    fn size_discard(&self) -> Option<&'static str> {
        if self.minimized {
            match self.restored_size() {
                None => Some("restored_rect_error"),
                Some((w, h)) if w < MIN_WINDOW_EDGE || h < MIN_WINDOW_EDGE => {
                    Some("restored_rect_too_small")
                }
                Some(_) => None,
            }
        } else {
            match self.client_rect {
                None => Some("client_rect_error"),
                Some((w, h)) if w < MIN_WINDOW_EDGE || h < MIN_WINDOW_EDGE => {
                    Some("client_rect_too_small")
                }
                Some(_) => None,
            }
        }
    }
}

pub fn exe_in_games(exe: &str, games: &[String]) -> bool {
    games.iter().any(|g| g.eq_ignore_ascii_case(exe))
}

/// The recorder supervisor's verdict for one window, mirroring
/// `enumerate_game_windows` gate for gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecorderDecision {
    /// A capture session can start on this window now.
    Capturable,
    /// A listed game window that is minimized: selected as the
    /// preferred target, capture waits for restoration.
    MinimizedWaiting,
    /// Discarded, with a stable machine-readable reason code.
    Discarded(&'static str),
}

impl RecorderDecision {
    pub fn code(&self) -> &'static str {
        match self {
            RecorderDecision::Capturable => "capturable",
            RecorderDecision::MinimizedWaiting => "minimized_waiting",
            RecorderDecision::Discarded(reason) => reason,
        }
    }
}

pub fn recorder_decision(facts: &WindowFacts, games: &[String]) -> RecorderDecision {
    if facts.pid == 0 {
        return RecorderDecision::Discarded("pid_zero");
    }
    if !facts.visible {
        return RecorderDecision::Discarded("not_visible");
    }
    if facts.ex_style & EX_STYLE_TOOLWINDOW != 0 {
        return RecorderDecision::Discarded("toolwindow");
    }
    if facts.style & STYLE_CHILD != 0 {
        return RecorderDecision::Discarded("child_window");
    }
    if !facts.enumerated {
        return RecorderDecision::Discarded("window_not_enumerated");
    }
    // A pid the first snapshot missed still counts when a later
    // source resolved its executable: the snapshot race must not
    // discard a game that started between the two enumerations.
    let Some(exe) = facts.exe.as_deref() else {
        return RecorderDecision::Discarded("pid_missing_snapshot");
    };
    if !exe_in_games(exe, games) {
        return RecorderDecision::Discarded("exe_not_listed");
    }
    // A minimized listed game is judged by its restored size, with
    // no dependence on already being the preferred target: a game
    // that starts minimized must still become the waiting target.
    if let Some(reason) = facts.size_discard() {
        return RecorderDecision::Discarded(reason);
    }
    if facts.minimized {
        return RecorderDecision::MinimizedWaiting;
    }
    RecorderDecision::Capturable
}

/// The most informative discard reason among a game's windows: the
/// gate closest to acceptance wins, so the status names the real
/// blocker instead of whichever window happened to be first.
pub fn best_discard_reason(decisions: &[RecorderDecision]) -> &'static str {
    const PRIORITY: [&str; 10] = [
        "capture_start_failed",
        "restored_rect_error",
        "client_rect_error",
        "restored_rect_too_small",
        "client_rect_too_small",
        "window_not_enumerated",
        "toolwindow",
        "child_window",
        "pid_missing_snapshot",
        "not_visible",
    ];
    for reason in PRIORITY {
        if decisions.iter().any(|d| d.code() == reason) {
            return reason;
        }
    }
    decisions
        .iter()
        .find_map(|d| match d {
            RecorderDecision::Discarded(reason) => Some(*reason),
            _ => None,
        })
        .unwrap_or("window_not_enumerated")
}

/// The game picker's verdict for one window, mirroring
/// `collect_window` + `select_applications` gate for gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerDecision {
    /// Listed in the picker's initial (big-only) view.
    Listed { fullscreen: bool },
    /// Accepted, but hidden until "show all" because it is not big.
    HiddenNotBig { fullscreen: bool },
    /// Discarded, with a stable machine-readable reason code.
    Discarded(&'static str),
}

impl PickerDecision {
    pub fn code(&self) -> &'static str {
        match self {
            PickerDecision::Listed { .. } => "listed",
            PickerDecision::HiddenNotBig { .. } => "not_big",
            PickerDecision::Discarded(reason) => reason,
        }
    }
}

/// Per-window picker decisions, including the dedupe-by-executable
/// ranking (main window wins) so a losing window reports
/// `duplicate_exe` instead of looking accepted.
pub fn picker_decisions(facts: &[WindowFacts], own_pid: u32, shell_denylist: &[&str]) -> Vec<PickerDecision> {
    let default_games = crate::default_games();
    let mut decisions: Vec<PickerDecision> = facts
        .iter()
        .map(|window| {
            if window.pid == 0 {
                return PickerDecision::Discarded("pid_zero");
            }
            if window.pid == own_pid {
                return PickerDecision::Discarded("own_process");
            }
            if !window.visible {
                return PickerDecision::Discarded("not_visible");
            }
            // Minimized windows are judged by their restored size:
            // the live client rect of an iconic window is a stub.
            if let Some(reason) = window.size_discard() {
                return PickerDecision::Discarded(reason);
            }
            let Some(exe) = window.exe.as_deref() else {
                return PickerDecision::Discarded("pid_missing_snapshot");
            };
            if !crate::processes::valid_executable(exe) {
                return PickerDecision::Discarded("invalid_executable");
            }
            if shell_denylist.iter().any(|d| d.eq_ignore_ascii_case(exe)) {
                return PickerDecision::Discarded("shell_denylist");
            }
            // An empty title no longer discards a real main window:
            // the picker falls back to the executable's game name.
            // Owned windows (dialogs, splashes) still need a title,
            // so a crash dialog cannot pose as the game.
            if window.title.trim().is_empty() && window.owned {
                return PickerDecision::Discarded("title_empty");
            }
            // Provisional: replaced by the dedupe pass below.
            PickerDecision::Listed { fullscreen: false }
        })
        .collect();

    // Dedupe by executable, preferring the main window: unowned, then
    // larger effective area (restored area when minimized), then the
    // alphabetically first title (the picker's existing rank).
    let mut winners: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (index, window) in facts.iter().enumerate() {
        if decisions[index].code() != "listed" {
            continue;
        }
        let key = window.exe.as_deref().unwrap_or_default().to_ascii_lowercase();
        let rank = |w: &WindowFacts| (!w.owned, w.effective_area(), std::cmp::Reverse(w.title.clone()));
        match winners.get(&key) {
            Some(&previous) if rank(&facts[previous]) >= rank(window) => {
                decisions[index] = PickerDecision::Discarded("duplicate_exe");
            }
            Some(&previous) => {
                decisions[previous] = PickerDecision::Discarded("duplicate_exe");
                winners.insert(key, index);
            }
            None => {
                winners.insert(key, index);
            }
        }
    }

    for (index, window) in facts.iter().enumerate() {
        if decisions[index].code() != "listed" {
            continue;
        }
        let coverage = window.coverage();
        let fullscreen = coverage >= PICKER_FULLSCREEN_COVERAGE;
        // A known/default game is always a main entry: a 4:3 window
        // with unreadable memory (or a minimized game whose restored
        // coverage is small) must not vanish behind "show all".
        let known_game = window
            .exe
            .as_deref()
            .is_some_and(|exe| exe_in_games(exe, &default_games));
        let big = fullscreen
            || coverage >= PICKER_BIG_COVERAGE
            || window.memory_mb.unwrap_or(0) >= PICKER_BIG_MEMORY_MB
            || known_game;
        decisions[index] = if big {
            PickerDecision::Listed { fullscreen }
        } else {
            PickerDecision::HiddenNotBig { fullscreen }
        };
    }
    decisions
}

// --- Named detection states --------------------------------------------------

/// Why game detection is not capturing right now, when the reason is
/// a specific game the user can act on. Exposed in the recorder
/// status so the header names the real state instead of collapsing
/// every failure into "no game detected".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectionKind {
    /// A listed game is minimized; capture starts on restoration.
    MinimizedWaiting,
    /// A known/default game's process is running, but its exe is
    /// not in the games list. Adding it is an explicit user action:
    /// a removed game is never re-added silently.
    KnownGameNotListed,
    /// A listed game was detected but cannot be captured (window
    /// gate failed, or capture-item creation failed).
    NotCapturable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectionStatus {
    pub kind: DetectionKind,
    pub exe: Option<String>,
    /// Pretty display name for `exe`, for surfaces without the map.
    pub name: Option<String>,
    /// Short user-facing error (e.g. with the HRESULT) for
    /// `NotCapturable` after a failed capture start.
    pub detail: Option<String>,
    /// Stable machine-readable reason code, reusing the decision
    /// codes above (`capture_start_failed`, `window_not_enumerated`,
    /// ...).
    pub reason: Option<String>,
}

impl DetectionStatus {
    fn for_exe(kind: DetectionKind, exe: &str) -> Self {
        Self {
            kind,
            exe: Some(exe.to_string()),
            name: Some(crate::pretty_game_name(exe)),
            detail: None,
            reason: None,
        }
    }
}

/// Facts the supervisor resolved this poll, before the state policy
/// below picks the one state worth naming.
#[derive(Debug, Clone, Copy, Default)]
pub struct DetectionInputs<'a> {
    pub session_active: bool,
    /// The selected listed game window: `(exe, minimized)`.
    pub selected: Option<(&'a str, bool)>,
    /// Last capture-start error for the selected target.
    pub start_error: Option<&'a str>,
    /// A listed game's process runs but no window passed the gates:
    /// `(exe, best discard reason)`.
    pub listed_without_window: Option<(&'a str, &'a str)>,
    /// A known/default game's process runs outside the games list.
    pub unlisted_known: Option<&'a str>,
}

/// The named detection state for this poll, or `None` when there is
/// nothing specific to name (capturing, starting, or truly no game).
/// Priority: a minimized selected game first (restoring it is the
/// action), then a failed capture start, then a listed game whose
/// window never passed, then an unlisted known game.
pub fn detection_state(inputs: &DetectionInputs) -> Option<DetectionStatus> {
    if inputs.session_active {
        return None;
    }
    if let Some((exe, minimized)) = inputs.selected {
        if minimized {
            return Some(DetectionStatus::for_exe(DetectionKind::MinimizedWaiting, exe));
        }
        if let Some(error) = inputs.start_error {
            let mut status = DetectionStatus::for_exe(DetectionKind::NotCapturable, exe);
            status.detail = Some(short_capture_error(error));
            status.reason = Some("capture_start_failed".into());
            return Some(status);
        }
        // Selected and capturable, session starting this same poll.
        return None;
    }
    if let Some((exe, reason)) = inputs.listed_without_window {
        let mut status = DetectionStatus::for_exe(DetectionKind::NotCapturable, exe);
        status.reason = Some(reason.to_string());
        return Some(status);
    }
    if let Some(exe) = inputs.unlisted_known {
        return Some(DetectionStatus::for_exe(DetectionKind::KnownGameNotListed, exe));
    }
    None
}

/// Shorten a capture-start error for the header: keep the failing
/// operation and its HRESULT, drop the wrapper prose. The full text
/// stays in `last_capture_error` and the copyable diagnostic.
pub fn short_capture_error(error: &str) -> String {
    for operation in ["CreateForWindow", "CreateForMonitor"] {
        if let Some(pos) = error.find(operation) {
            if let Some(hresult) = extract_hresult(&error[pos..]) {
                return format!("{operation} failed (HRESULT {hresult})");
            }
        }
    }
    if let Some(hresult) = extract_hresult(error) {
        return format!("Capture failed (HRESULT {hresult})");
    }
    let trimmed = error
        .strip_prefix("Could not create the Windows capture source: ")
        .unwrap_or(error)
        .trim();
    let mut short: String = trimmed.chars().take(100).collect();
    if trimmed.chars().count() > 100 {
        short.push('…');
    }
    short
}

fn extract_hresult(text: &str) -> Option<String> {
    let pos = text.find("HRESULT 0x")?;
    let hex: String = text[pos + "HRESULT 0x".len()..]
        .chars()
        .take_while(|c| c.is_ascii_hexdigit())
        .take(8)
        .collect();
    (!hex.is_empty()).then(|| format!("0x{hex}"))
}

/// The known/default game to name as "running but not listed": a
/// running process whose exe is a default game, absent from the
/// games list, not on the user's ignore list, and not a shell or
/// browser. Deterministic (alphabetically first) so the header does
/// not flap between two open games.
pub fn first_unlisted_known<'a>(
    running_exes: impl IntoIterator<Item = &'a str>,
    games: &[String],
    ignored: &[String],
    defaults: &[String],
    denylist: &[&str],
) -> Option<String> {
    let mut candidates: Vec<&str> = running_exes
        .into_iter()
        .filter(|exe| {
            crate::processes::valid_executable(exe)
                && exe_in_games(exe, defaults)
                && !exe_in_games(exe, games)
                && !exe_in_games(exe, ignored)
                && !denylist.iter().any(|d| d.eq_ignore_ascii_case(exe))
        })
        .collect();
    candidates.sort_by_key(|exe| exe.to_ascii_lowercase());
    candidates.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    candidates.first().map(|exe| exe.to_string())
}

/// One-line `key=value` rendering of a window's facts for the
/// copyable diagnostic text.
pub fn format_window_line(facts: &WindowFacts) -> String {
    let client = facts
        .client_rect
        .map(|(w, h)| format!("{w}x{h}"))
        .unwrap_or_else(|| "error".into());
    let normal = facts
        .normal_rect
        .map(|(l, t, r, b)| format!("{}x{}", (r - l).max(0), (b - t).max(0)))
        .unwrap_or_else(|| "-".into());
    let title: String = facts.title.chars().take(80).collect();
    let effective = facts
        .effective_size()
        .map(|(w, h)| format!("{w}x{h}"))
        .unwrap_or_else(|| "error".into());
    format!(
        "hwnd=0x{:x} pid={} exe={} title=\"{}\" visible={} minimized={} zoomed={} client={} normal={} effective={} placement_show_cmd={} style=0x{:08x} ex_style=0x{:08x} owned={} enumerated={} snapshot1={} snapshot2={} coverage={:.3} memory_mb={}",
        facts.hwnd,
        facts.pid,
        facts.exe.as_deref().unwrap_or("-"),
        title.replace('"', "'"),
        facts.visible,
        facts.minimized,
        facts.zoomed,
        client,
        normal,
        effective,
        facts.placement_show_cmd.map(|c| c.to_string()).unwrap_or_else(|| "-".into()),
        facts.style,
        facts.ex_style,
        facts.owned,
        facts.enumerated,
        facts.pid_in_first_snapshot,
        facts.pid_in_second_snapshot,
        facts.coverage(),
        facts.memory_mb.map(|m| m.to_string()).unwrap_or_else(|| "-".into()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> WindowFacts {
        WindowFacts {
            hwnd: 0x1000,
            pid: 4242,
            exe: Some("cs2.exe".into()),
            pid_in_first_snapshot: true,
            pid_in_second_snapshot: true,
            visible: true,
            minimized: false,
            zoomed: false,
            client_rect: Some((1920, 1080)),
            window_rect: Some((0, 0, 1920, 1080)),
            placement_show_cmd: Some(1),
            normal_rect: Some((0, 0, 1920, 1080)),
            style: 0x16cf_0000,
            ex_style: 0,
            owned: false,
            title: "Counter-Strike 2".into(),
            enumerated: true,
            monitor_area: 1920 * 1080,
            memory_mb: Some(3000),
        }
    }

    fn games() -> Vec<String> {
        vec!["cs2.exe".into()]
    }

    #[test]
    fn recorder_accepts_a_listed_visible_game() {
        assert_eq!(recorder_decision(&facts(), &games()), RecorderDecision::Capturable);
    }

    #[test]
    fn recorder_names_each_discard_reason() {
        let mut f = facts();
        f.visible = false;
        assert_eq!(recorder_decision(&f, &games()).code(), "not_visible");

        let mut f = facts();
        f.ex_style = EX_STYLE_TOOLWINDOW;
        assert_eq!(recorder_decision(&f, &games()).code(), "toolwindow");

        let mut f = facts();
        f.style = STYLE_CHILD;
        assert_eq!(recorder_decision(&f, &games()).code(), "child_window");

        let mut f = facts();
        f.enumerated = false;
        assert_eq!(recorder_decision(&f, &games()).code(), "window_not_enumerated");

        let mut f = facts();
        f.pid_in_first_snapshot = false;
        f.exe = None;
        assert_eq!(recorder_decision(&f, &games()).code(), "pid_missing_snapshot");

        let mut f = facts();
        f.exe = Some("notepad.exe".into());
        assert_eq!(recorder_decision(&f, &games()).code(), "exe_not_listed");

        let mut f = facts();
        f.client_rect = None;
        assert_eq!(recorder_decision(&f, &games()).code(), "client_rect_error");

        let mut f = facts();
        f.client_rect = Some((0, 0));
        assert_eq!(recorder_decision(&f, &games()).code(), "client_rect_too_small");
    }

    #[test]
    fn recorder_minimized_game_bootstraps_from_restored_size() {
        // Minimized with an empty client rect but a real restored
        // size: accepted as the waiting target even though it was
        // never preferred before (the 0.1.11 bootstrap gap).
        let mut f = facts();
        f.minimized = true;
        f.client_rect = Some((0, 0));
        f.normal_rect = Some((0, 0, 1920, 1080));
        assert_eq!(recorder_decision(&f, &games()), RecorderDecision::MinimizedWaiting);

        // The restored size governs, not the stub client rect: a
        // usable client rect cannot rescue a tiny restored window.
        f.client_rect = Some((1920, 1080));
        f.normal_rect = Some((0, 0, 120, 90));
        assert_eq!(recorder_decision(&f, &games()).code(), "restored_rect_too_small");

        // No placement at all: named as its own failure, never as a
        // client-rect problem.
        f.normal_rect = None;
        assert_eq!(recorder_decision(&f, &games()).code(), "restored_rect_error");
    }

    #[test]
    fn recorder_snapshot_race_resolves_instead_of_discarding() {
        // The pid missed the first snapshot but a later source named
        // its executable: the game is detected, not discarded.
        let mut f = facts();
        f.pid_in_first_snapshot = false;
        f.pid_in_second_snapshot = true;
        assert_eq!(recorder_decision(&f, &games()), RecorderDecision::Capturable);
        // No source could name the pid: still pid_missing_snapshot.
        f.exe = None;
        assert_eq!(recorder_decision(&f, &games()).code(), "pid_missing_snapshot");
    }

    #[test]
    fn picker_names_each_discard_reason() {
        let denylist = ["explorer.exe"];
        let decide = |f: WindowFacts| picker_decisions(&[f], 999, &denylist)[0].code();

        assert_eq!(decide(facts()), "listed");

        let mut f = facts();
        f.visible = false;
        assert_eq!(decide(f), "not_visible");

        let mut f = facts();
        f.client_rect = None;
        assert_eq!(decide(f), "client_rect_error");

        let mut f = facts();
        f.client_rect = Some((100, 100));
        assert_eq!(decide(f), "client_rect_too_small");

        // An empty title on an owned window (a dialog) still
        // discards; on the main window the exe-name fallback lists it.
        let mut f = facts();
        f.title = String::new();
        f.owned = true;
        assert_eq!(decide(f), "title_empty");
        let mut f = facts();
        f.title = String::new();
        assert_eq!(decide(f), "listed");

        let mut f = facts();
        f.pid_in_first_snapshot = false;
        f.exe = None;
        assert_eq!(decide(f), "pid_missing_snapshot");

        let mut f = facts();
        f.exe = Some("explorer.exe".into());
        assert_eq!(decide(f), "shell_denylist");

        let mut f = facts();
        f.pid = 999;
        assert_eq!(decide(f), "own_process");
    }

    #[test]
    fn picker_hides_small_light_windows_as_not_big() {
        // 1280x960 on a 2560x1440 monitor with unreadable memory: an
        // unknown app stays behind "show all"...
        let mut f = facts();
        f.exe = Some("someapp.exe".into());
        f.client_rect = Some((1280, 960));
        f.monitor_area = 2560 * 1440;
        f.memory_mb = Some(0);
        let decisions = picker_decisions(&[f.clone()], 999, &[]);
        assert_eq!(decisions[0].code(), "not_big");
        // ...memory alone rescues it...
        f.memory_mb = Some(3000);
        let decisions = picker_decisions(&[f], 999, &[]);
        assert_eq!(decisions[0].code(), "listed");
        // ...and a known/default game is a main entry even at 4:3
        // with unreadable memory (the CS2 case from the feedback).
        let mut f = facts();
        f.client_rect = Some((1280, 960));
        f.monitor_area = 2560 * 1440;
        f.memory_mb = Some(0);
        let decisions = picker_decisions(&[f], 999, &[]);
        assert_eq!(decisions[0].code(), "listed");
    }

    #[test]
    fn picker_lists_a_minimized_game_by_restored_size_without_title() {
        // CS2 alt-tabbed out of exclusive fullscreen: client rect
        // empty, title unreadable, memory unreadable. The restored
        // size and the exe-name fallback keep it listed.
        let mut f = facts();
        f.minimized = true;
        f.client_rect = Some((0, 0));
        f.normal_rect = Some((0, 0, 1280, 960));
        f.monitor_area = 2560 * 1440;
        f.memory_mb = Some(0);
        f.title = String::new();
        let decisions = picker_decisions(&[f.clone()], 999, &[]);
        assert_eq!(decisions[0].code(), "listed");
        // Coverage uses the restored area, not the empty client rect.
        assert!((f.coverage() - (1280.0 * 960.0) / (2560.0 * 1440.0)).abs() < 1e-9);
    }

    #[test]
    fn picker_dedupe_reports_the_losing_window() {
        let mut dialog = facts();
        dialog.hwnd = 0x2000;
        dialog.owned = true;
        dialog.title = "Crash dialog".into();
        let decisions = picker_decisions(&[dialog, facts()], 999, &[]);
        assert_eq!(decisions[0].code(), "duplicate_exe");
        assert_eq!(decisions[1].code(), "listed");
    }

    #[test]
    fn routing_monitor_applications_suppresses_chat_and_labels_system() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Applications;
        cfg.chat_application = Some("Discord.exe".into());
        cfg.chat_off_fullscreen = true;
        let routing = build_audio_routing(
            &cfg,
            RoutingTargetKind::Monitor,
            Some("Primary display".into()),
            None,
            &[],
            SessionKind::Replay,
            false,
        );
        assert_eq!(routing.primary_role(), TrackRole::System);
        assert_eq!(
            routing.tracks[0].sources,
            vec![AudioSourceSpec::LoopbackDevice { device: None }]
        );
        assert!(routing.tracks[1].suppressed);
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_off_fullscreen_monitor"));
        assert_eq!(routing.track_titles(3), ["System", "Chat", "Microphone"]);
        let metadata = routing.clip_metadata();
        assert_eq!(metadata.target, "monitor");
        assert_eq!(metadata.track_role(0), Some(TrackRole::System));
        assert_eq!(metadata.tracks[0].source_kind, "loopback_device");
        assert_eq!(metadata.tracks[0].source, "default");
    }

    #[test]
    fn routing_window_applications_keeps_chat_on_its_application() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Applications;
        cfg.chat_application = Some("Discord.exe".into());
        let routing = build_audio_routing(
            &cfg,
            RoutingTargetKind::Window,
            Some("Counter-Strike 2".into()),
            Some(4242),
            &[],
            SessionKind::Replay,
            false,
        );
        assert_eq!(routing.primary_role(), TrackRole::Game);
        assert_eq!(routing.tracks[0].sources, vec![AudioSourceSpec::Process { pid: 4242 }]);
        assert!(!routing.tracks[1].suppressed);
        assert_eq!(
            routing.tracks[1].sources,
            vec![AudioSourceSpec::Application { exe: "Discord.exe".into() }]
        );
    }

    #[test]
    fn routing_devices_reports_off_devices_and_profile_override() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Devices;
        cfg.audio_device = Some("Headphones".into());
        cfg.chat_device = Some("off".into());
        cfg.mic_device = Some("off".into());
        cfg.chat_off_fullscreen = false;
        let routing = build_audio_routing(
            &cfg,
            RoutingTargetKind::Window,
            None,
            Some(7),
            &[],
            SessionKind::ScreenRecording,
            true,
        );
        assert_eq!(routing.chat_off_source, "recording_profile");
        assert!(!routing.chat_off_fullscreen);
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_device_off"));
        assert_eq!(routing.tracks[2].reason.as_deref(), Some("mic_off"));
        let lines = routing.summary_lines();
        assert!(lines[0].contains("session=screen_recording"), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("role=chat") && l.contains("chat_device_off")), "{lines:?}");
    }

    #[test]
    fn routing_sonar_uses_resolved_outputs() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Devices;
        cfg.audio_device = Some("sonar".into());
        let routing = build_audio_routing(
            &cfg,
            RoutingTargetKind::Monitor,
            None,
            None,
            &["Sonar Gaming".into(), "Sonar Media".into()],
            SessionKind::Replay,
            false,
        );
        assert_eq!(routing.tracks[0].sources.len(), 2);
        assert_eq!(routing.clip_metadata().tracks[0].source_kind, "sonar_loopback");

        let routing = build_audio_routing(
            &cfg,
            RoutingTargetKind::Monitor,
            None,
            None,
            &[],
            SessionKind::Replay,
            false,
        );
        assert_eq!(routing.tracks[0].reason.as_deref(), Some("sonar_outputs_unavailable"));
    }

    #[test]
    fn clip_metadata_round_trips_through_the_metadata_value() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Applications;
        let routing = build_audio_routing(
            &cfg,
            RoutingTargetKind::Monitor,
            None,
            None,
            &[],
            SessionKind::Replay,
            false,
        );
        let metadata = routing.clip_metadata();
        let back = AudioClipMetadata::from_metadata_value(&metadata.to_metadata_value()).unwrap();
        assert_eq!(back, metadata);
        assert!(AudioClipMetadata::from_metadata_value("not json").is_none());
        assert!(AudioClipMetadata::from_metadata_value("{\"v\":1}").is_none());
    }

    #[test]
    fn ffmpeg_args_label_tracks_and_mark_only_track_zero_default() {
        let args = audio_stream_ffmpeg_args(&["System".into(), "Chat".into(), "Microphone".into()], None);
        let joined = args.join(" ");
        assert!(joined.contains("-metadata:s:a:0 title=System"), "{joined}");
        assert!(joined.contains("-disposition:a:0 default"), "{joined}");
        assert!(joined.contains("-disposition:a:1 0"), "{joined}");
        assert!(joined.contains("-disposition:a:2 0"), "{joined}");
        assert!(!joined.contains(CLIP_AUDIO_METADATA_KEY), "{joined}");
    }

    #[test]
    fn parses_metadata_and_titles_from_ffmpeg_info() {
        let metadata = AudioClipMetadata {
            v: 1,
            target: "monitor".into(),
            audio_mode: "Applications".into(),
            chat_off_fullscreen: Some(true),
            chat_off_source: "base".into(),
            tracks: vec![ClipTrackMetadata {
                i: 0,
                role: "system".into(),
                source_kind: "loopback_device".into(),
                source: "default".into(),
                suppressed: false,
                reason: None,
            }],
        };
        let text = format!(
            "Input #0, mov,mp4, from 'clip.mp4':\n  Metadata:\n    comment         : encore_game:Counter-Strike 2\n    {CLIP_AUDIO_METADATA_KEY}     : {}\n  Duration: 00:00:30.00\n    Stream #0:0: Video: h264 (default)\n    Stream #0:1: Audio: aac (default)\n      Metadata:\n        title           : System\n    Stream #0:2: Audio: aac\n      Metadata:\n        title           : Chat\n",
            metadata.to_metadata_value()
        );
        let parsed = parse_ffmpeg_clip_audio(&text);
        assert_eq!(parsed.metadata.as_ref(), Some(&metadata));
        assert_eq!(parsed.stream_titles, [Some("System".into()), Some("Chat".into())]);
        assert_eq!(parsed.titles_for(2), ["System", "Chat"]);
    }

    #[test]
    fn legacy_clips_without_metadata_keep_historical_labels() {
        let parsed = parse_ffmpeg_clip_audio(
            "Input #0, mov,mp4, from 'old.mp4':\n    Stream #0:1: Audio: aac\n    Stream #0:2: Audio: aac\n",
        );
        assert!(parsed.metadata.is_none());
        assert!(parsed.effective_metadata().is_none());
        assert_eq!(parsed.titles_for(3), ["Game", "Chat", "Microphone"]);
    }

    #[test]
    fn stream_titles_alone_still_identify_a_system_track() {
        let parsed = parse_ffmpeg_clip_audio(
            "    Stream #0:1: Audio: aac (default)\n      Metadata:\n        title           : System\n",
        );
        let effective = parsed.effective_metadata().expect("synthesized from titles");
        assert_eq!(effective.target, "monitor");
        assert_eq!(effective.track_role(0), Some(TrackRole::System));
    }

    #[test]
    fn ffmetadata_carries_the_routing_that_info_output_truncates() {
        // Real `ffmpeg -i` output cuts metadata values at 256 chars,
        // so a full routing JSON never parses from there; the track
        // title also shows up as `name`, not `title`, in MP4s.
        let metadata = AudioClipMetadata {
            v: 1,
            target: "monitor".into(),
            audio_mode: "Applications".into(),
            chat_off_fullscreen: Some(true),
            chat_off_source: "base".into(),
            tracks: vec![
                ClipTrackMetadata {
                    i: 0,
                    role: "system".into(),
                    source_kind: "loopback_device".into(),
                    source: "Speakers (Realtek(R) Audio)".into(),
                    suppressed: false,
                    reason: None,
                },
                ClipTrackMetadata {
                    i: 1,
                    role: "chat".into(),
                    source_kind: "none".into(),
                    source: String::new(),
                    suppressed: true,
                    reason: Some("chat_off_fullscreen_monitor".into()),
                },
                ClipTrackMetadata {
                    i: 2,
                    role: "microphone".into(),
                    source_kind: "capture_device".into(),
                    source: "Microphone (USB PnP Sound Device)".into(),
                    suppressed: false,
                    reason: None,
                },
            ],
        };
        let info = parse_ffmpeg_clip_audio(
            "    Stream #0:1: Audio: aac (default)\n      Metadata:\n        handler_name    : SoundHandler\n        name            : System\n",
        );
        assert_eq!(info.stream_titles, [Some("System".into())]);

        let ffmetadata = format!(
            ";FFMETADATA1\nmajor_brand=isom\n{CLIP_AUDIO_METADATA_KEY}={}\nencoder=Lavf62\n",
            metadata.to_metadata_value()
        );
        assert_eq!(parse_ffmetadata(&ffmetadata).as_ref(), Some(&metadata));
        assert!(parse_ffmetadata(";FFMETADATA1\nmajor_brand=isom\n").is_none());
    }

    #[test]
    fn window_line_carries_the_decision_inputs() {
        let line = format_window_line(&facts());
        assert!(line.contains("exe=cs2.exe"), "{line}");
        assert!(line.contains("client=1920x1080"), "{line}");
        assert!(line.contains("effective=1920x1080"), "{line}");
        assert!(line.contains("enumerated=true"), "{line}");
    }

    #[test]
    fn detection_state_names_minimized_waiting() {
        let inputs = DetectionInputs {
            selected: Some(("cs2.exe", true)),
            ..Default::default()
        };
        let state = detection_state(&inputs).expect("minimized state");
        assert_eq!(state.kind, DetectionKind::MinimizedWaiting);
        assert_eq!(state.exe.as_deref(), Some("cs2.exe"));
        assert_eq!(state.name.as_deref(), Some("Counter-Strike 2"));
        // A working session names nothing.
        let inputs = DetectionInputs { session_active: true, ..inputs };
        assert!(detection_state(&inputs).is_none());
    }

    #[test]
    fn detection_state_names_failed_capture_start_with_hresult() {
        let inputs = DetectionInputs {
            selected: Some(("cs2.exe", false)),
            start_error: Some(
                "Could not create the Windows capture source: CreateForWindow failed: HRESULT 0x80070005 (Access is denied.)",
            ),
            ..Default::default()
        };
        let state = detection_state(&inputs).expect("not capturable state");
        assert_eq!(state.kind, DetectionKind::NotCapturable);
        assert_eq!(state.reason.as_deref(), Some("capture_start_failed"));
        assert_eq!(state.detail.as_deref(), Some("CreateForWindow failed (HRESULT 0x80070005)"));
        // Selected, capturable, no error yet: still starting.
        let inputs = DetectionInputs { start_error: None, ..inputs };
        assert!(detection_state(&inputs).is_none());
    }

    #[test]
    fn detection_state_prioritizes_listed_without_window_over_unlisted() {
        let inputs = DetectionInputs {
            listed_without_window: Some(("cs2.exe", "window_not_enumerated")),
            unlisted_known: Some("RocketLeague.exe"),
            ..Default::default()
        };
        let state = detection_state(&inputs).expect("listed without window");
        assert_eq!(state.kind, DetectionKind::NotCapturable);
        assert_eq!(state.reason.as_deref(), Some("window_not_enumerated"));

        let inputs = DetectionInputs { listed_without_window: None, ..inputs };
        let state = detection_state(&inputs).expect("unlisted known");
        assert_eq!(state.kind, DetectionKind::KnownGameNotListed);
        assert_eq!(state.name.as_deref(), Some("Rocket League"));

        assert!(detection_state(&DetectionInputs::default()).is_none());
    }

    #[test]
    fn short_capture_error_keeps_operation_and_hresult() {
        assert_eq!(
            short_capture_error("CreateForMonitor failed: HRESULT 0x887A0005 (device removed)"),
            "CreateForMonitor failed (HRESULT 0x887A0005)"
        );
        assert_eq!(
            short_capture_error("GraphicsCaptureItem factory failed: HRESULT 0x80004005 (E_FAIL)"),
            "Capture failed (HRESULT 0x80004005)"
        );
        assert_eq!(short_capture_error("GPU/MF initialization failed: no adapter"), "GPU/MF initialization failed: no adapter");
        let long = "x".repeat(150);
        let short = short_capture_error(&long);
        assert_eq!(short.chars().count(), 101);
        assert!(short.ends_with('…'));
    }

    #[test]
    fn best_discard_reason_names_the_closest_gate() {
        let decisions = [
            RecorderDecision::Discarded("not_visible"),
            RecorderDecision::Discarded("client_rect_too_small"),
            RecorderDecision::Discarded("toolwindow"),
        ];
        assert_eq!(best_discard_reason(&decisions), "client_rect_too_small");
        assert_eq!(best_discard_reason(&[]), "window_not_enumerated");
        assert_eq!(
            best_discard_reason(&[RecorderDecision::Discarded("exe_not_listed")]),
            "exe_not_listed"
        );
    }

    #[test]
    fn unlisted_known_respects_list_ignore_and_denylist() {
        let defaults = crate::default_games();
        let running = ["cs2.exe", "RocketLeague.exe", "brave.exe", "notepad.exe"];
        // cs2 listed, Rocket League unlisted: Rocket League is named.
        assert_eq!(
            first_unlisted_known(running, &games(), &[], &defaults, &["brave.exe"]).as_deref(),
            Some("RocketLeague.exe")
        );
        // Ignored games are never offered again.
        assert_eq!(
            first_unlisted_known(running, &games(), &["RocketLeague.exe".into()], &defaults, &[]),
            None
        );
        // Nothing known running: no state to name.
        assert_eq!(
            first_unlisted_known(["notepad.exe"], &games(), &[], &defaults, &[]),
            None
        );
    }
}
