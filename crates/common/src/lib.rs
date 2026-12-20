//! Shared configuration, IPC types, and platform services for ClipaAe.
#[cfg(windows)]
#[path = "platform/windows/autostart.rs"]
pub mod autostart;
#[cfg(not(windows))]
#[path = "platform/portable/autostart.rs"]
pub mod autostart;
pub mod diagnostics;
pub mod ipc;
#[cfg(windows)]
#[path = "platform/windows/processes.rs"]
pub mod processes;
#[cfg(not(windows))]
#[path = "platform/portable/processes.rs"]
pub mod processes;
pub mod platform;
#[cfg(any(target_os = "macos", test))]
#[path = "platform/macos/autostart_entry.rs"]
mod macos_autostart_entry;
pub mod tray_icon;

use global_hotkey::hotkey::HotKey;
use global_hotkey::hotkey::Code;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Capture target selection mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureMode {
    /// Record automatically when a known game process is running.
    GameDetection,
    /// Record the primary display without following foreground windows.
    #[cfg(windows)]
    #[serde(alias = "ActiveWindow")]
    ScreenCapture,
    /// Record whichever window is focused on native Unix backends.
    #[cfg(not(windows))]
    ActiveWindow,
}

/// Device routing remains the default for compatibility with existing settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioMode {
    #[default]
    Devices,
    Applications,
}

/// Screen corner for the on-screen save notice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayPosition {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

fn default_true() -> bool {
    true
}

fn default_share_target_mb() -> u32 {
    19
}

fn default_overlay_duration_secs() -> u32 {
    5
}

/// Capture gain for the microphone track, in percent (100 = unchanged).
pub fn default_mic_gain_percent() -> u32 {
    100
}

/// Highest microphone capture gain, in percent. Above +6 dB the noise
/// floor and clipping of a typical onboard mic rise fast.
pub const MIC_GAIN_MAX_PERCENT: u32 = 200;

/// Clamp a microphone gain percent into the supported range. Values
/// outside the range are clamped, never rejected, so an edited config
/// cannot break loading.
pub fn clamp_mic_gain_percent(percent: u32) -> u32 {
    percent.min(MIC_GAIN_MAX_PERCENT)
}

/// Apply a percent gain to interleaved S16 little-endian PCM in place,
/// saturating at full scale instead of wrapping. Pure and shared by
/// the recorder (microphone track only) and its tests.
pub fn apply_gain_s16(pcm: &mut [u8], percent: u32) {
    let percent = clamp_mic_gain_percent(percent);
    if percent == 100 {
        return;
    }
    for sample in pcm.chunks_exact_mut(2) {
        let value = i16::from_le_bytes([sample[0], sample[1]]) as i32;
        let scaled = value * percent as i32;
        // Round half away from zero, matching round(sample * percent / 100).
        let rounded = if scaled >= 0 { (scaled + 50) / 100 } else { (scaled - 50) / 100 };
        let clamped = rounded.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
        sample.copy_from_slice(&clamped.to_le_bytes());
    }
}

pub fn default_clip_filename_pattern() -> String {
    "ClipaAe_{jogo}_{hora}_{minuto}_{dia}_{mes}_{ano}".into()
}

/// The pre-release default had minute before hour; configs still
/// carrying it verbatim move to the corrected order.
const LEGACY_FILENAME_PATTERN: &str = "ClipaAe_{jogo}_{minuto}_{hora}_{dia}_{mes}_{ano}";

/// Local date/time parts used by clip file names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FilenameParts {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Expand a clip file name template. Unknown tokens stay literal; the
/// result is made safe for Windows file names (no `.mp4` suffix added).
pub fn format_clip_filename(pattern: &str, game: &str, parts: &FilenameParts) -> String {
    let pattern = if pattern.trim().is_empty() {
        default_clip_filename_pattern()
    } else {
        pattern.to_string()
    };
    let game_token = game.split_whitespace().collect::<Vec<_>>().join("_");
    let game_token = if game_token.is_empty() { "Clip".to_string() } else { game_token };
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut rest = pattern.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) => {
                let token = after[..close].trim().to_ascii_lowercase();
                match token.as_str() {
                    "jogo" | "game" => out.push_str(&game_token),
                    "ano" | "year" => out.push_str(&format!("{:04}", parts.year)),
                    "mes" | "month" => out.push_str(&format!("{:02}", parts.month)),
                    "dia" | "day" => out.push_str(&format!("{:02}", parts.day)),
                    "hora" | "hour" => out.push_str(&format!("{:02}", parts.hour)),
                    "minuto" | "minute" => out.push_str(&format!("{:02}", parts.minute)),
                    "segundo" | "second" => out.push_str(&format!("{:02}", parts.second)),
                    "app" => out.push_str("ClipaAe"),
                    _ => {
                        out.push('{');
                        out.push_str(&after[..close]);
                        out.push('}');
                    }
                }
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    sanitize_filename(&out)
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() { '-' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']).to_string();
    let capped: String = trimmed.chars().take(120).collect();
    if capped.is_empty() { "ClipaAe_clip".into() } else { capped }
}

/// Confirmation sound played when a clip or recording finishes saving.
/// `None` keeps the visual notification but stays silent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipSound {
    #[default]
    #[serde(alias = "default")]
    Classic,
    #[serde(alias = "button")]
    Click,
    #[serde(alias = "confirmation")]
    Chime,
    #[serde(alias = "tone11")]
    Bell,
    #[serde(alias = "tone33")]
    Deep,
    None,
}

/// Interface language. ClipaAe is Brazilian-first: PT-BR is the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "pt-BR")]
    PtBr,
    #[serde(rename = "en")]
    En,
}

impl Language {
    pub fn is_pt_br(self) -> bool {
        matches!(self, Language::PtBr)
    }
}

/// Recording quality preset: trades clip file size against image detail.
/// The base bitrate is the 1080p60 target; other resolutions and frame
/// rates scale from it (see `target_bitrate`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingQuality {
    /// ~45 MB per 30 s clip at 1080p60.
    Economy,
    /// ~75 MB per 30 s clip at 1080p60.
    #[default]
    Balanced,
    /// ~113 MB per 30 s clip at 1080p60.
    High,
}

impl RecordingQuality {
    /// Target video bitrate at 1080p60, in bits per second.
    pub fn base_bps(self) -> u64 {
        match self {
            RecordingQuality::Economy => 12_000_000,
            RecordingQuality::Balanced => 20_000_000,
            RecordingQuality::High => 30_000_000,
        }
    }
}

/// ClipaAe's signature red, used when no accent colour is stored yet.
pub fn default_accent_color() -> String {
    "#c20114".into()
}

/// The clipper starts with the app unless the user turns it off.
pub fn default_start_clipper_on_launch() -> bool {
    true
}

/// Per-recording overrides applied on top of clip settings (`None` inherits the clip value).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingProfile {
    pub fps: Option<u32>,
    pub height: Option<u32>,
    pub audio_mode: Option<AudioMode>,
    pub game_audio_enabled: Option<bool>,
    pub game_application: Option<String>,
    pub chat_application: Option<String>,
    pub chat_off_fullscreen: Option<bool>,
    pub audio_device: Option<String>,
    pub chat_device: Option<String>,
    pub mic_device: Option<String>,
    pub mic_gain_percent: Option<u32>,
}

