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
    /// Whether the primary track provably already carries the voice
    /// chat, so a separate Chat track would record it twice.
    #[serde(default)]
    pub primary_contains_chat: bool,
    /// `"contained"`, `"separate"` or `"unknown"`: how certain the
    /// planner is that the primary track carries the chat.
    #[serde(default)]
    pub chat_containment: String,
    /// Where the known game process came from: `"window_owner"`,
    /// `"foreground"`, `"game_application"` or `"none"`.
    #[serde(default)]
    pub known_game_source: String,
    /// Executable of the known game process, when identified.
    #[serde(default)]
    pub known_game_exe: Option<String>,
    pub tracks: Vec<TrackRouting>,
    pub started_unix_ms: u64,
    /// True when this routing was planned from the current config
    /// for the diagnostic because no capture session has run yet.
    /// It describes what a session would do, not what one did.
    #[serde(default)]
    pub planned: bool,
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
            primary_contains_chat: self.primary_contains_chat,
            chat_containment: self.chat_containment.clone(),
            known_game_source: self.known_game_source.clone(),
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
            "target={} name={} session={} audio_mode={:?} chat_off_fullscreen={} ({}) primary_contains_chat={} chat_containment={} known_game_source={} known_game_exe={} started_unix_ms={} planned={}",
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
            self.primary_contains_chat,
            self.chat_containment,
            self.known_game_source,
            self.known_game_exe.as_deref().unwrap_or("-"),
            self.started_unix_ms,
            self.planned,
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
        if self.planned {
            lines.push(
                "planned_note=routing planejado a partir da configuração atual; nenhuma sessão gravou ainda"
                    .to_string(),
            );
        }
        // The caution case must never be silent: with unknown
        // containment the separate chat track is off, and chat that
        // does not use the Windows default output is missing from
        // the clip entirely.
        let chat_caution = self.chat_containment == "unknown"
            && self.tracks.iter().any(|track| {
                track.role == TrackRole::Chat
                    && track.suppressed
                    && track.reason.as_deref() == Some("chat_off_fullscreen_monitor")
            });
        if chat_caution {
            lines.push(
                "aviso_chat=chat separado desligado por cautela (contenção desconhecida): se o chat não usa a saída padrão do Windows, ele pode ficar fora do clip; para separar, capture a janela do jogo ou direcione o chat para a saída padrão"
                    .to_string(),
            );
        }
        lines
    }
}

fn device_enabled(device: &Option<String>) -> bool {
    device
        .as_deref()
        .is_some_and(|d| !d.is_empty() && !d.eq_ignore_ascii_case("off"))
}

/// A game process the caller could identify with confidence: the
/// capture window's owner, a listed game in the foreground, or the
/// configured `game_application` while it is running. The recorder
/// resolves reliability (foreground checks, process snapshots); the
/// planner only decides what a known process means for the tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownGameProcess {
    pub pid: Option<u32>,
    pub exe: Option<String>,
    /// `"window_owner"`, `"foreground"` or `"game_application"`.
    pub source: String,
}

impl KnownGameProcess {
    /// The application-loopback source for this process: the exact
    /// pid when known, otherwise the executable (re-resolved by the
    /// recorder as the app restarts). `None` when neither is usable.
    fn source_spec(&self) -> Option<AudioSourceSpec> {
        if let Some(pid) = self.pid.filter(|pid| *pid != 0) {
            return Some(AudioSourceSpec::Process { pid });
        }
        self.exe
            .as_deref()
            .filter(|exe| crate::processes::valid_executable(exe))
            .map(|exe| AudioSourceSpec::Application { exe: exe.to_string() })
    }
}

/// Everything the audio planner decides from. Platform work (device
/// enumeration, foreground/process detection) stays with the caller,
/// which passes the resolved facts in; the planner itself is pure.
#[derive(Debug, Clone)]
pub struct AudioPlanInputs {
    pub target: RoutingTargetKind,
    pub target_name: Option<String>,
    pub session: SessionKind,
    pub audio_mode: AudioMode,
    pub game_audio_enabled: bool,
    /// The known game process, when one could be identified.
    pub known_game: Option<KnownGameProcess>,
    pub chat_application: Option<String>,
    pub audio_device: Option<String>,
    pub chat_device: Option<String>,
    pub mic_device: Option<String>,
    /// Pre-resolved Sonar system outputs (chat bus already excluded
    /// by the caller); only used in the Sonar device branch.
    pub sonar_outputs: Vec<String>,
    /// Actual output device name the primary device setting resolves
    /// to, when the caller could resolve it.
    pub resolved_primary_output: Option<String>,
    /// Actual output device name the chat device setting resolves
    /// to, when the caller could resolve it.
    pub resolved_chat_output: Option<String>,
    /// Effective `chat_off_fullscreen` (recording-profile override
    /// already applied by the caller).
    pub chat_off_fullscreen: bool,
    pub chat_off_from_profile: bool,
}

impl AudioPlanInputs {
    pub fn from_config(
        cfg: &Config,
        target: RoutingTargetKind,
        target_name: Option<String>,
        session: SessionKind,
        chat_off_from_profile: bool,
    ) -> Self {
        Self {
            target,
            target_name,
            session,
            audio_mode: cfg.audio_mode,
            game_audio_enabled: cfg.game_audio_enabled,
            known_game: None,
            chat_application: cfg.chat_application.clone(),
            audio_device: cfg.audio_device.clone(),
            chat_device: cfg.chat_device.clone(),
            mic_device: cfg.mic_device.clone(),
            sonar_outputs: Vec::new(),
            resolved_primary_output: None,
            resolved_chat_output: None,
            chat_off_fullscreen: cfg.chat_off_fullscreen,
            chat_off_from_profile,
        }
    }
}

/// Whether the primary track already carries the voice chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChatContainment {
    /// Provably yes: a separate Chat track would record it twice.
    Contained,
    /// Provably no: the Chat track is the only place chat exists.
    Separate,
    /// Cannot tell (e.g. System loopback vs a chat app whose output
    /// is unknown). `chat_off_fullscreen` breaks the tie.
    Unknown,
}

impl ChatContainment {
    fn code(self) -> &'static str {
        match self {
            ChatContainment::Contained => "contained",
            ChatContainment::Separate => "separate",
            ChatContainment::Unknown => "unknown",
        }
    }
}

fn suppressed_track(index: usize, role: TrackRole, reason: &str) -> TrackRouting {
    TrackRouting {
        index,
        role,
        sources: Vec::new(),
        suppressed: true,
        reason: Some(reason.to_string()),
    }
}

fn active_track(index: usize, role: TrackRole, sources: Vec<AudioSourceSpec>) -> TrackRouting {
    TrackRouting {
        index,
        role,
        sources,
        suppressed: false,
        reason: None,
    }
}