/// User-selectable settings, stored as JSON in the platform's configuration directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub mode: CaptureMode,
    pub fps: u32,
    pub height: u32,
    /// Recording quality preset (clip file size vs image detail).
    #[serde(default)]
    pub quality: RecordingQuality,
    pub recording_hotkey: String,
    /// Length of the saved clip in seconds.
    pub buffer_secs: u32,
    /// Global hotkey that saves a clip, e.g. "Alt+S".
    pub hotkey: String,
    pub audio_mode: AudioMode,
    /// In application mode, capture the selected game's process tree.
    pub game_audio_enabled: bool,
    /// Wayland's window portal does not reveal the owning application. Select its audio explicitly.
    pub game_application: Option<String>,
    /// Executable filename, never a window title or persisted PID. None = chat off.
    pub chat_application: Option<String>,
    /// Avoid recording voice chat twice: on a full-screen capture
    /// whose primary track already carries the chat (or cannot be
    /// proven not to), the separate Chat track stays off. When the
    /// game is captured from its own process, or chat uses another
    /// output, the Chat track stays on.
    #[serde(default = "default_true")]
    pub chat_off_fullscreen: bool,
    /// Track 0 output device (`None` = default, `"off"` = silent, `"sonar"` = Sonar playback channels on Windows).
    pub audio_device: Option<String>,
    /// Track 1 (Chat): substring of output device name (`None` or `"off"` = silent, `"default"` = default output).
    pub chat_device: Option<String>,
    /// Track 2 (Microphone): substring of input device name (`None` or `"off"` = silent, `"default"` = default mic).
    pub mic_device: Option<String>,
    /// Capture gain applied to the microphone track of new clips, in
    /// percent (100 = unchanged, clamped to 0..=200 on load).
    #[serde(default = "default_mic_gain_percent")]
    pub mic_gain_percent: u32,
    /// Whether the recorder starts automatically at login (legacy field name).
    pub start_with_windows: bool,
    /// Show a system notification when a clip or recording finishes saving.
    pub notify_on_clip_saved: bool,
    /// Confirmation sound played when a clip or recording finishes saving.
    pub clip_sound: ClipSound,
    /// Show the on-screen overlay notice when a save finishes (Windows).
    #[serde(default = "default_true")]
    pub overlay_enabled: bool,
    /// Screen corner the overlay notice appears in.
    #[serde(default)]
    pub overlay_position: OverlayPosition,
    /// How long the overlay notice stays up, in seconds (2, 3 or 5).
    #[serde(default = "default_overlay_duration_secs")]
    pub overlay_duration_secs: u32,
    /// Include the saved clip's thumbnail in the overlay notice.
    #[serde(default = "default_true")]
    pub overlay_show_thumbnail: bool,
    /// Stretched-resolution handling for replay clips.
    #[serde(default)]
    pub stretch_mode: StretchMode,
    /// Size budget for the Ctrl+V share copy, in MB (19 = Discord,
    /// 15 = WhatsApp, 0 = no limit / quality-first).
    #[serde(default = "default_share_target_mb")]
    pub share_target_mb: u32,
    /// File name template for saved clips and recordings. Tokens:
    /// `{jogo}`, `{ano}`, `{mes}`, `{dia}`, `{hora}`, `{minuto}`,
    /// `{segundo}`, `{app}` (English aliases accepted too).
    #[serde(default = "default_clip_filename_pattern")]
    pub clip_filename_pattern: String,
    /// Interface language for the library, tray and notifications.
    pub language: Language,
    /// Accent colour as `#rrggbb`; drives the UI primary colour.
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    /// Start the replay clipper as soon as the app opens.
    #[serde(default = "default_start_clipper_on_launch")]
    pub start_clipper_on_launch: bool,
    /// Whether the first-run welcome flow has been completed or skipped.
    pub onboarding_done: bool,
    /// Where finished clips are stored.
    pub clips_dir: PathBuf,
    /// Executable names that count as games in `GameDetection` mode (case-insensitive).
    pub games: Vec<String>,
    /// Executable names the undetected-game prompt must never offer again.
    #[serde(default)]
    pub ignored_games: Vec<String>,
    /// Start ClipaAe elevated (administrator) so games running elevated
    /// (e.g. Fortnite with EAC) can be captured. Off by default.
    #[serde(default)]
    pub open_as_administrator: bool,
    /// Keys of elevated games the admin-game prompt must never offer
    /// again: lowercase executable name, or `title:<normalized title>`
    /// when the executable could not be identified.
    #[serde(default)]
    pub ignored_admin_games: Vec<String>,
    /// Cached real icons for configured games: lowercase exe name to a
    /// 32x32 PNG data URL, extracted by the UI from the running app.
    /// Purely cosmetic; missing entries fall back to a generic icon.
    #[serde(default)]
    pub game_icons: std::collections::HashMap<String, String>,
    /// Version of `default_games()` already merged into `games`. Older
    /// configs gain newer default games once, without losing edits.
    #[serde(default)]
    pub defaults_version: u32,
    /// Last app version whose "What's new" notes the user has seen.
    /// Empty means never recorded (fresh install or pre-0.1.5 config).
    #[serde(default)]
    pub last_seen_version: String,
    /// Identificador anonimo da instalacao (UUID v4), usado so pela
    /// telemetria. Gerado uma unica vez quando ausente e persistido;
    /// vazio so em configs anteriores a telemetria (o primeiro load
    /// gera e grava - ver `apply_telemetry_seed`).
    #[serde(default)]
    pub install_id: String,
    /// Telemetria anonima ligada (app_open, heartbeat, contagem de
    /// clips salvos). O instalador grava a escolha inicial da
    /// caixinha; quem atualiza pelo auto-update nunca ve a caixinha,
    /// entao o campo ausente nasce ligado (a mesma escolha padrao da
    /// caixinha marcada) e e gravado uma unica vez no primeiro load.
    /// Campo presente, true ou false, nunca e sobrescrito - nem por
    /// update, nem por instalacao manual por cima. O toggle nas
    /// Configuracoes e o mesmo pros dois publicos.
    #[serde(default = "default_true")]
    pub telemetry_enabled: bool,
    /// Per-recording overrides for full screen/game recordings.
    pub recording: RecordingProfile,
}

impl Default for Config {
    fn default() -> Self {
        let videos = platform::videos_dir();
        Self {
            mode: CaptureMode::GameDetection,
            fps: 60,
            height: 1080,
            quality: RecordingQuality::Balanced,
            recording_hotkey: "Alt+Shift+S".into(),
            buffer_secs: 60,
            hotkey: "Alt+S".into(),
            audio_mode: AudioMode::Devices,
            game_audio_enabled: true,
            game_application: None,
            chat_application: None,
            chat_off_fullscreen: true,
            audio_device: None,
            chat_device: None,
            mic_device: Some("default".into()),
            mic_gain_percent: default_mic_gain_percent(),
            start_with_windows: false,
            notify_on_clip_saved: true,
            clip_sound: ClipSound::Classic,
            overlay_enabled: true,
            overlay_position: OverlayPosition::TopRight,
            overlay_duration_secs: 5,
            overlay_show_thumbnail: true,
            stretch_mode: StretchMode::Auto,
            share_target_mb: default_share_target_mb(),
            clip_filename_pattern: default_clip_filename_pattern(),
            language: Language::PtBr,
            accent_color: default_accent_color(),
            start_clipper_on_launch: default_start_clipper_on_launch(),
            onboarding_done: false,
            clips_dir: videos.join("ClipaAe"),
            games: default_games(),
            ignored_games: Vec::new(),
            open_as_administrator: false,
            ignored_admin_games: Vec::new(),
            game_icons: std::collections::HashMap::new(),
            defaults_version: CURRENT_DEFAULTS_VERSION,
            last_seen_version: String::new(),
            // Vazio de proposito: quem gera e persiste e o load (uma
            // unica vez), para o id ficar estavel entre aberturas.
            install_id: String::new(),
            telemetry_enabled: true,
            recording: RecordingProfile::default(),
        }
    }
}