/// Plan the three tracks for a session. This is the single source of
/// truth for both the live sources and the diagnostic/metadata
/// description, so the two can never disagree.
///
/// Central rule: the Chat track is suppressed only when the primary
/// track already contains the chat (or, when that cannot be proven
/// either way, when `chat_off_fullscreen` asks for caution on a
/// monitor capture). A primary captured from the game process never
/// contains the chat; a System loopback does when the chat app plays
/// through the same output.
pub fn plan_audio_sources(inputs: &AudioPlanInputs) -> AudioRoutingInfo {
    let target_role = match inputs.target {
        RoutingTargetKind::Monitor => TrackRole::System,
        RoutingTargetKind::Window => TrackRole::Game,
    };
    let known_game_source = inputs
        .known_game
        .as_ref()
        .and_then(|game| game.source_spec());

    let (primary, containment) = if inputs.audio_mode == AudioMode::Devices
        && inputs.audio_device.as_deref() == Some("sonar")
    {
        let sources: Vec<AudioSourceSpec> = inputs
            .sonar_outputs
            .iter()
            .map(|device| AudioSourceSpec::LoopbackDevice { device: Some(device.clone()) })
            .collect();
        if sources.is_empty() {
            (
                suppressed_track(0, target_role, "sonar_outputs_unavailable"),
                ChatContainment::Separate,
            )
        } else {
            // The caller excludes the chat bus from the system
            // outputs, so chat stays separate unless the resolved
            // chat output somehow landed inside the primary set.
            let contained = inputs.resolved_chat_output.as_deref().is_some_and(|chat| {
                inputs.sonar_outputs.iter().any(|out| out.eq_ignore_ascii_case(chat))
            });
            (
                active_track(0, target_role, sources),
                if contained { ChatContainment::Contained } else { ChatContainment::Separate },
            )
        }
    } else {
        match inputs.audio_mode {
            AudioMode::Devices => {
                let device_off = inputs
                    .audio_device
                    .as_deref()
                    .is_some_and(|device| device.eq_ignore_ascii_case("off"));
                if device_off {
                    (
                        suppressed_track(0, target_role, "primary_device_off"),
                        ChatContainment::Separate,
                    )
                } else {
                    let containment = match (
                        inputs.resolved_primary_output.as_deref(),
                        inputs.resolved_chat_output.as_deref(),
                    ) {
                        (Some(primary), Some(chat)) => {
                            if primary.eq_ignore_ascii_case(chat) {
                                ChatContainment::Contained
                            } else {
                                ChatContainment::Separate
                            }
                        }
                        _ => ChatContainment::Unknown,
                    };
                    (
                        active_track(
                            0,
                            target_role,
                            vec![AudioSourceSpec::LoopbackDevice { device: inputs.audio_device.clone() }],
                        ),
                        containment,
                    )
                }
            }
            AudioMode::Applications => {
                let primary_role = if known_game_source.is_some() {
                    TrackRole::Game
                } else {
                    target_role
                };
                if !inputs.game_audio_enabled {
                    (
                        suppressed_track(0, primary_role, "game_audio_disabled"),
                        ChatContainment::Separate,
                    )
                } else if let Some(source) = known_game_source {
                    // A game-process primary hears only the game,
                    // even on a monitor capture, so chat stays
                    // separate. The one exception: the "game" is
                    // the chat application itself.
                    let game_is_chat = inputs.target == RoutingTargetKind::Monitor
                        && inputs
                            .known_game
                            .as_ref()
                            .and_then(|game| game.exe.as_deref())
                            .zip(
                                inputs
                                    .chat_application
                                    .as_deref()
                                    .filter(|exe| crate::processes::valid_executable(exe)),
                            )
                            .is_some_and(|(game, chat)| game.eq_ignore_ascii_case(chat));
                    (
                        active_track(0, TrackRole::Game, vec![source]),
                        if game_is_chat { ChatContainment::Contained } else { ChatContainment::Separate },
                    )
                } else {
                    match inputs.target {
                        // No known game process: the primary is the
                        // whole default output (System). Whether
                        // the chat app plays through it is unknown.
                        RoutingTargetKind::Monitor => (
                            active_track(
                                0,
                                TrackRole::System,
                                vec![AudioSourceSpec::LoopbackDevice { device: None }],
                            ),
                            ChatContainment::Unknown,
                        ),
                        RoutingTargetKind::Window => (
                            suppressed_track(0, TrackRole::Game, "owner_pid_unavailable"),
                            ChatContainment::Separate,
                        ),
                    }
                }
            }
        }
    };

    let chat_source = match inputs.audio_mode {
        AudioMode::Devices => device_enabled(&inputs.chat_device)
            .then(|| AudioSourceSpec::LoopbackDevice { device: inputs.chat_device.clone() }),
        AudioMode::Applications => inputs
            .chat_application
            .as_deref()
            .filter(|exe| crate::processes::valid_executable(exe))
            .map(|exe| AudioSourceSpec::Application { exe: exe.to_string() }),
    };
    let chat = match chat_source {
        None => suppressed_track(
            1,
            TrackRole::Chat,
            match inputs.audio_mode {
                AudioMode::Devices => "chat_device_off",
                AudioMode::Applications => "chat_application_missing_or_invalid",
            },
        ),
        Some(source) => match containment {
            ChatContainment::Contained => suppressed_track(
                1,
                TrackRole::Chat,
                match inputs.audio_mode {
                    AudioMode::Devices => "chat_same_output_as_primary",
                    AudioMode::Applications => "chat_already_in_primary",
                },
            ),
            ChatContainment::Unknown
                if inputs.target == RoutingTargetKind::Monitor && inputs.chat_off_fullscreen =>
            {
                suppressed_track(1, TrackRole::Chat, "chat_off_fullscreen_monitor")
            }
            _ => active_track(1, TrackRole::Chat, vec![source]),
        },
    };

    let mic = if device_enabled(&inputs.mic_device) {
        active_track(
            2,
            TrackRole::Microphone,
            vec![AudioSourceSpec::CaptureDevice { device: inputs.mic_device.clone() }],
        )
    } else {
        suppressed_track(2, TrackRole::Microphone, "mic_off")
    };

    AudioRoutingInfo {
        target: inputs.target,
        target_name: inputs.target_name.clone(),
        session: inputs.session,
        audio_mode: inputs.audio_mode,
        chat_off_fullscreen: inputs.chat_off_fullscreen,
        chat_off_source: if inputs.chat_off_from_profile { "recording_profile".into() } else { "base".into() },
        primary_contains_chat: containment == ChatContainment::Contained,
        chat_containment: containment.code().to_string(),
        known_game_source: inputs
            .known_game
            .as_ref()
            .map(|game| game.source.clone())
            .unwrap_or_else(|| "none".to_string()),
        known_game_exe: inputs.known_game.as_ref().and_then(|game| game.exe.clone()),
        tracks: vec![primary, chat, mic],
        started_unix_ms: 0,
        planned: false,
    }
}

/// Plan the routing a session would use right now, for the
/// diagnostic when no session has run yet. Same planner as the live
/// path; only the `planned` flag (and the caller's device
/// resolution in `inputs`) distinguishes it from a recorded routing.
pub fn planned_audio_routing(inputs: &AudioPlanInputs) -> AudioRoutingInfo {
    let mut routing = plan_audio_sources(inputs);
    routing.planned = true;
    routing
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
    /// Whether track 0 already carried the voice chat when the clip
    /// was recorded. Additive in v1: older clips parse as `false`.
    #[serde(default)]
    pub primary_contains_chat: bool,
    /// `"contained"`, `"separate"` or `"unknown"` (see
    /// [`AudioRoutingInfo::chat_containment`]).
    #[serde(default)]
    pub chat_containment: String,
    /// Where the known game process came from (`"none"` when the
    /// primary fell back to System).
    #[serde(default)]
    pub known_game_source: String,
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
/// handler name, for players that show it) per track, the first
/// non-suppressed track as the default disposition and the rest
/// explicitly not default, plus the global clip audio metadata when
/// known. A suppressed (silent) primary must not be the default:
/// external players would play silence while Chat/Microphone carry
/// the sound. Pure stream-copy safe: metadata and disposition
/// never re-encode.
pub fn audio_stream_ffmpeg_args(titles: &[String], metadata: Option<&AudioClipMetadata>) -> Vec<String> {
    audio_stream_ffmpeg_args_silenced(titles, metadata, &[])
}

/// Same labelling, with `silenced` marking tracks the caller muted
/// for this export (editor trim): a muted track is silent in the
/// output file even when capture recorded it, so it must not become
/// the default an external player opens with.
pub fn audio_stream_ffmpeg_args_silenced(
    titles: &[String],
    metadata: Option<&AudioClipMetadata>,
    silenced: &[bool],
) -> Vec<String> {
    let default_track = (0..titles.len())
        .find(|i| {
            let captured_silent = metadata.is_some_and(|meta| {
                meta.tracks
                    .iter()
                    .find(|track| track.i == *i)
                    .is_some_and(|track| track.suppressed)
            });
            !captured_silent && !silenced.get(*i).copied().unwrap_or(false)
        })
        .unwrap_or(0);
    let mut args = Vec::new();
    for (i, title) in titles.iter().enumerate() {
        args.push(format!("-metadata:s:a:{i}"));
        args.push(format!("title={title}"));
        args.push(format!("-metadata:s:a:{i}"));
        args.push(format!("handler_name={title}"));
        args.push(format!("-disposition:a:{i}"));
        args.push(if i == default_track { "default".into() } else { "0".into() });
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
            primary_contains_chat: false,
            chat_containment: "unknown".into(),
            known_game_source: "unknown".into(),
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
/// Older FFmpeg builds do not expose an MP4 track's `name` atom in
/// this output, but they do expose the `handler_name` the writer
/// sets to the same label, so a non-generic handler name is the
/// fallback when no title/name is present.
pub fn parse_ffmpeg_clip_audio(text: &str) -> ParsedClipAudio {
    let mut parsed = ParsedClipAudio::default();
    let mut handler_titles: Vec<Option<String>> = Vec::new();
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
                handler_titles.push(None);
                current_audio = Some(index);
            } else {
                current_audio = None;
            }
            continue;
        }
        if let Some(index) = current_audio {
            if let Some(rest) = trimmed.strip_prefix("handler_name") {
                if let Some(colon) = rest.find(':') {
                    let handler = rest[colon + 1..].trim();
                    if !handler.is_empty()
                        && !is_generic_handler_name(handler)
                        && handler_titles[index].is_none()
                    {
                        handler_titles[index] = Some(handler.to_string());
                    }
                }
                continue;
            }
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
    for (title, handler) in parsed.stream_titles.iter_mut().zip(handler_titles) {
        if title.is_none() {
            *title = handler;
        }
    }
    parsed
}

fn is_generic_handler_name(value: &str) -> bool {
    matches!(
        value,
        "SoundHandler"
            | "VideoHandler"
            | "SubtitleHandler"
            | "TextHandler"
            | "DataHandler"
            | "HintHandler"
    )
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

    fn plan(cfg: &Config, target: RoutingTargetKind) -> AudioRoutingInfo {
        plan_audio_sources(&AudioPlanInputs::from_config(
            cfg,
            target,
            None,
            SessionKind::Replay,
            false,
        ))
    }

    fn known_game(pid: Option<u32>, exe: Option<&str>, source: &str) -> KnownGameProcess {
        KnownGameProcess {
            pid,
            exe: exe.map(str::to_string),
            source: source.to_string(),
        }
    }

    fn applications_cfg(chat_off: bool) -> Config {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Applications;
        cfg.chat_application = Some("Discord.exe".into());
        cfg.chat_off_fullscreen = chat_off;
        cfg
    }

    fn devices_cfg(chat_off: bool) -> Config {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Devices;
        cfg.audio_device = Some("Headphones".into());
        cfg.chat_device = Some("Chat output".into());
        cfg.chat_off_fullscreen = chat_off;
        cfg
    }

    #[test]
    fn routing_monitor_applications_suppresses_chat_and_labels_system() {
        let cfg = applications_cfg(true);
        let mut inputs = AudioPlanInputs::from_config(
            &cfg,
            RoutingTargetKind::Monitor,
            Some("Primary display".into()),
            SessionKind::Replay,
            false,
        );
        inputs.target_name = Some("Primary display".into());
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.primary_role(), TrackRole::System);
        assert_eq!(
            routing.tracks[0].sources,
            vec![AudioSourceSpec::LoopbackDevice { device: None }]
        );
        assert!(routing.tracks[1].suppressed);
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_off_fullscreen_monitor"));
        assert_eq!(routing.chat_containment, "unknown");
        assert!(!routing.primary_contains_chat);
        assert_eq!(routing.known_game_source, "none");
        assert_eq!(routing.track_titles(3), ["System", "Chat", "Microphone"]);
        let metadata = routing.clip_metadata();
        assert_eq!(metadata.target, "monitor");
        assert_eq!(metadata.track_role(0), Some(TrackRole::System));
        assert_eq!(metadata.tracks[0].source_kind, "loopback_device");
        assert_eq!(metadata.tracks[0].source, "default");
        assert_eq!(metadata.chat_containment, "unknown");
        assert_eq!(metadata.known_game_source, "none");
    }

    #[test]
    fn routing_monitor_applications_keeps_chat_when_chat_off_is_disabled() {
        let routing = plan(&applications_cfg(false), RoutingTargetKind::Monitor);
        assert_eq!(routing.primary_role(), TrackRole::System);
        assert!(!routing.tracks[1].suppressed);
        assert_eq!(
            routing.tracks[1].sources,
            vec![AudioSourceSpec::Application { exe: "Discord.exe".into() }]
        );
    }

    #[test]
    fn routing_monitor_applications_uses_the_known_game_process_and_keeps_chat() {
        let cfg = applications_cfg(true);
        let mut inputs =
            AudioPlanInputs::from_config(&cfg, RoutingTargetKind::Monitor, None, SessionKind::Replay, false);
        inputs.known_game = Some(known_game(Some(4242), Some("cs2.exe"), "foreground"));
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.primary_role(), TrackRole::Game);
        assert_eq!(routing.tracks[0].sources, vec![AudioSourceSpec::Process { pid: 4242 }]);
        assert!(!routing.tracks[1].suppressed);
        assert_eq!(routing.chat_containment, "separate");
        assert_eq!(routing.known_game_source, "foreground");
        assert_eq!(routing.known_game_exe.as_deref(), Some("cs2.exe"));
        assert_eq!(routing.track_titles(3), ["Game", "Chat", "Microphone"]);
        let metadata = routing.clip_metadata();
        assert_eq!(metadata.tracks[0].source_kind, "process");
        assert_eq!(metadata.tracks[0].source, "4242");
        assert_eq!(metadata.known_game_source, "foreground");

        // Exe-only knowledge (the configured game application) plans
        // an application-loopback primary the recorder re-resolves.
        inputs.known_game = Some(known_game(None, Some("cs2.exe"), "game_application"));
        let routing = plan_audio_sources(&inputs);
        assert_eq!(
            routing.tracks[0].sources,
            vec![AudioSourceSpec::Application { exe: "cs2.exe".into() }]
        );
        assert!(!routing.tracks[1].suppressed);
        assert_eq!(routing.known_game_source, "game_application");
    }

    #[test]
    fn routing_monitor_applications_suppresses_chat_when_the_game_is_the_chat_app() {
        let cfg = applications_cfg(false);
        let mut inputs =
            AudioPlanInputs::from_config(&cfg, RoutingTargetKind::Monitor, None, SessionKind::Replay, false);
        inputs.known_game = Some(known_game(Some(99), Some("discord.exe"), "foreground"));
        let routing = plan_audio_sources(&inputs);
        assert!(routing.primary_contains_chat);
        assert_eq!(routing.chat_containment, "contained");
        assert!(routing.tracks[1].suppressed);
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_already_in_primary"));
    }

    #[test]
    fn routing_monitor_applications_keeps_chat_when_game_audio_is_disabled() {
        // A silent primary cannot contain the chat, so suppressing
        // the Chat track would lose it entirely.
        let mut cfg = applications_cfg(true);
        cfg.game_audio_enabled = false;
        let routing = plan(&cfg, RoutingTargetKind::Monitor);
        assert_eq!(routing.tracks[0].reason.as_deref(), Some("game_audio_disabled"));
        assert!(!routing.tracks[1].suppressed);
    }

    #[test]
    fn routing_window_applications_keeps_chat_on_its_application() {
        let cfg = applications_cfg(true);
        let mut inputs = AudioPlanInputs::from_config(
            &cfg,
            RoutingTargetKind::Window,
            Some("Counter-Strike 2".into()),
            SessionKind::Replay,
            false,
        );
        inputs.known_game = Some(known_game(Some(4242), None, "window_owner"));
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.primary_role(), TrackRole::Game);
        assert_eq!(routing.tracks[0].sources, vec![AudioSourceSpec::Process { pid: 4242 }]);
        assert!(!routing.tracks[1].suppressed);
        assert_eq!(
            routing.tracks[1].sources,
            vec![AudioSourceSpec::Application { exe: "Discord.exe".into() }]
        );
        assert_eq!(routing.known_game_source, "window_owner");

        // No owner pid: the primary is silent and chat still stays.
        inputs.known_game = None;
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.tracks[0].reason.as_deref(), Some("owner_pid_unavailable"));
        assert!(!routing.tracks[1].suppressed);
    }

    #[test]
    fn routing_devices_same_output_suppresses_the_duplicate_chat() {
        for chat_off in [true, false] {
            let cfg = devices_cfg(chat_off);
            let mut inputs = AudioPlanInputs::from_config(
                &cfg,
                RoutingTargetKind::Monitor,
                None,
                SessionKind::Replay,
                false,
            );
            inputs.resolved_primary_output = Some("Headphones".into());
            inputs.resolved_chat_output = Some("headphones".into());
            let routing = plan_audio_sources(&inputs);
            assert!(routing.primary_contains_chat, "chat_off={chat_off}");
            assert_eq!(routing.chat_containment, "contained");
            assert!(routing.tracks[1].suppressed);
            assert_eq!(
                routing.tracks[1].reason.as_deref(),
                Some("chat_same_output_as_primary"),
                "chat_off={chat_off}"
            );
            let metadata = routing.clip_metadata();
            assert!(metadata.primary_contains_chat);
            assert_eq!(metadata.tracks[1].reason.as_deref(), Some("chat_same_output_as_primary"));
        }

        // Window capture in Devices mode duplicates the same way.
        let cfg = devices_cfg(true);
        let mut inputs =
            AudioPlanInputs::from_config(&cfg, RoutingTargetKind::Window, None, SessionKind::Replay, false);
        inputs.resolved_primary_output = Some("Headphones".into());
        inputs.resolved_chat_output = Some("Headphones".into());
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_same_output_as_primary"));
    }

    #[test]
    fn routing_devices_separate_outputs_keep_chat_even_with_chat_off() {
        let cfg = devices_cfg(true);
        let mut inputs =
            AudioPlanInputs::from_config(&cfg, RoutingTargetKind::Monitor, None, SessionKind::Replay, false);
        inputs.resolved_primary_output = Some("Headphones".into());
        inputs.resolved_chat_output = Some("Speakers".into());
        let routing = plan_audio_sources(&inputs);
        assert!(!routing.primary_contains_chat);
        assert_eq!(routing.chat_containment, "separate");
        assert!(!routing.tracks[1].suppressed);
        assert_eq!(
            routing.tracks[1].sources,
            vec![AudioSourceSpec::LoopbackDevice { device: Some("Chat output".into()) }]
        );
    }

    #[test]
    fn routing_devices_unresolved_outputs_fall_back_to_chat_off_on_monitor() {
        let mut inputs = AudioPlanInputs::from_config(
            &devices_cfg(true),
            RoutingTargetKind::Monitor,
            None,
            SessionKind::Replay,
            false,
        );
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.chat_containment, "unknown");
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_off_fullscreen_monitor"));

        inputs.chat_off_fullscreen = false;
        let routing = plan_audio_sources(&inputs);
        assert!(!routing.tracks[1].suppressed);

        // Window capture keeps chat when resolution is inconclusive.
        let mut inputs = AudioPlanInputs::from_config(
            &devices_cfg(true),
            RoutingTargetKind::Window,
            None,
            SessionKind::Replay,
            false,
        );
        inputs.chat_off_fullscreen = true;
        let routing = plan_audio_sources(&inputs);
        assert!(!routing.tracks[1].suppressed);
    }

    #[test]
    fn routing_devices_reports_off_devices_and_profile_override() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Devices;
        cfg.audio_device = Some("Headphones".into());
        cfg.chat_device = Some("off".into());
        cfg.mic_device = Some("off".into());
        cfg.chat_off_fullscreen = false;
        let routing = plan_audio_sources(&AudioPlanInputs::from_config(
            &cfg,
            RoutingTargetKind::Window,
            None,
            SessionKind::ScreenRecording,
            true,
        ));
        assert_eq!(routing.chat_off_source, "recording_profile");
        assert!(!routing.chat_off_fullscreen);
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_device_off"));
        assert_eq!(routing.tracks[2].reason.as_deref(), Some("mic_off"));
        let lines = routing.summary_lines();
        assert!(lines[0].contains("session=screen_recording"), "{lines:?}");
        assert!(lines[0].contains("chat_containment="), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("role=chat") && l.contains("chat_device_off")), "{lines:?}");
    }

    #[test]
    fn routing_sonar_uses_resolved_outputs_and_keeps_its_chat_bus() {
        let mut cfg = devices_cfg(true);
        cfg.audio_device = Some("sonar".into());
        cfg.chat_device = Some("SteelSeries Sonar - Chat".into());
        let mut inputs =
            AudioPlanInputs::from_config(&cfg, RoutingTargetKind::Monitor, None, SessionKind::Replay, false);
        inputs.sonar_outputs = vec![
            "SteelSeries Sonar - Gaming".into(),
            "SteelSeries Sonar - Media".into(),
        ];
        inputs.resolved_chat_output = Some("SteelSeries Sonar - Chat".into());
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.tracks[0].sources.len(), 2);
        assert_eq!(routing.clip_metadata().tracks[0].source_kind, "sonar_loopback");
        // The chat bus is excluded from the primary, so chat stays
        // separate even with chat_off on.
        assert_eq!(routing.chat_containment, "separate");
        assert!(!routing.tracks[1].suppressed);

        // A chat output inside the primary set would duplicate.
        inputs.resolved_chat_output = Some("SteelSeries Sonar - Gaming".into());
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_same_output_as_primary"));

        // No Sonar outputs: the primary is silent, chat survives.
        inputs.sonar_outputs = Vec::new();
        inputs.resolved_chat_output = Some("SteelSeries Sonar - Chat".into());
        let routing = plan_audio_sources(&inputs);
        assert_eq!(routing.tracks[0].reason.as_deref(), Some("sonar_outputs_unavailable"));
        assert!(!routing.tracks[1].suppressed);
    }

    #[test]
    fn clip_metadata_round_trips_through_the_metadata_value() {
        let cfg = applications_cfg(true);
        let routing = plan(&cfg, RoutingTargetKind::Monitor);
        let metadata = routing.clip_metadata();
        let back = AudioClipMetadata::from_metadata_value(&metadata.to_metadata_value()).unwrap();
        assert_eq!(back, metadata);
        assert!(AudioClipMetadata::from_metadata_value("not json").is_none());
        assert!(AudioClipMetadata::from_metadata_value("{\"v\":1}").is_none());
    }

    #[test]
    fn clip_metadata_v1_without_the_new_fields_still_parses() {
        // JSON written before the planner fields existed.
        let legacy = r#"{"v":1,"target":"monitor","audio_mode":"Applications","chat_off_fullscreen":true,"chat_off_source":"base","tracks":[{"i":0,"role":"system","source_kind":"loopback_device","source":"default","suppressed":false,"reason":null},{"i":1,"role":"chat","source_kind":"none","source":"","suppressed":true,"reason":"chat_off_fullscreen_monitor"}]}"#;
        let metadata = AudioClipMetadata::from_metadata_value(legacy).expect("legacy v1 parses");
        assert!(!metadata.primary_contains_chat);
        assert_eq!(metadata.chat_containment, "");
        assert_eq!(metadata.known_game_source, "");
        assert_eq!(metadata.track_role(0), Some(TrackRole::System));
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
    fn ffmpeg_args_default_skips_a_suppressed_primary() {
        // A silent primary must not be the track external players
        // open with: the first audible track becomes the default.
        let track = |i: usize, role: &str, suppressed: bool| ClipTrackMetadata {
            i,
            role: role.into(),
            source_kind: "none".into(),
            source: String::new(),
            suppressed,
            reason: suppressed.then(|| "primary_device_off".to_string()),
        };
        let metadata = AudioClipMetadata {
            v: 1,
            target: "monitor".into(),
            audio_mode: "Devices".into(),
            chat_off_fullscreen: Some(true),
            chat_off_source: "base".into(),
            primary_contains_chat: false,
            chat_containment: "separate".into(),
            known_game_source: "none".into(),
            tracks: vec![
                track(0, "system", true),
                track(1, "chat", false),
                track(2, "microphone", false),
            ],
        };
        let titles: Vec<String> = vec!["System".into(), "Chat".into(), "Microphone".into()];
        let joined = audio_stream_ffmpeg_args(&titles, Some(&metadata)).join(" ");
        assert!(joined.contains("-disposition:a:0 0"), "{joined}");
        assert!(joined.contains("-disposition:a:1 default"), "{joined}");
        assert!(joined.contains("-disposition:a:2 0"), "{joined}");

        // Editor-muted tracks are silent in the export too.
        let joined = audio_stream_ffmpeg_args_silenced(&titles, None, &[true, true, false]).join(" ");
        assert!(joined.contains("-disposition:a:0 0"), "{joined}");
        assert!(joined.contains("-disposition:a:1 0"), "{joined}");
        assert!(joined.contains("-disposition:a:2 default"), "{joined}");
    }

    #[test]
    fn planned_routing_is_marked_and_names_the_chat_caution() {
        // Monitor without a known game: containment is unknown and
        // the separate chat track is off by caution. The planned
        // routing (diagnostic before any session) must say both.
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Applications;
        cfg.chat_application = Some("Discord.exe".into());
        let inputs = AudioPlanInputs::from_config(
            &cfg,
            RoutingTargetKind::Monitor,
            Some("Primary display".into()),
            SessionKind::Replay,
            false,
        );
        let routing = planned_audio_routing(&inputs);
        assert!(routing.planned);
        assert_eq!(routing.chat_containment, "unknown");
        assert_eq!(routing.tracks[1].reason.as_deref(), Some("chat_off_fullscreen_monitor"));
        let lines = routing.summary_lines();
        assert!(lines[0].contains("planned=true"), "{lines:?}");
        assert!(lines[0].contains("started_unix_ms="), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("planned_note=")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("aviso_chat=")), "{lines:?}");

        // A recorded routing is not planned and carries no note.
        let recorded = plan_audio_sources(&inputs);
        assert!(!recorded.planned);
        assert!(recorded.summary_lines()[0].contains("planned=false"));
    }

    #[test]
    fn parses_metadata_and_titles_from_ffmpeg_info() {
        let metadata = AudioClipMetadata {
            v: 1,
            target: "monitor".into(),
            audio_mode: "Applications".into(),
            chat_off_fullscreen: Some(true),
            chat_off_source: "base".into(),
            primary_contains_chat: false,
            chat_containment: "unknown".into(),
            known_game_source: "none".into(),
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
    fn handler_name_is_the_title_fallback_for_older_ffmpeg() {
        // FFmpeg 6.1 writes the MP4 track name but does not expose
        // it in `ffmpeg -i` output; the handler name it does expose
        // carries the same label. A real title/name still wins, and
        // the generic SoundHandler is not a label.
        let parsed = parse_ffmpeg_clip_audio(
            "    Stream #0:1: Audio: aac (default)\n      Metadata:\n        handler_name    : System\n    Stream #0:2: Audio: aac\n      Metadata:\n        handler_name    : Chat\n        name            : Voice\n    Stream #0:3: Audio: aac\n      Metadata:\n        handler_name    : SoundHandler\n",
        );
        assert_eq!(
            parsed.stream_titles,
            [Some("System".into()), Some("Voice".into()), None]
        );
        assert_eq!(parsed.titles_for(3), ["System", "Voice", "Microphone"]);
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
            primary_contains_chat: false,
            chat_containment: "unknown".into(),
            known_game_source: "none".into(),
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