/// Map a process executable name to a friendly display name for clip grouping.
pub fn pretty_game_name(exe: &str) -> String {
    let lower = exe.to_ascii_lowercase();
    match lower.as_str() {
        "valorant-win64-shipping.exe" | "valorant.exe" => "VALORANT".into(),
        "league of legends.exe" => "League of Legends".into(),
        "cs2.exe" => "Counter-Strike 2".into(),
        "fortniteclient-win64-shipping.exe" => "Fortnite".into(),
        "r5apex.exe" => "Apex Legends".into(),
        "overwatch.exe" => "Overwatch".into(),
        "rocketleague.exe" => "Rocket League".into(),
        "gta5.exe" => "GTA V".into(),
        "marvel-win64-shipping.exe" => "Marvel Rivals".into(),
        "fc26.exe" => "EA Sports FC 26".into(),
        "fc27.exe" => "EA Sports FC 27".into(),
        "rainbowsix.exe" => "Rainbow Six Siege".into(),
        "robloxplayerbeta.exe" => "Roblox".into(),
        "brawlhalla.exe" => "Brawlhalla".into(),
        "le mans ultimate.exe" => "Le Mans Ultimate".into(),
        "acs.exe" | "assettocorsa.exe" => "Assetto Corsa".into(),
        "hollow knight silksong.exe" => "Hollow Knight: Silksong".into(),
        "hollow knight.exe" => "Hollow Knight".into(),
        "eldenring.exe" => "Elden Ring".into(),
        "cyberpunk2077.exe" => "Cyberpunk 2077".into(),
        "bg3.exe" | "bg3_dx11.exe" => "Baldur's Gate 3".into(),
        "rdr2.exe" => "Red Dead Redemption 2".into(),
        "witcher3.exe" => "The Witcher 3".into(),
        "stardew valley.exe" => "Stardew Valley".into(),
        "terraria.exe" => "Terraria".into(),
        "hades2.exe" => "Hades II".into(),
        "risk of rain 2.exe" => "Risk of Rain 2".into(),
        "palworld-win64-shipping.exe" => "Palworld".into(),
        "helldivers2.exe" => "Helldivers 2".into(),
        "b1-win64-shipping.exe" => "Black Myth: Wukong".into(),
        "minecraft.windows.exe" => "Minecraft".into(),
        "dead cells.exe" => "Dead Cells".into(),
        "celeste.exe" => "Celeste".into(),
        "gta5_enhanced.exe" => "GTA V Enhanced".into(),
        "deadbydaylight-win64-shipping.exe" => "Dead by Daylight".into(),
        _ => {
            // Unknown exe: drop the suffix and capitalise, so "brave.exe"
            // reads as "Brave" in the UI instead of a raw lowercase name.
            let base = exe.strip_suffix(".exe").or_else(|| exe.strip_suffix(".EXE")).unwrap_or(exe);
            let mut chars = base.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Games recognised out of the box; the UI can edit this list.
pub fn default_games() -> Vec<String> {
    [
        "League of Legends.exe",
        "VALORANT-Win64-Shipping.exe",
        "cs2.exe",
        "FortniteClient-Win64-Shipping.exe",
        "r5apex.exe",
        "Marvel-Win64-Shipping.exe",
        "RocketLeague.exe",
        "GTA5.exe",
        "FC26.exe",
        "FC27.exe",
        "RainbowSix.exe",
        "RobloxPlayerBeta.exe",
        "Brawlhalla.exe",
        "Le Mans Ultimate.exe",
        "acs.exe",
        "AssettoCorsa.exe",
        "Hollow Knight Silksong.exe",
        "Hollow Knight.exe",
        "eldenring.exe",
        "Cyberpunk2077.exe",
        "bg3.exe",
        "bg3_dx11.exe",
        "RDR2.exe",
        "witcher3.exe",
        "Stardew Valley.exe",
        "Terraria.exe",
        "Hades2.exe",
        "Risk of Rain 2.exe",
        "Palworld-Win64-Shipping.exe",
        "helldivers2.exe",
        "b1-Win64-Shipping.exe",
        "Minecraft.Windows.exe",
        "Dead Cells.exe",
        "Celeste.exe",
        "GTA5_Enhanced.exe",
        "Overwatch.exe",
        "DeadByDaylight-Win64-Shipping.exe",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Bump when `default_games()` grows so existing configs merge the new
/// entries once (see `apply_defaults_migration`).
pub const CURRENT_DEFAULTS_VERSION: u32 = 1;

/// Merge default games added since the config was written. Runs once per
/// version: entries the user removed afterwards stay removed, because the
/// bumped version is persisted on the next config save.
fn apply_defaults_migration(cfg: &mut Config) {
    if cfg.defaults_version >= CURRENT_DEFAULTS_VERSION {
        return;
    }
    for game in default_games() {
        if !cfg.games.iter().any(|g| g.eq_ignore_ascii_case(&game)) {
            cfg.games.push(game);
        }
    }
    cfg.defaults_version = CURRENT_DEFAULTS_VERSION;
}

/// Clamp the stored mic gain (base and recording override) into range.
fn normalize_mic_gain(cfg: &mut Config) {
    cfg.mic_gain_percent = clamp_mic_gain_percent(cfg.mic_gain_percent);
    if let Some(percent) = cfg.recording.mic_gain_percent {
        cfg.recording.mic_gain_percent = Some(clamp_mic_gain_percent(percent));
    }
}

/// Novo identificador anonimo de instalacao (UUID v4).
pub fn generate_install_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Migracao unica dos campos de telemetria. Semantica:
/// - `telemetry_enabled` ausente no JSON gravado: nasce ligado (a
///   mesma escolha padrao da caixinha marcada do instalador, que
///   quem atualiza pelo auto-update nunca ve) e o chamador persiste.
/// - `telemetry_enabled` presente, true ou false: intocado, sempre.
/// - `install_id` ausente ou vazio: gera um UUID novo uma unica vez.
///
/// Retorna `true` quando algo mudou e a config precisa ser gravada.
/// Depois da primeira gravacao os campos existem no JSON, entao a
/// migracao nao roda de novo e nenhuma escolha e sobrescrita.
fn apply_telemetry_seed(cfg: &mut Config, telemetry_present: bool) -> bool {
    let mut dirty = false;
    if !telemetry_present {
        cfg.telemetry_enabled = true;
        dirty = true;
    }
    if cfg.install_id.trim().is_empty() {
        cfg.install_id = generate_install_id();
        dirty = true;
    }
    dirty
}

/// The pre-0.1.0 default list. Configs still carrying exactly this set
/// never customized their games, so they move to the current defaults.
const LEGACY_DEFAULT_GAMES: [&str; 8] = [
    "VALORANT-Win64-Shipping.exe",
    "League of Legends.exe",
    "cs2.exe",
    "FortniteClient-Win64-Shipping.exe",
    "r5apex.exe",
    "Overwatch.exe",
    "RocketLeague.exe",
    "GTA5.exe",
];

const LEGACY_RECORDING_HOTKEY: &str = "Ctrl+Alt+R";

fn is_legacy_default_games(games: &[String]) -> bool {
    games.len() == LEGACY_DEFAULT_GAMES.len()
        && LEGACY_DEFAULT_GAMES.iter().all(|legacy| {
            games.iter().any(|g| g.eq_ignore_ascii_case(legacy))
        })
}

impl Config {
    /// Return effective settings for full recordings with every `Some` override applied.
    pub fn for_recording(&self) -> Config {
        let mut effective = self.clone();
        if let Some(fps) = self.recording.fps {
            effective.fps = fps;
        }
        if let Some(height) = self.recording.height {
            effective.height = height;
        }
        if let Some(audio_mode) = self.recording.audio_mode {
            effective.audio_mode = audio_mode;
        }
        if let Some(game_audio_enabled) = self.recording.game_audio_enabled {
            effective.game_audio_enabled = game_audio_enabled;
        }
        if let Some(game_application) = &self.recording.game_application {
            effective.game_application = (!game_application.is_empty()).then(|| game_application.clone());
        }
        if let Some(chat_application) = &self.recording.chat_application {
            effective.chat_application = (!chat_application.is_empty()).then(|| chat_application.clone());
        }
        if let Some(chat_off_fullscreen) = self.recording.chat_off_fullscreen {
            effective.chat_off_fullscreen = chat_off_fullscreen;
        }
        if let Some(audio_device) = &self.recording.audio_device {
            effective.audio_device = Some(audio_device.clone());
        }
        if let Some(chat_device) = &self.recording.chat_device {
            effective.chat_device = Some(chat_device.clone());
        }
        if let Some(mic_device) = &self.recording.mic_device {
            effective.mic_device = Some(mic_device.clone());
        }
        effective.mic_gain_percent = clamp_mic_gain_percent(self.mic_gain_percent);
        if let Some(mic_gain_percent) = self.recording.mic_gain_percent {
            effective.mic_gain_percent = clamp_mic_gain_percent(mic_gain_percent);
        }
        effective
    }

    #[cfg(windows)]
    pub fn validate_recording_shortcut(&self) -> Result<(), String> {
        let recording = parse_hotkey(&self.recording_hotkey)?;
        if recording.id() == parse_hotkey(&self.hotkey)?.id() {
            return Err("Choose different shortcuts for Save Clip and Start / Stop Recording".into());
        }
        Ok(())
    }

    pub fn validate_audio(&self) -> Result<(), String> {
        if self.audio_mode == AudioMode::Applications {
            if !processes::application_loopback_supported() {
                return Err(if cfg!(windows) { "Application audio requires Windows build 20348 or later. Select Devices instead." }
                    else { "The native application audio runtime is missing. Reinstall ClipaAe or select Devices." }.into());
            }
            if self.chat_application.as_deref().is_some_and(|exe| !processes::valid_executable(exe)) {
                return Err("Select a chat executable filename such as Chat.exe, not a window title or file path.".into());
            }
            #[cfg(unix)]
            if self.game_application.as_deref().is_some_and(|exe| !processes::valid_executable(exe)) {
                return Err("Choose the game's audio application identifier, without a file path.".into());
            }
        }
        Ok(())
    }

    pub fn dir() -> PathBuf {
        platform::config_dir()
    }

    pub fn path() -> PathBuf {
        Self::dir().join("config.json")
    }

    /// Load the config, writing the defaults on first run.
    ///
    /// Mixed-elevation safety: a config file that exists but cannot be
    /// read or parsed (e.g. created by an administrator instance) is
    /// never overwritten or reset. Defaults are used in memory and the
    /// problem is exposed through [`config_load_problem`] so the UI can
    /// warn instead of failing silently.
    pub fn load() -> Self {
        set_config_load_problem(None);
        // `telemetry_present` diz se o JSON gravado ja tinha o campo
        // telemetry_enabled. Sem isso nao da pra distinguir "campo
        // ausente" (cria ligado uma vez) de "campo presente" (intocado).
        let (mut cfg, writable, telemetry_present) = match std::fs::read_to_string(Self::path()) {
            Ok(s) => match serde_json::from_str(&s) {
                Ok(cfg) => {
                    let present = serde_json::from_str::<serde_json::Value>(&s)
                        .map(|v| v.get("telemetry_enabled").is_some())
                        .unwrap_or(true);
                    (cfg, true, present)
                }
                Err(_) => {
                    // Preserve the unreadable file before anything can
                    // overwrite it: the defaults returned here are
                    // routinely saved back by the UI (e.g. the
                    // what's-new "mark seen" write), which would
                    // otherwise destroy the only copy of the user's
                    // settings without a trace.
                    let backed_up = preserve_unreadable_config();
                    set_config_load_problem(Some(if backed_up {
                        "Teu arquivo de configurações está ilegível. Uma cópia de segurança foi guardada ao lado dele (config.json.bak-ilegivel) e o ClipaAe está usando os padrões por enquanto.".into()
                    } else {
                        "Teu arquivo de configurações está ilegível e foi mantido como está. O ClipaAe está usando os padrões por enquanto.".into()
                    }));
                    (Self::default(), false, true)
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let c = Self::default();
                note_config_save_result(c.save());
                (c, true, true)
            }
            Err(e) => {
                set_config_load_problem(Some(if e.kind() == std::io::ErrorKind::PermissionDenied {
                    "Não consegui ler tuas configurações (acesso negado). O arquivo foi mantido e o ClipaAe está usando os padrões por enquanto. Reinicia como administrador ou confere as permissões da pasta.".into()
                } else {
                    format!("Não consegui ler tuas configurações ({e}). O arquivo foi mantido e o ClipaAe está usando os padrões por enquanto.")
                }));
                (Self::default(), false, true)
            }
        };
        if !writable {
            // Config ilegivel: os padroes valem em memoria, mas a
            // telemetria fica desligada - nao da pra saber se a
            // escolha gravada (que nao conseguimos ler) era desligar,
            // e privacidade nao se presume ligada.
            cfg.telemetry_enabled = false;
            return cfg;
        }
        // Mic gain outside 0..=200 (hand-edited config) is clamped,
        // not rejected; the clamped value persists on the next save.
        normalize_mic_gain(&mut cfg);
        if is_legacy_default_games(&cfg.games) {
            cfg.games = default_games();
            note_config_save_result(cfg.save());
        }
        // Default games added after this config was written join the list
        // once. Not saved here: the merge is idempotent and the bumped
        // version persists on the next config save.
        apply_defaults_migration(&mut cfg);
        // Telemetria, migracao unica: campo ausente cria ligado (a
        // mesma escolha padrao da caixinha marcada do instalador) e
        // persiste; campo presente, true ou false, nunca e mexido.
        // Vale pro auto-update silencioso e pra instalacao manual por
        // cima: a escolha ja gravada sempre vence.
        if apply_telemetry_seed(&mut cfg, telemetry_present) {
            note_config_save_result(cfg.save());
        }
        // The WhatsApp share preset grew from 15 MB to 49 MB; move anyone
        // who had picked the old preset to the new one.
        if cfg.share_target_mb == 15 {
            cfg.share_target_mb = 49;
            note_config_save_result(cfg.save());
        }
        if cfg.clip_filename_pattern == LEGACY_FILENAME_PATTERN {
            cfg.clip_filename_pattern = default_clip_filename_pattern();
            note_config_save_result(cfg.save());
        }
        // Ctrl+Alt+R was the old recording default, but the NVIDIA overlay
        // grabs that combination, so registration failed for GeForce users.
        // Move anyone still on the untouched legacy default to Alt+Shift+S;
        // a shortcut the user picked themselves is never rewritten.
        if cfg.recording_hotkey.eq_ignore_ascii_case(LEGACY_RECORDING_HOTKEY) {
            cfg.recording_hotkey = "Alt+Shift+S".into();
            note_config_save_result(cfg.save());
        }
        // Configs migrated from Encore still point the clips folder at the
        // old Videos\\Encore default. Move only that untouched legacy
        // default; a folder the user picked themselves is never rewritten.
        if let Some(moved) = migrated_clips_dir(&cfg.clips_dir, &platform::videos_dir()) {
            cfg.clips_dir = moved;
            note_config_save_result(cfg.save());
        }
        cfg
    }


    pub fn save(&self) -> std::io::Result<()> {
        // If this process fell back to defaults because the stored
        // config was unreadable, keep a backup of that file before
        // the rename below replaces it.
        if config_preserved_unreadable() {
            preserve_unreadable_config();
        }
        std::fs::create_dir_all(Self::dir())?;
        let text = serde_json::to_string_pretty(self).unwrap();
        // Write to a unique sibling and rename over the target, so a
        // failed write (e.g. the existing file belongs to an elevated
        // instance) never truncates or destroys the previous config.
        let tmp = Self::dir().join(format!("config.json.tmp-{}", std::process::id()));
        std::fs::write(&tmp, text)?;
        match std::fs::rename(&tmp, Self::path()) {
            Ok(()) => {
                set_config_preserved_unreadable(false);
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }
}


/// Human-readable problem from the last [`Config::load`], if any:
/// an unreadable/unparseable config file that was preserved, or a
/// migration save the OS refused. `None` when the config loaded cleanly.
pub fn config_load_problem() -> Option<String> {
    CONFIG_LOAD_PROBLEM.lock().unwrap().clone()
}

static CONFIG_LOAD_PROBLEM: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// True while this process is running on in-memory defaults because
/// the stored config could not be parsed. The next successful save
/// clears it (after backing the unreadable file up).
static CONFIG_PRESERVED_UNREADABLE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn config_preserved_unreadable() -> bool {
    CONFIG_PRESERVED_UNREADABLE.load(std::sync::atomic::Ordering::Relaxed)
}

fn set_config_preserved_unreadable(value: bool) {
    CONFIG_PRESERVED_UNREADABLE.store(value, std::sync::atomic::Ordering::Relaxed);
}

/// Copy an unparseable `config.json` to `config.json.bak-ilegivel`
/// (once; an existing backup is never replaced) so a later save of
/// the in-memory defaults cannot destroy the user's only copy.
/// Returns whether a backup exists afterwards.
fn preserve_unreadable_config() -> bool {
    set_config_preserved_unreadable(true);
    let backup = Config::dir().join("config.json.bak-ilegivel");
    if backup.exists() {
        return true;
    }
    std::fs::copy(Config::path(), &backup).is_ok()
}

fn set_config_load_problem(problem: Option<String>) {
    *CONFIG_LOAD_PROBLEM.lock().unwrap() = problem;
}

fn note_config_save_result(result: std::io::Result<()>) {
    if let Err(e) = result {
        set_config_load_problem(Some(if e.kind() == std::io::ErrorKind::PermissionDenied {
            "Não consegui salvar as configurações (acesso negado). Reinicia como administrador ou confere as permissões da pasta.".into()
        } else {
            format!("Não consegui salvar as configurações ({e}).")
        }));
    }
}

/// Move `from` to `to`, merging without overwriting: an absent target is a
/// plain rename; an existing target receives only non-colliding entries and
/// collisions stay behind. Best-effort — failures leave data where it was.
fn move_dir_contents(from: &Path, to: &Path) {
    if !from.is_dir() {
        return;
    }
    if !to.exists() && std::fs::rename(from, to).is_ok() {
        return;
    }
    if std::fs::create_dir_all(to).is_err() {
        return;
    }
    if let Ok(entries) = std::fs::read_dir(from) {
        for entry in entries.flatten() {
            let dest = to.join(entry.file_name());
            if !dest.exists() {
                let _ = std::fs::rename(entry.path(), dest);
            }
        }
    }
    let _ = std::fs::remove_dir(from);
}

/// Compute even encoded dimensions from source size and `target_height` (`0` or `>= src_h` = native).
/// How the recorder treats games running a stretched resolution
/// (e.g. CS2/Valorant at 1280x960 stretched to a 16:9 monitor): the
/// captured frame is 4:3 but the player sees it stretched full-screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StretchMode {
    /// Stretch when the game window fills the monitor and the frame
    /// aspect differs from the monitor aspect (fullscreen stretched).
    #[default]
    Auto,
    /// Always stretch to the monitor aspect when aspects differ.
    Always,
    /// Never stretch; keep the captured aspect.
    Never,
}

/// Output dimensions for a capture. Without stretch this is
/// `scale_dimensions`. With stretch, the output takes the display's
/// aspect (scaled to the target height, never above the display
/// size), so a 1280x960 frame on a 1920x1080 monitor encodes as
/// 1920x1080 — what the player actually sees.
pub fn output_dimensions(
    src_w: u32,
    src_h: u32,
    target_height: u32,
    display: Option<(u32, u32)>,
    stretch: bool,
) -> (u32, u32) {
    if stretch {
        if let Some((dw, dh)) = display {
            if dw > 0 && dh > 0 {
                let src_aspect = src_w as f64 / src_h.max(1) as f64;
                let display_aspect = dw as f64 / dh as f64;
                if (src_aspect - display_aspect).abs() / display_aspect > 0.01 {
                    return scale_dimensions(dw, dh, target_height);
                }
            }
        }
    }
    scale_dimensions(src_w, src_h, target_height)
}

pub fn scale_dimensions(src_w: u32, src_h: u32, target_height: u32) -> (u32, u32) {
    let sw = (src_w & !1).max(2);
    let sh = (src_h & !1).max(2);
    if target_height == 0 || target_height >= sh {
        return (sw, sh);
    }
    let oh = (target_height & !1).max(2);
    let ow = ((((sw as u64) * (oh as u64) + (sh as u64 / 2)) / (sh as u64)) as u32 & !1).max(2);
    (ow, oh)
}

/// Target video bitrate for an output size, frame rate and quality preset.
///
/// Scaling is sublinear (pixel-rate ratio to the 0.8 power): doubling the
/// resolution or frame rate needs less than double the bitrate for the
/// same perceived quality, so 1440p and 120 FPS clips do not balloon.
pub fn target_bitrate(out_w: u32, out_h: u32, fps: u32, quality: RecordingQuality) -> u32 {
    let px_per_sec = (out_w as f64) * (out_h as f64) * (fps.max(1) as f64);
    let base_px = 1920.0 * 1080.0 * 60.0;
    let scaled = quality.base_bps() as f64 * (px_per_sec / base_px).powf(0.8);
    scaled.round().clamp(6_000_000.0, 45_000_000.0) as u32
}

/// Locate FFmpeg in a bundle, development checkout, or PATH.
pub fn ffmpeg_path() -> PathBuf {
    platform::ffmpeg_path()
}

fn is_supported_key(code: Code) -> bool {
    matches!(
        code,
        Code::KeyA
            | Code::KeyB
            | Code::KeyC
            | Code::KeyD
            | Code::KeyE
            | Code::KeyF
            | Code::KeyG
            | Code::KeyH
            | Code::KeyI
            | Code::KeyJ
            | Code::KeyK
            | Code::KeyL
            | Code::KeyM
            | Code::KeyN
            | Code::KeyO
            | Code::KeyP
            | Code::KeyQ
            | Code::KeyR
            | Code::KeyS
            | Code::KeyT
            | Code::KeyU
            | Code::KeyV
            | Code::KeyW
            | Code::KeyX
            | Code::KeyY
            | Code::KeyZ
            | Code::Digit0
            | Code::Digit1
            | Code::Digit2
            | Code::Digit3
            | Code::Digit4
            | Code::Digit5
            | Code::Digit6
            | Code::Digit7
            | Code::Digit8
            | Code::Digit9
            | Code::Equal
            | Code::Comma
            | Code::Minus
            | Code::Period
            | Code::Semicolon
            | Code::Slash
            | Code::Backquote
            | Code::BracketLeft
            | Code::Backslash
            | Code::BracketRight
            | Code::Quote
            | Code::IntlBackslash
            | Code::IntlRo
            | Code::IntlYen
            | Code::Backspace
            | Code::Tab
            | Code::Space
            | Code::Enter
            | Code::CapsLock
            | Code::ContextMenu
            | Code::Convert
            | Code::KanaMode
            | Code::NonConvert
            | Code::Escape
            | Code::PageUp
            | Code::PageDown
            | Code::End
            | Code::Home
            | Code::ArrowLeft
            | Code::ArrowUp
            | Code::ArrowRight
            | Code::ArrowDown
            | Code::PrintScreen
            | Code::Insert
            | Code::Delete
            | Code::Help
            | Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
            | Code::F13
            | Code::F14
            | Code::F15
            | Code::F16
            | Code::F17
            | Code::F18
            | Code::F19
            | Code::F20
            | Code::F21
            | Code::F22
            | Code::F23
            | Code::F24
            | Code::NumLock
            | Code::Numpad0
            | Code::Numpad1
            | Code::Numpad2
            | Code::Numpad3
            | Code::Numpad4
            | Code::Numpad5
            | Code::Numpad6
            | Code::Numpad7
            | Code::Numpad8
            | Code::Numpad9
            | Code::NumpadAdd
            | Code::NumpadClear
            | Code::NumpadComma
            | Code::NumpadDecimal
            | Code::NumpadDivide
            | Code::NumpadEnter
            | Code::NumpadEqual
            | Code::NumpadMultiply
            | Code::NumpadSubtract
            | Code::ScrollLock
            | Code::BrowserBack
            | Code::BrowserFavorites
            | Code::BrowserForward
            | Code::BrowserHome
            | Code::BrowserRefresh
            | Code::BrowserSearch
            | Code::BrowserStop
            | Code::LaunchApp1
            | Code::LaunchApp2
            | Code::LaunchMail
            | Code::MediaSelect
            | Code::Sleep
            | Code::AudioVolumeDown
            | Code::AudioVolumeUp
            | Code::AudioVolumeMute
            | Code::MediaPlay
            | Code::MediaPause
            | Code::MediaPlayPause
            | Code::MediaStop
            | Code::MediaTrackNext
            | Code::MediaTrackPrevious
            | Code::Pause
    )
}

/// Parse a global hotkey, applying RegisterHotKey restrictions on Windows.
pub fn parse_hotkey(s: &str) -> Result<HotKey, String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err("Hotkey cannot be empty".into());
    }
    let hk = HotKey::from_str(trimmed).map_err(|_| {
        format!("Invalid hotkey '{trimmed}'. Please pick a valid key combination in Settings.")
    })?;
    if !is_supported_key(hk.key) {
        return Err(format!(
            "Unsupported hotkey key '{}' in '{trimmed}'. Please pick another hotkey in Settings.",
            hk.key
        ));
    }
    Ok(hk)
}

pub fn validate_hotkey(s: &str) -> Result<(), String> {
    parse_hotkey(s).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_encore_clips_dir_moves_to_clipaae() {
        let videos = std::path::Path::new("/home/user/Videos");
        assert_eq!(
            migrated_clips_dir(&videos.join("Encore"), videos),
            Some(videos.join("ClipaAe"))
        );
        assert_eq!(migrated_clips_dir(&videos.join("ClipaAe"), videos), None);
        assert_eq!(migrated_clips_dir(std::path::Path::new("/mnt/games/clips"), videos), None);
        // A user folder that merely ends in Encore elsewhere is untouched.
        assert_eq!(migrated_clips_dir(std::path::Path::new("/mnt/Encore"), videos), None);
    }

    #[test]
    fn hotkey_failure_cache_remembers_and_clears() {
        let mut cache = HotkeyFailureCache::new();
        assert_eq!(cache.cached_error("Shift+F10"), None);
        cache.record_failure("Shift+F10", "already registered".into());
        assert_eq!(cache.cached_error("Shift+F10").as_deref(), Some("already registered"));
        assert_eq!(cache.cached_error("Alt+S"), None);
        cache.record_success("Shift+F10");
        assert_eq!(cache.cached_error("Shift+F10"), None);
    }

    #[test]
    fn recording_profile_inherits_empty_and_applies_individual_overrides() {
        let mut base = Config {
            fps: 60,
            height: 1080,
            audio_mode: AudioMode::Devices,
            game_audio_enabled: true,
            game_application: Some("game.exe".into()),
            chat_application: Some("Discord.exe".into()),
            audio_device: Some("Headphones".into()),
            chat_device: Some("ChatMix".into()),
            mic_device: Some("Mic".into()),
            ..Config::default()
        };
        assert_eq!(base.for_recording(), base);

        base.recording.fps = Some(30);
        let eff = base.for_recording();
        assert_eq!(eff.fps, 30);
        assert_eq!(eff.height, 1080);

        base.recording = RecordingProfile { height: Some(720), ..Default::default() };
        assert_eq!(base.for_recording().height, 720);
        assert_eq!(base.for_recording().fps, 60);

        base.recording = RecordingProfile { audio_mode: Some(AudioMode::Applications), ..Default::default() };
        assert_eq!(base.for_recording().audio_mode, AudioMode::Applications);

        base.recording = RecordingProfile { game_audio_enabled: Some(false), ..Default::default() };
        assert!(!base.for_recording().game_audio_enabled);

        base.recording = RecordingProfile { game_application: Some("other.exe".into()), ..Default::default() };
        assert_eq!(base.for_recording().game_application.as_deref(), Some("other.exe"));

        base.recording = RecordingProfile { chat_application: Some("TeamSpeak.exe".into()), ..Default::default() };
        assert_eq!(base.for_recording().chat_application.as_deref(), Some("TeamSpeak.exe"));

        base.recording = RecordingProfile { audio_device: Some("off".into()), ..Default::default() };
        assert_eq!(base.for_recording().audio_device.as_deref(), Some("off"));

        base.recording = RecordingProfile { chat_device: Some("off".into()), ..Default::default() };
        assert_eq!(base.for_recording().chat_device.as_deref(), Some("off"));

        base.recording = RecordingProfile { mic_device: Some("off".into()), ..Default::default() };
        assert_eq!(base.for_recording().mic_device.as_deref(), Some("off"));
    }

    #[test]
    fn mic_gain_defaults_to_100_and_clamps_on_load() {
        // Older configs without the field load at 100%.
        let old: Config = serde_json::from_str(r#"{"fps":60}"#).unwrap();
        assert_eq!(old.mic_gain_percent, 100);
        assert_eq!(old.recording.mic_gain_percent, None);

        // Out-of-range values are clamped, not rejected.
        let mut cfg: Config = serde_json::from_str(
            r#"{"mic_gain_percent":250,"recording":{"mic_gain_percent":999}}"#,
        )
        .unwrap();
        normalize_mic_gain(&mut cfg);
        assert_eq!(cfg.mic_gain_percent, 200);
        assert_eq!(cfg.recording.mic_gain_percent, Some(200));

        // The recording override wins over the clip value, clamped.
        let mut base = Config { mic_gain_percent: 150, ..Config::default() };
        assert_eq!(base.for_recording().mic_gain_percent, 150);
        base.recording.mic_gain_percent = Some(80);
        assert_eq!(base.for_recording().mic_gain_percent, 80);
        base.recording.mic_gain_percent = Some(500);
        assert_eq!(base.for_recording().mic_gain_percent, 200);
        // No override inherits the (clamped) clip value.
        base.recording.mic_gain_percent = None;
        base.mic_gain_percent = 300;
        assert_eq!(base.for_recording().mic_gain_percent, 200);
    }

    fn pcm_of(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn samples_of(pcm: &[u8]) -> Vec<i16> {
        pcm.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]])).collect()
    }

    #[test]
    fn mic_gain_s16_zero_half_unity_double_and_saturation() {
        let input = [0, 1000, -1000, 20000, -20000, 32767, -32768, 1001, -1001];

        let mut zeroed = pcm_of(&input);
        apply_gain_s16(&mut zeroed, 0);
        assert_eq!(samples_of(&zeroed), vec![0; input.len()]);

        let mut halved = pcm_of(&input);
        apply_gain_s16(&mut halved, 50);
        assert_eq!(samples_of(&halved), vec![0, 500, -500, 10000, -10000, 16384, -16384, 501, -501]);

        let mut unity = pcm_of(&input);
        apply_gain_s16(&mut unity, 100);
        assert_eq!(samples_of(&unity), input);

        let mut doubled = pcm_of(&input);
        apply_gain_s16(&mut doubled, 200);
        // Doubling saturates at full scale instead of wrapping.
        assert_eq!(samples_of(&doubled), vec![0, 2000, -2000, 32767, -32768, 32767, -32768, 2002, -2002]);

        // Percent above the ceiling behaves as 200.
        let mut clamped = pcm_of(&input);
        apply_gain_s16(&mut clamped, 400);
        assert_eq!(samples_of(&clamped), samples_of(&doubled));
    }

    #[test]
    fn preview_recording_fields_do_not_override_shared_capture_settings() {
        let config: Config = serde_json::from_str(r#"{
            "height": 720, "fps": 30, "audio_device": "Headphones",
            "recording_height": 0, "recording_audio_device": "off", "recording_separate_audio": false
        }"#).unwrap();
        assert_eq!((config.height, config.fps), (720, 30));
        assert_eq!(config.audio_device.as_deref(), Some("Headphones"));
        let saved = serde_json::to_value(config).unwrap();
        assert!(saved.get("recording_height").is_none());
        assert!(saved.get("recording_audio_device").is_none());
        assert!(saved.get("recording_separate_audio").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn window_settings_migrate_to_screen_capture_without_losing_other_settings() {
        let config: Config = serde_json::from_str(r#"{"mode":"ActiveWindow","fps":120,"buffer_secs":30,"hotkey":"Ctrl+Alt+S"}"#).unwrap();
        assert_eq!(config.mode, CaptureMode::ScreenCapture);
        assert_eq!(config.fps, 120);
        assert_eq!(config.buffer_secs, 30);
        assert_eq!(config.hotkey, "Ctrl+Alt+S");
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["mode"], "ScreenCapture");
        assert_eq!(serde_json::from_value::<Config>(saved).unwrap().mode, CaptureMode::ScreenCapture);
    }

    #[test]
    fn output_dimensions_stretches_to_display_aspect() {
        // 1280x960 on a 1920x1080 monitor, stretch on -> 1920x1080.
        assert_eq!(output_dimensions(1280, 960, 1080, Some((1920, 1080)), true), (1920, 1080));
        // Same, stretch off -> keeps 4:3.
        assert_eq!(output_dimensions(1280, 960, 1080, Some((1920, 1080)), false), (1280, 960));
        // Matching aspects are untouched even with stretch on.
        assert_eq!(output_dimensions(1920, 1080, 720, Some((1920, 1080)), true), (1280, 720));
        // Target height applies to the stretched output.
        assert_eq!(output_dimensions(1280, 960, 720, Some((1920, 1080)), true), (1280, 720));
        // No display info -> plain scaling.
        assert_eq!(output_dimensions(1280, 960, 1080, None, true), (1280, 960));
    }

    #[test]
    fn scale_dimensions_preserves_aspect_and_even_alignment() {
        assert_eq!(scale_dimensions(1920, 1200, 0), (1920, 1200));
        assert_eq!(scale_dimensions(1920, 1200, 1440), (1920, 1200)); // never upscale
        assert_eq!(scale_dimensions(1920, 1200, 1080), (1728, 1080));
        assert_eq!(scale_dimensions(1920, 1200, 720), (1152, 720));
        assert_eq!(scale_dimensions(1920, 1080, 720), (1280, 720));
        assert_eq!(scale_dimensions(2560, 1440, 1080), (1920, 1080));
        assert_eq!(scale_dimensions(1919, 1079, 0), (1918, 1078));
    }


    #[test]
    fn defaults_migration_appends_missing_games_once() {
        let mut cfg = Config {
            games: vec!["cs2.exe".into(), "my custom game.exe".into()],
            defaults_version: 0,
            ..Config::default()
        };
        apply_defaults_migration(&mut cfg);
        assert_eq!(cfg.defaults_version, CURRENT_DEFAULTS_VERSION);
        // Custom entries survive, missing defaults join, nothing duplicates.
        assert!(cfg.games.iter().any(|g| g == "my custom game.exe"));
        assert!(cfg.games.iter().any(|g| g == "Hollow Knight Silksong.exe"));
        assert_eq!(cfg.games.iter().filter(|g| g.eq_ignore_ascii_case("cs2.exe")).count(), 1);
        let count = cfg.games.len();
        // A game removed after the migration stays removed.
        cfg.games.retain(|g| g != "Hollow Knight Silksong.exe");
        apply_defaults_migration(&mut cfg);
        assert_eq!(cfg.games.len(), count - 1);
        assert!(!cfg.games.iter().any(|g| g == "Hollow Knight Silksong.exe"));
    }

    #[test]
    fn telemetry_seed_creates_enabled_once_and_never_overwrites() {
        // Campo ausente (auto-update silencioso, config antiga):
        // nasce ligado e gera install_id, pedindo a gravacao unica.
        let mut cfg: Config = serde_json::from_str(r#"{"fps":60}"#).unwrap();
        assert!(cfg.telemetry_enabled, "serde default ja entra ligado");
        assert!(cfg.install_id.is_empty());
        assert!(apply_telemetry_seed(&mut cfg, false));
        assert!(cfg.telemetry_enabled);
        let parsed = uuid::Uuid::parse_str(&cfg.install_id).unwrap();
        assert_eq!(parsed.get_version_num(), 4);
        // Segunda vez (campos ja gravados): nada muda.
        let id = cfg.install_id.clone();
        assert!(!apply_telemetry_seed(&mut cfg, true));
        assert_eq!(cfg.install_id, id);

        // Campo presente desligado (escolha do instalador ou do
        // toggle): intocado, mesmo com a migracao rodando.
        let mut off: Config =
            serde_json::from_str(r#"{"telemetry_enabled":false,"install_id":"abc"}"#).unwrap();
        assert!(!apply_telemetry_seed(&mut off, true));
        assert!(!off.telemetry_enabled);
        assert_eq!(off.install_id, "abc");

        // Campo presente ligado: idem, intocado.
        let mut on: Config =
            serde_json::from_str(r#"{"telemetry_enabled":true,"install_id":"abc"}"#).unwrap();
        assert!(!apply_telemetry_seed(&mut on, true));
        assert!(on.telemetry_enabled);

        // install_id vazio com telemetria ja escolhida: gera o id
        // sem mexer na escolha.
        let mut no_id: Config = serde_json::from_str(r#"{"telemetry_enabled":false}"#).unwrap();
        assert!(apply_telemetry_seed(&mut no_id, true));
        assert!(!no_id.telemetry_enabled);
        assert!(uuid::Uuid::parse_str(&no_id.install_id).is_ok());
    }

    #[test]
    fn telemetry_fields_roundtrip_through_json() {
        let mut cfg = Config::default();
        cfg.install_id = "123e4567-e89b-42d3-a456-426614174000".into();
        cfg.telemetry_enabled = false;
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.install_id, cfg.install_id);
        assert!(!back.telemetry_enabled);
    }

    #[test]
    fn pretty_names_cover_the_new_default_games() {
        assert_eq!(pretty_game_name("Hollow Knight Silksong.exe"), "Hollow Knight: Silksong");
        assert_eq!(pretty_game_name("b1-Win64-Shipping.exe"), "Black Myth: Wukong");
        assert_eq!(pretty_game_name("Minecraft.Windows.exe"), "Minecraft");
        assert_eq!(pretty_game_name("DeadByDaylight-Win64-Shipping.exe"), "Dead by Daylight");
        assert_eq!(pretty_game_name("bg3_dx11.exe"), "Baldur's Gate 3");
        // Unknown exes lose the suffix and get a capital first letter.
        assert_eq!(pretty_game_name("brave.exe"), "Brave");
        assert_eq!(pretty_game_name("some game.exe"), "Some game");
        for game in default_games() {
            assert!(!pretty_game_name(&game).to_lowercase().ends_with(".exe"), "{game}");
        }
    }

    #[test]
    fn game_icons_roundtrip_and_default_empty_for_old_configs() {
        let mut cfg = Config::default();
        cfg.game_icons.insert(
            "brawlhalla.exe".into(),
            "data:image/png;base64,iVBORw0KGgo=".into(),
        );
        let json = serde_json::to_string(&cfg).unwrap();
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(
            back.game_icons.get("brawlhalla.exe").map(String::as_str),
            Some("data:image/png;base64,iVBORw0KGgo=")
        );
        // Configs written before the icon cache existed load with none.
        let old: Config = serde_json::from_str(r#"{"fps":60}"#).unwrap();
        assert!(old.game_icons.is_empty());
    }

    #[test]
    fn move_dir_contents_merges_without_overwriting() {
        let base = std::env::temp_dir().join(format!("clipaae_move_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let from = base.join("Encore");
        let to = base.join("ClipaAe");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("a.mp4"), b"old").unwrap();
        std::fs::write(from.join("b.mp4"), b"new").unwrap();
        std::fs::write(to.join("a.mp4"), b"keep").unwrap();
        move_dir_contents(&from, &to);
        assert_eq!(std::fs::read(to.join("a.mp4")).unwrap(), b"keep");
        assert_eq!(std::fs::read(to.join("b.mp4")).unwrap(), b"new");
        assert!(from.join("a.mp4").exists(), "collisions stay behind");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn target_bitrate_scales_within_bounds() {
        use RecordingQuality::{Balanced, Economy, High};
        // Presets at the 1080p60 baseline.
        assert_eq!(target_bitrate(1920, 1080, 60, Economy), 12_000_000);
        assert_eq!(target_bitrate(1920, 1080, 60, Balanced), 20_000_000);
        assert_eq!(target_bitrate(1920, 1080, 60, High), 30_000_000);
        // Sublinear scaling: 1440p60 and 1080p120 stay well under the
        // old linear targets (53 Mbps and 60 Mbps at the high preset).
        let p1440 = target_bitrate(2560, 1440, 60, Balanced);
        assert!((30_000_000..33_000_000).contains(&p1440), "1440p60 balanced: {p1440}");
        let fps120 = target_bitrate(1920, 1080, 120, Balanced);
        assert!((33_000_000..36_000_000).contains(&fps120), "1080p120 balanced: {fps120}");
        // Low end stays near the floor; the cap binds at 4K high.
        let low = target_bitrate(1280, 720, 30, Balanced);
        assert!((6_000_000..6_500_000).contains(&low), "720p30 balanced: {low}");
        assert_eq!(target_bitrate(3840, 2160, 60, High), 45_000_000);
    }

    #[test]
    fn quality_defaults_to_balanced_for_old_configs() {
        let config: Config = serde_json::from_str(r#"{"fps":60}"#).unwrap();
        assert_eq!(config.quality, RecordingQuality::Balanced);
        let config: Config = serde_json::from_str(r#"{"quality":"economy"}"#).unwrap();
        assert_eq!(config.quality, RecordingQuality::Economy);
    }

    #[test]
    fn default_hotkey_is_alt_s_and_roundtrips() {
        let c = Config::default();
        assert_eq!(c.hotkey, "Alt+S");
        let back: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.hotkey, "Alt+S");
    }

    #[test]
    fn default_games_include_valorant() {
        assert!(Config::default().games.iter().any(|g| g.eq_ignore_ascii_case("valorant-win64-shipping.exe")));
    }

    #[test]
    fn default_games_cover_the_curated_list() {
        let games = Config::default().games;
        assert_eq!(games.len(), 37);
        for expected in [
            "League of Legends.exe",
            "cs2.exe",
            "FortniteClient-Win64-Shipping.exe",
            "r5apex.exe",
            "Marvel-Win64-Shipping.exe",
            "RocketLeague.exe",
            "GTA5.exe",
            "FC26.exe",
            "FC27.exe",
            "RainbowSix.exe",
            "RobloxPlayerBeta.exe",
            "Brawlhalla.exe",
            "Le Mans Ultimate.exe",
            "acs.exe",
            "AssettoCorsa.exe",
            "Hollow Knight Silksong.exe",
            "Hollow Knight.exe",
            "eldenring.exe",
            "Cyberpunk2077.exe",
            "bg3.exe",
            "bg3_dx11.exe",
            "RDR2.exe",
            "witcher3.exe",
            "Stardew Valley.exe",
            "Terraria.exe",
            "Hades2.exe",
            "Risk of Rain 2.exe",
            "Palworld-Win64-Shipping.exe",
            "helldivers2.exe",
            "b1-Win64-Shipping.exe",
            "Minecraft.Windows.exe",
            "Dead Cells.exe",
            "Celeste.exe",
            "GTA5_Enhanced.exe",
            "Overwatch.exe",
            "DeadByDaylight-Win64-Shipping.exe",
        ] {
            assert!(
                games.iter().any(|g| g.eq_ignore_ascii_case(expected)),
                "missing {expected}"
            );
        }
    }

    #[test]
    fn clip_filename_pattern_expands_tokens() {
        let parts = FilenameParts { year: 2026, month: 12, day: 17, hour: 1, minute: 5, second: 9 };
        assert_eq!(
            format_clip_filename(&default_clip_filename_pattern(), "Counter-Strike 2", &parts),
            "ClipaAe_Counter-Strike_2_01_05_17_12_2026"
        );
        assert_eq!(
            format_clip_filename("{app} {game} {year}-{month}-{day}", "VALORANT", &parts),
            "ClipaAe VALORANT 2026-12-17"
        );
        assert_eq!(format_clip_filename("", "GTA V", &parts), "ClipaAe_GTA_V_01_05_17_12_2026");
        assert_eq!(format_clip_filename("a/b:c", "x", &parts), "a-b-c");
        assert_eq!(format_clip_filename("{jogo}", "", &parts), "Clip");
        assert_eq!(Config::default().clip_filename_pattern, default_clip_filename_pattern());
    }

    #[test]
    fn bare_single_keys_parse_without_modifiers() {
        // Single-key shortcuts (F9, Insert, ...) are a supported choice;
        // registration conflicts surface as a visible save error instead.
        assert!(parse_hotkey("F9").is_ok());
        assert!(parse_hotkey("Insert").is_ok());
        assert!(parse_hotkey("Numpad0").is_ok());
        assert_ne!(
            parse_hotkey("F9").unwrap().id(),
            parse_hotkey("Alt+F9").unwrap().id()
        );
    }

    #[test]
    fn recording_hotkey_defaults_to_alt_shift_s() {
        assert_eq!(Config::default().recording_hotkey, "Alt+Shift+S");
    }

    #[test]
    fn legacy_default_games_are_detected_for_migration() {
        let legacy: Vec<String> = LEGACY_DEFAULT_GAMES.iter().map(|s| s.to_string()).collect();
        assert!(is_legacy_default_games(&legacy));
        let mut customized = legacy.clone();
        customized.push("MyGame.exe".into());
        assert!(!is_legacy_default_games(&customized));
        assert!(!is_legacy_default_games(&default_games()));
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let c: Config = serde_json::from_str(r#"{"hotkey":"Ctrl+F9"}"#).unwrap();
        assert_eq!(c.hotkey, "Ctrl+F9");
        assert_eq!(c.fps, 60);
        assert_eq!(c.audio_mode, AudioMode::Devices);
        assert!(c.game_audio_enabled);
        assert!(c.chat_application.is_none());
    }

    #[test]
    fn clip_saved_notifications_default_on_for_legacy_configs() {
        // Settings files written before the toggle existed must keep notifying.
        let c: Config = serde_json::from_str(r#"{"hotkey":"Alt+S"}"#).unwrap();
        assert!(c.notify_on_clip_saved);
        assert_eq!(c.clip_sound, ClipSound::Classic);
        assert!(c.overlay_enabled);
        assert_eq!(c.overlay_position, OverlayPosition::TopRight);
        assert_eq!(c.overlay_duration_secs, 5);
        assert!(c.overlay_show_thumbnail);
        let old: Config = serde_json::from_str(r#"{"hotkey":"Alt+S"}"#).unwrap();
        assert!(old.overlay_enabled);
        assert_eq!(old.overlay_position, OverlayPosition::TopRight);
        assert_eq!(old.overlay_duration_secs, 5);
        // A stored duration is the user's choice: the new default must
        // not rewrite existing configs.
        let stored: Config =
            serde_json::from_str(r#"{"hotkey":"Alt+S","overlay_duration_secs":3}"#).unwrap();
        assert_eq!(stored.overlay_duration_secs, 3);
        let legacy: Config =
            serde_json::from_str(r#"{"hotkey":"Alt+S","clip_sound":"tone11"}"#).unwrap();
        assert_eq!(legacy.clip_sound, ClipSound::Bell);
        let silent: Config =
            serde_json::from_str(r#"{"hotkey":"Alt+S","clip_sound":"none"}"#).unwrap();
        assert_eq!(silent.clip_sound, ClipSound::None);
        // Legacy configs predate the language field: PT-BR is the default.
        assert_eq!(silent.language, Language::PtBr);
        let english: Config =
            serde_json::from_str(r#"{"hotkey":"Alt+S","language":"en"}"#).unwrap();
        assert_eq!(english.language, Language::En);
        // Legacy configs predate the accent colour: signature red applies.
        assert_eq!(english.accent_color, "#c20114");
        // ...and the clipper starts with the app.
        assert!(english.start_clipper_on_launch);
        // Legacy configs have not seen the welcome flow yet.
        assert!(!english.onboarding_done);
        let off: Config =
            serde_json::from_str(r#"{"hotkey":"Alt+S","notify_on_clip_saved":false}"#).unwrap();
        assert!(!off.notify_on_clip_saved);
    }

    #[test]
    fn parse_hotkey_validates_supported_and_rejects_invalid_keys() {
        assert!(validate_hotkey("Alt+S").is_ok());
        assert!(validate_hotkey("Ctrl+Alt+K").is_ok());
        assert!(validate_hotkey("Alt+Backquote").is_ok());
        assert!(validate_hotkey("F9").is_ok());
        assert!(validate_hotkey("Alt+\"").is_err());
        assert!(validate_hotkey("").is_err());
        assert!(validate_hotkey("Alt+F25").is_err());
    }
}


/// The ClipaAe clips folder for a config still on the untouched Encore
/// default (`<Videos>/Encore`), or None when the folder is anything else.
pub fn migrated_clips_dir(current: &std::path::Path, videos: &std::path::Path) -> Option<PathBuf> {
    if current == videos.join("Encore") {
        Some(videos.join("ClipaAe"))
    } else {
        None
    }
}

/// Remembers hotkey strings whose global registration already failed, so
/// config saves do not hammer `RegisterHotKey` (and re-toast the same
/// error) on every save while another app holds the combination.
#[derive(Debug, Default)]
pub struct HotkeyFailureCache {
    failed: std::collections::HashMap<String, String>,
}

impl HotkeyFailureCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// The cached error for `hotkey`, if registration already failed for it.
    pub fn cached_error(&self, hotkey: &str) -> Option<String> {
        self.failed.get(hotkey).cloned()
    }

    pub fn record_failure(&mut self, hotkey: &str, error: String) {
        self.failed.insert(hotkey.to_string(), error);
    }

    pub fn record_success(&mut self, hotkey: &str) {
        self.failed.remove(hotkey);
    }

    /// Forget a cached failure so the next attempt really retries
    /// (explicit user action, e.g. toggling the clipper back on).
    pub fn forget(&mut self, hotkey: &str) {
        self.failed.remove(hotkey);
    }
}
