//! Decides *what* to record and keeps a capture session running for it.
//!
//! - `GameDetection`: stays attached to a known game's main window across focus changes.
//! - `ScreenCapture`: records the primary display independently of focus.
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use encore_common::diagnostics::{
    best_discard_reason, detection_state, exe_in_games, first_unlisted_known, format_window_line,
    planned_audio_routing, recorder_decision, AudioRoutingInfo, DetectionInputs, RecorderDecision,
    SessionKind, WindowFacts,
};
use encore_common::ipc::{AdminGameStatus, RecorderState, RecorderStatus};
use encore_common::processes::{current_process_elevated, process_elevation, ProcessElevation};
use encore_common::{pretty_game_name, CaptureMode, Config};
use windows_capture::window::Window;
use windows_capture::monitor::Monitor;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClientRect, GetForegroundWindow, GetWindow, GetWindowLongW,
    GetWindowPlacement, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, IsZoomed, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, WINDOWPLACEMENT,
};

use crate::encoder::Err;
use crate::notify::{SaveNotifier, SaveOutcome};
use crate::procs;
use crate::prompt::{self, GameAction, PromptKind, PromptRequest};
use crate::recorder::{self, CaptureControl, CaptureTarget};

/// Include PID so a handle reused by another process changes the capture target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Target {
    hwnd: usize,
    pid: u32,
}

#[derive(Debug, Clone)]
struct GameWindow {
    target: Target,
    name: String,
    area: u64,
    owned: bool,
    minimized: bool,
}

struct CaptureSelection {
    target: CaptureTarget,
    name: String,
    game_window: Option<Target>,
    minimized: bool,
}

/// Pure decision: does `exe` match one of the configured game names?
pub fn is_game(exe: &str, games: &[String]) -> bool {
    games.iter().any(|g| g.eq_ignore_ascii_case(exe))
}

/// Executables never treated as games by the undetected-game prompt or
/// the clip-press auto-add: browsers (a fullscreen video is not a game),
/// Windows shells and ClipaAe itself.
const PROMPT_DENYLIST: [&str; 21] = [
    "brave.exe",
    "chrome.exe",
    "firefox.exe",
    "msedge.exe",
    "opera.exe",
    "opera_gx.exe",
    "vivaldi.exe",
    "arc.exe",
    "explorer.exe",
    "dwm.exe",
    "SearchHost.exe",
    "ShellExperienceHost.exe",
    "StartMenuExperienceHost.exe",
    "TextInputHost.exe",
    "ApplicationFrameHost.exe",
    "SystemSettings.exe",
    "LockApp.exe",
    "msedgewebview2.exe",
    "clipaae-ui.exe",
    "clipaae-recorder.exe",
    "encore-ui.exe",
];

/// Whether an executable is on the prompt/auto-add denylist.
pub(crate) fn is_denylisted(exe: &str) -> bool {
    PROMPT_DENYLIST.iter().any(|d| d.eq_ignore_ascii_case(exe))
}

/// Minimum share of its monitor the foreground window must cover to
/// count as a fullscreen game.
const FULLSCREEN_COVERAGE: f64 = 0.90;

/// What a clip press with no capture session should do about the
/// foreground app.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoSessionClipDecision {
    /// A plausible unlisted game is in focus: add it and start recording.
    AutoAdd(String),
    /// Nothing plausible to add: report the plain no-game failure.
    NoGame,
}

/// Pure decision behind both the undetected-game prompt and the
/// clip-press auto-add, so the two surfaces can never disagree about
/// what counts as a game. `ignored` is absolute: an ignored executable
/// is never auto-added, however game-like it looks.
pub(crate) fn decide_no_session_clip(
    exe: Option<&str>,
    coverage: Option<f64>,
    denylisted: bool,
    ignored: bool,
    listed: bool,
) -> NoSessionClipDecision {
    let Some(exe) = exe else {
        return NoSessionClipDecision::NoGame;
    };
    if denylisted || ignored || listed {
        return NoSessionClipDecision::NoGame;
    }
    match coverage {
        Some(coverage) if coverage >= FULLSCREEN_COVERAGE => {
            NoSessionClipDecision::AutoAdd(exe.to_string())
        }
        _ => NoSessionClipDecision::NoGame,
    }
}

/// Minimum gap between two "recording started" notices. Focus-driven
/// target switches inside the window stay silent (only the header
/// updates); a session starting after it announces again.
const RECORDING_STARTED_COOLDOWN: Duration = Duration::from_secs(60);

/// Pure decision: announce that recording started? Only when a game
/// target was actually acquired or changed (a config reload or watchdog
/// restart of the same target is not news), only for game sessions
/// (screen capture has no game to name), and only outside the cooldown
/// since the last recording notice.
fn should_announce_recording_started(
    target_changed: bool,
    is_game_session: bool,
    since_last_notice: Option<Duration>,
) -> bool {
    if !target_changed || !is_game_session {
        return false;
    }
    match since_last_notice {
        Some(elapsed) => elapsed >= RECORDING_STARTED_COOLDOWN,
        None => true,
    }
}

/// Stamp the shared recording-notice gate. The supervisor stamps it when
/// it announces a session start; the clip-press auto-add stamps it too,
/// so the session the auto-add starts does not announce itself a second
/// time right after the "game added" notice.
pub(crate) fn mark_recording_notice_shown(gate: &Mutex<Option<Instant>>) {
    *gate.lock().unwrap() = Some(Instant::now());
}

/// Polls of sustained fullscreen focus before the prompt appears (~6 s).
const PROMPT_STREAK_POLLS: u32 = 3;
/// Polls away from the prompted game before the prompt clears (~10 s).
const PROMPT_ABSENT_POLLS: u32 = 5;

#[derive(Debug, PartialEq, Eq)]
enum WatchEvent {
    None,
    Show,
    Clear,
}

/// Pure state machine for the undetected-game prompt: feed it the
/// foreground candidate each poll and it decides when to show or clear.
#[derive(Default)]
struct UndetectedWatch {
    candidate: Option<String>,
    streak: u32,
    prompted: Option<String>,
    absent: u32,
    dismissed: HashSet<String>,
}

impl UndetectedWatch {
    fn observe(&mut self, candidate: Option<&str>) -> WatchEvent {
        let candidate = candidate.filter(|exe| !self.dismissed.contains(&exe.to_lowercase()));
        match candidate {
            Some(exe) => {
                if self.prompted.as_deref().is_some_and(|p| p.eq_ignore_ascii_case(exe)) {
                    self.absent = 0;
                    return WatchEvent::None;
                }
                if self.candidate.as_deref().is_some_and(|c| c.eq_ignore_ascii_case(exe)) {
                    self.streak += 1;
                } else {
                    self.candidate = Some(exe.to_string());
                    self.streak = 1;
                }
                if self.prompted.is_some() {
                    self.absent += 1;
                    if self.absent > PROMPT_ABSENT_POLLS {
                        self.prompted = None;
                        self.absent = 0;
                        return WatchEvent::Clear;
                    }
                    return WatchEvent::None;
                }
                if self.streak >= PROMPT_STREAK_POLLS {
                    self.prompted = Some(exe.to_string());
                    self.absent = 0;
                    return WatchEvent::Show;
                }
                WatchEvent::None
            }
            None => {
                self.candidate = None;
                self.streak = 0;
                if self.prompted.is_some() {
                    self.absent += 1;
                    if self.absent > PROMPT_ABSENT_POLLS {
                        self.prompted = None;
                        self.absent = 0;
                        return WatchEvent::Clear;
                    }
                }
                WatchEvent::None
            }
        }
    }

    /// The pending game was resolved (added, ignored, or mode switched).
    fn resolved(&mut self) {
        self.prompted = None;
        self.candidate = None;
        self.streak = 0;
        self.absent = 0;
    }

    fn dismissed(&mut self, exe: &str) {
        self.dismissed.insert(exe.to_lowercase());
        self.resolved();
    }
}

/// Raw facts about the foreground window, before any policy is applied:
/// which executable owns it, how much of its monitor it covers, its
/// title, and whether its process token is elevated.
#[derive(Debug, Clone)]
struct ForegroundFacts {
    exe: Option<String>,
    pid: u32,
    coverage: f64,
    title: String,
    elevation: ProcessElevation,
}

/// The foreground window's facts, when the window is visible, not
/// minimized, and belongs to another process. The executable is `None`
/// when the process snapshot cannot name it (the admin classifier can
/// still key on the window title). Policy (denylist, ignored, listed,
/// coverage threshold) lives in the classifiers below.
fn foreground_facts() -> Option<ForegroundFacts> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() || !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        let mut title_buf = [0u16; 512];
        let title_len = GetWindowTextW(hwnd, &mut title_buf);
        let title = if title_len > 0 {
            String::from_utf16_lossy(&title_buf[..(title_len as usize).min(title_buf.len())])
        } else {
            String::new()
        };
        let processes = procs::snapshot();
        let exe = processes
            .get(&pid)
            .filter(|exe| encore_common::processes::valid_executable(exe))
            .cloned();
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).ok()?;
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return None;
        }
        let win_area = (rect.right - rect.left).max(0) as f64 * (rect.bottom - rect.top).max(0) as f64;
        let mon = info.rcMonitor;
        let mon_area = (mon.right - mon.left).max(0) as f64 * (mon.bottom - mon.top).max(0) as f64;
        if mon_area <= 0.0 {
            return None;
        }
        Some(ForegroundFacts {
            exe,
            pid,
            coverage: win_area / mon_area,
            title,
            elevation: process_elevation(pid),
        })
    }
}

/// The listed game in the foreground, as `(pid, exe)`, when one is.
/// Reuses the foreground facts above: a visible, non-minimized
/// foreground window owned by a game on the configured list. Used
/// by monitor captures to plan a game-process primary instead of
/// falling back to System audio.
pub(crate) fn foreground_game_process(cfg: &Config) -> Option<(u32, String)> {
    let facts = foreground_facts()?;
    let exe = facts.exe?;
    is_game(&exe, &cfg.games).then_some((facts.pid, exe))
}

/// Decide what the foreground facts mean under the current config.
fn foreground_decision(cfg: &Config, facts: &ForegroundFacts) -> NoSessionClipDecision {
    decide_no_session_clip(
        facts.exe.as_deref(),
        Some(facts.coverage),
        facts.exe.as_deref().is_some_and(is_denylisted),
        facts
            .exe
            .as_deref()
            .is_some_and(|exe| cfg.ignored_games.iter().any(|g| g.eq_ignore_ascii_case(exe))),
        facts.exe.as_deref().is_some_and(|exe| is_game(exe, &cfg.games)),
    )
}

/// Normalized title for ignore keys: trimmed, lowercased, whitespace
/// collapsed, so the same window title keys identically across polls.
fn normalize_title(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Key persisted in `Config::ignored_admin_games` for a candidate:
/// the lowercase executable, or `title:<normalized title>` when the
/// executable could not be identified.
fn admin_ignore_key(exe: Option<&str>, title: &str) -> Option<String> {
    match exe {
        Some(exe) => Some(exe.to_lowercase()),
        None => {
            let normalized = normalize_title(title);
            (!normalized.is_empty()).then(|| format!("title:{normalized}"))
        }
    }
}

/// A fullscreen game running elevated while the recorder is not, so
/// the hotkey and capture cannot reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AdminGameCandidate {
    pub name: String,
    pub exe: Option<String>,
    pub likely: bool,
    pub ignore_key: String,
    pub pid: u32,
}

impl AdminGameCandidate {
    fn status(&self) -> AdminGameStatus {
        AdminGameStatus {
            name: self.name.clone(),
            exe: self.exe.clone(),
            likely: self.likely,
            ignore_key: self.ignore_key.clone(),
        }
    }
}

/// Pure classifier: is the foreground app an elevated game this
/// non-elevated recorder cannot capture? A working capture session
/// for the same pid suppresses the candidate (capture reaching the
/// game proves there is nothing to warn about); a listed game whose
/// session failed to start still counts. Listed games are candidates
/// too — Fortnite is the real case.
pub(crate) fn admin_game_candidate(
    facts: &ForegroundFacts,
    cfg: &Config,
    recorder_elevated: bool,
    session_pid: Option<u32>,
) -> Option<AdminGameCandidate> {
    if recorder_elevated || facts.coverage < FULLSCREEN_COVERAGE {
        return None;
    }
    if session_pid == Some(facts.pid) {
        return None;
    }
    let likely = match facts.elevation {
        ProcessElevation::Elevated => false,
        ProcessElevation::AccessDenied => true,
        ProcessElevation::NotElevated | ProcessElevation::Unknown => return None,
    };
    if let Some(exe) = &facts.exe {
        if is_denylisted(exe)
            || cfg.ignored_games.iter().any(|g| g.eq_ignore_ascii_case(exe))
        {
            return None;
        }
    }
    let ignore_key = admin_ignore_key(facts.exe.as_deref(), &facts.title)?;
    if cfg.ignored_admin_games.iter().any(|k| k.eq_ignore_ascii_case(&ignore_key)) {
        return None;
    }
    let name = match &facts.exe {
        Some(exe) => pretty_game_name(exe),
        None => {
            let title: String = facts.title.trim().chars().take(80).collect();
            if title.is_empty() {
                return None;
            }
            title
        }
    };
    Some(AdminGameCandidate { name, exe: facts.exe.clone(), likely, ignore_key, pid: facts.pid })
}

/// Minimum gap between two admin-game balloon notices (the prompt
/// panel and the status banner stay up regardless).
const ADMIN_NOTICE_COOLDOWN: Duration = Duration::from_secs(60);

/// Check-and-stamp gate for admin-game balloon notices: true (and
/// stamped) when a notice may go out now.
pub(crate) fn admin_notice_due(gate: &Mutex<Option<Instant>>) -> bool {
    let mut gate = gate.lock().unwrap();
    let due = gate.map_or(true, |shown| shown.elapsed() >= ADMIN_NOTICE_COOLDOWN);
    if due {
        *gate = Some(Instant::now());
    }
    due
}

/// Pure state machine for the admin-game prompt, mirroring
/// [`UndetectedWatch`]: 3 polls of sustained candidacy show it, 5
/// absent polls clear it, a dismissal silences the key for the
/// session.
#[derive(Default)]
struct AdminWatch {
    candidate: Option<AdminGameCandidate>,
    streak: u32,
    prompted: Option<AdminGameCandidate>,
    absent: u32,
    dismissed: HashSet<String>,
}

impl AdminWatch {
    fn observe(&mut self, candidate: Option<&AdminGameCandidate>) -> WatchEvent {
        let candidate = candidate.filter(|c| !self.dismissed.contains(&c.ignore_key));
        match candidate {
            Some(candidate) => {
                if self.prompted.as_ref().is_some_and(|p| p.ignore_key == candidate.ignore_key) {
                    self.absent = 0;
                    return WatchEvent::None;
                }
                if self.candidate.as_ref().is_some_and(|c| c.ignore_key == candidate.ignore_key) {
                    self.streak += 1;
                } else {
                    self.candidate = Some(candidate.clone());
                    self.streak = 1;
                }
                if self.prompted.is_some() {
                    self.absent += 1;
                    if self.absent > PROMPT_ABSENT_POLLS {
                        self.prompted = None;
                        self.absent = 0;
                        return WatchEvent::Clear;
                    }
                    return WatchEvent::None;
                }
                if self.streak >= PROMPT_STREAK_POLLS {
                    self.prompted = Some(candidate.clone());
                    self.absent = 0;
                    return WatchEvent::Show;
                }
                WatchEvent::None
            }
            None => {
                self.candidate = None;
                self.streak = 0;
                if self.prompted.is_some() {
                    self.absent += 1;
                    if self.absent > PROMPT_ABSENT_POLLS {
                        self.prompted = None;
                        self.absent = 0;
                        return WatchEvent::Clear;
                    }
                }
                WatchEvent::None
            }
        }
    }

    fn resolved(&mut self) {
        self.prompted = None;
        self.candidate = None;
        self.streak = 0;
        self.absent = 0;
    }

    fn dismissed(&mut self, ignore_key: &str) {
        self.dismissed.insert(ignore_key.to_lowercase());
        self.resolved();
    }
}

/// The foreground app when it looks like an unlisted fullscreen game:
/// visible, not minimized, covering at least 90% of its monitor, and not
/// a known game, an ignored executable, or a denylisted shell/browser.
fn foreground_candidate_from(cfg: &Config, facts: &ForegroundFacts) -> Option<(String, u32)> {
    match foreground_decision(cfg, facts) {
        NoSessionClipDecision::AutoAdd(exe) => Some((exe, facts.pid)),
        NoSessionClipDecision::NoGame => None,
    }
}

/// The executable a clip press with no session should auto-add, when a
/// plausible unlisted game is in focus. Screen-capture mode never
/// auto-adds: there is no games list to add to, and a missing session
/// there is a capture failure, not an unlisted game.
pub(crate) fn auto_add_candidate(cfg: &Config) -> Option<String> {
    if cfg.mode != CaptureMode::GameDetection {
        return None;
    }
    let facts = foreground_facts()?;
    // An elevated game must never be auto-added: adding it changes
    // nothing while the recorder cannot reach it. The admin notice
    // covers this press instead.
    if admin_game_candidate(&facts, cfg, current_process_elevated(), None).is_some() {
        return None;
    }
    match foreground_decision(cfg, &facts) {
        NoSessionClipDecision::AutoAdd(exe) => Some(exe),
        NoSessionClipDecision::NoGame => None,
    }
}

/// The elevated-game candidate in focus right now, for a clip press
/// with no capture session. `None` outside game-detection mode.
pub(crate) fn admin_candidate_now(cfg: &Config) -> Option<AdminGameCandidate> {
    if cfg.mode != CaptureMode::GameDetection {
        return None;
    }
    let facts = foreground_facts()?;
    admin_game_candidate(&facts, cfg, current_process_elevated(), None)
}

/// Apply a prompt/tray/IPC decision about an undetected game: persist the
/// config change, reload capture, and clear the pending prompt.
fn apply_game_action(
    action: GameAction,
    cfg: &Mutex<Config>,
    reload: &AtomicBool,
    status: &Mutex<RecorderStatus>,
    watch: &mut UndetectedWatch,
    admin_watch: &mut AdminWatch,
    on_status_change: &Arc<dyn Fn() + Send + Sync>,
) {
    match action {
        GameAction::AddGame(exe) => {
            let mut c = cfg.lock().unwrap();
            if !is_game(&exe, &c.games) {
                c.games.push(exe);
            }
            let _ = c.save();
            drop(c);
            reload.store(true, Ordering::Relaxed);
        }
        GameAction::UseScreenCapture => {
            let mut c = cfg.lock().unwrap();
            c.mode = CaptureMode::ScreenCapture;
            let _ = c.save();
            drop(c);
            reload.store(true, Ordering::Relaxed);
        }
        GameAction::IgnoreGame(exe) => {
            let mut c = cfg.lock().unwrap();
            if !c.ignored_games.iter().any(|g| g.eq_ignore_ascii_case(&exe)) {
                c.ignored_games.push(exe);
            }
            let _ = c.save();
        }
        GameAction::Dismissed(exe) => {
            watch.dismissed(&exe);
            status.lock().unwrap().undetected_game = None;
            on_status_change();
            return;
        }
        GameAction::RestartAsAdmin => {
            // Deliberately unresolved: if the UAC prompt is declined
            // the banner and status must still say the game is
            // unreachable. On success the elevated UI replaces this
            // recorder anyway.
            crate::tray::request_admin_restart();
            return;
        }
        GameAction::IgnoreAdminGame(key) => {
            let mut c = cfg.lock().unwrap();
            if !c.ignored_admin_games.iter().any(|k| k.eq_ignore_ascii_case(&key)) {
                c.ignored_admin_games.push(key);
            }
            let _ = c.save();
            drop(c);
            admin_watch.resolved();
            status.lock().unwrap().admin_game = None;
            prompt::hide();
            on_status_change();
            return;
        }
        GameAction::AdminDismissed(key) => {
            admin_watch.dismissed(&key);
            status.lock().unwrap().admin_game = None;
            on_status_change();
            return;
        }
    }
    watch.resolved();
    let mode = cfg.lock().unwrap().mode;
    {
        let mut st = status.lock().unwrap();
        st.undetected_game = None;
        st.mode = mode;
    }
    prompt::hide();
    on_status_change();
}

/// Stay with the preferred game. Prefer a main window over dialogs/splash screens.
/// Which pid is preferred is [`crate::focus::FocusFollow`]'s decision;
/// this only picks the best window for it.
fn select_game_window(
    candidates: &[GameWindow],
    preferred_pid: Option<u32>,
    previous: Option<Target>,
    foreground: Option<usize>,
) -> Option<&GameWindow> {
    if let Some(pid) = preferred_pid {
        if let Some(prev) = previous.filter(|p| p.pid == pid) {
            if let Some(w) = candidates.iter().find(|w| w.target == prev && w.minimized) {
                return Some(w);
            }
        }
        if let Some(w) = candidates.iter().filter(|w| w.target.pid == pid).max_by_key(|w| {
            (!w.owned, w.area, Some(w.target) == previous, std::cmp::Reverse(w.target.hwnd))
        }) {
            return Some(w);
        }
    }
    let foreground_pid = candidates.iter().find(|w| Some(w.target.hwnd) == foreground).map(|w| w.target.pid);
    candidates.iter().max_by_key(|w| {
        (Some(w.target.pid) == foreground_pid, !w.minimized, !w.owned, w.area, std::cmp::Reverse(w.target.hwnd))
    })
}

/// Restored size of a minimized window from `GetWindowPlacement`'s
/// `rcNormalPosition`. `length` must carry the struct size or the
/// call fails; `showCmd` is a plain `u32` in windows 0.62.2, so
/// minimized-ness comes from `IsIconic`, never a `showCmd` compare.
fn restored_size(hwnd: HWND) -> Option<(i32, i32)> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
    let rect = placement.rcNormalPosition;
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

/// Name every window-owner pid the first snapshot missed: a second
/// snapshot first, then the image-name fallback for pids still
/// unknown. A game that started between the snapshot and the window
/// enumeration must not be discarded as `pid_missing_snapshot`.
fn resolve_window_exes(pids: &[u32], processes: &mut HashMap<u32, String>) {
    let missing: Vec<u32> = pids
        .iter()
        .copied()
        .filter(|pid| *pid != 0 && !processes.contains_key(pid))
        .collect();
    if missing.is_empty() {
        return;
    }
    let second = procs::snapshot();
    for pid in &missing {
        if let Some(exe) = second.get(pid) {
            processes.insert(*pid, exe.clone());
        }
    }
    for pid in missing {
        if !processes.contains_key(&pid) {
            if let Some(exe) = encore_common::processes::exe_name_for_pid(pid) {
                processes.insert(pid, exe);
            }
        }
    }
}

/// One supervisor scan: the capturable/minimized candidates plus the
/// facts the named detection states are decided from.
struct GameScan {
    candidates: Vec<GameWindow>,
    /// A listed game's process runs but no window passed the gates:
    /// `(exe, best discard reason)`.
    listed_without_window: Option<(String, &'static str)>,
    /// A known/default game's process runs outside the games list.
    unlisted_known: Option<String>,
}

fn scan_game_windows(games: &[String], ignored: &[String]) -> GameScan {
    let mut processes = procs::snapshot();
    let windows = Window::enumerate().unwrap_or_default();
    let enumerated: HashSet<usize> =
        windows.iter().map(|w| w.as_raw_hwnd() as usize).collect();
    let raw: Vec<(usize, u32)> = windows
        .iter()
        .filter_map(|w| w.process_id().ok().map(|pid| (w.as_raw_hwnd() as usize, pid)))
        .collect();
    let pids: Vec<u32> = raw.iter().map(|(_, pid)| *pid).collect();
    resolve_window_exes(&pids, &mut processes);

    let mut candidates = Vec::new();
    for (hwnd_raw, pid) in &raw {
        let Some(name) = processes.get(pid) else { continue };
        if !is_game(name, games) {
            continue;
        }
        let hwnd = HWND(*hwnd_raw as *mut _);
        let minimized = unsafe { IsIconic(hwnd).as_bool() };
        // A minimized game is judged by its restored size, never by
        // the stub client rect and never by already being preferred:
        // a game that starts minimized becomes the waiting target
        // and capture assumes on restoration without reopening the app.
        let (width, height) = if minimized {
            let Some(size) = restored_size(hwnd) else { continue };
            size
        } else {
            let mut rect = RECT::default();
            if unsafe { GetClientRect(hwnd, &mut rect) }.is_err() {
                continue;
            }
            (rect.right - rect.left, rect.bottom - rect.top)
        };
        if width < 200 || height < 200 {
            continue;
        }
        candidates.push(GameWindow {
            target: Target { hwnd: *hwnd_raw, pid: *pid },
            name: name.clone(),
            area: width.max(0) as u64 * height.max(0) as u64,
            owned: unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok(),
            minimized,
        });
    }

    let candidate_exes: HashSet<String> =
        candidates.iter().map(|w| w.name.to_ascii_lowercase()).collect();
    let mut listed_running: Vec<String> = processes
        .values()
        .filter(|exe| is_game(exe, games))
        .cloned()
        .collect();
    listed_running.sort_by_key(|exe| exe.to_ascii_lowercase());
    listed_running.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    let listed_without_window = listed_running
        .iter()
        .find(|exe| !candidate_exes.contains(&exe.to_ascii_lowercase()))
        .map(|exe| {
            (
                exe.clone(),
                discard_reason_for_exe(exe, games, &processes, &enumerated),
            )
        });
    let defaults = encore_common::default_games();
    let unlisted_known = first_unlisted_known(
        processes.values().map(|exe| exe.as_str()),
        games,
        ignored,
        &defaults,
        &PROMPT_DENYLIST,
    );
    GameScan { candidates, listed_without_window, unlisted_known }
}

/// Why a listed game's windows all failed the gates, for the
/// `NotCapturable` state. Runs only when a listed process has no
/// candidate window, so the extra enumeration stays bounded.
fn discard_reason_for_exe(
    exe: &str,
    games: &[String],
    processes: &HashMap<u32, String>,
    enumerated: &HashSet<usize>,
) -> &'static str {
    let pids: HashSet<u32> = processes
        .iter()
        .filter(|(_, name)| name.eq_ignore_ascii_case(exe))
        .map(|(pid, _)| *pid)
        .collect();
    let mut hwnds: Vec<usize> = Vec::new();
    if unsafe { EnumWindows(Some(collect_hwnd), LPARAM(&mut hwnds as *mut _ as isize)) }.is_err() {
        return "window_not_enumerated";
    }
    let own_pid = std::process::id();
    let decisions: Vec<RecorderDecision> = hwnds
        .iter()
        .filter_map(|&hwnd_raw| {
            let hwnd = HWND(hwnd_raw as *mut _);
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            pids.contains(&pid).then(|| {
                let facts = window_facts(hwnd_raw, processes, processes, enumerated, own_pid);
                recorder_decision(&facts, games)
            })
        })
        .collect();
    best_discard_reason(&decisions)
}

fn enumerate_game_windows(games: &[String]) -> Vec<GameWindow> {
    scan_game_windows(games, &[]).candidates
}

fn foreground_hwnd() -> Option<usize> {
    Window::foreground().ok().map(|w| w.as_raw_hwnd() as usize)
}

fn find_game_window(games: &[String], previous: Option<Target>) -> Option<GameWindow> {
    let candidates = enumerate_game_windows(games);
    select_game_window(&candidates, previous.map(|p| p.pid), previous, foreground_hwnd()).cloned()
}

// --- Detection diagnostic ---------------------------------------------------

unsafe extern "system" fn collect_hwnd(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    let hwnds = &mut *(data.0 as *mut Vec<usize>);
    hwnds.push(hwnd.0 as usize);
    true.into()
}

/// Raw facts for one top-level window. The title is never read for
/// the recorder's own windows: `GetWindowTextW` would send WM_GETTEXT
/// to the recorder's message loop from the IPC thread.
fn window_facts(
    hwnd_raw: usize,
    by_pid_first: &HashMap<u32, String>,
    by_pid_second: &HashMap<u32, String>,
    enumerated: &HashSet<usize>,
    own_pid: u32,
) -> WindowFacts {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let title = if pid == own_pid || pid == 0 {
            String::new()
        } else {
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf);
            if len > 0 {
                String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
            } else {
                String::new()
            }
        };
        let mut client = RECT::default();
        let client_rect = GetClientRect(hwnd, &mut client)
            .ok()
            .map(|()| (client.right - client.left, client.bottom - client.top));
        let mut window = RECT::default();
        let window_rect = GetWindowRect(hwnd, &mut window)
            .ok()
            .map(|()| (window.left, window.top, window.right, window.bottom));
        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let (placement_show_cmd, normal_rect) = match GetWindowPlacement(hwnd, &mut placement) {
            Ok(()) => {
                let r = placement.rcNormalPosition;
                (Some(placement.showCmd), Some((r.left, r.top, r.right, r.bottom)))
            }
            Err(_) => (None, None),
        };
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor_area = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let mon = info.rcMonitor;
            (mon.right - mon.left).max(0) as u64 * (mon.bottom - mon.top).max(0) as u64
        } else {
            0
        };
        WindowFacts {
            hwnd: hwnd_raw,
            pid,
            // Same resolution order as the live scan: first snapshot,
            // second snapshot, then the image-name fallback, so the
            // diagnostic verdict matches the supervisor's.
            exe: by_pid_first
                .get(&pid)
                .or_else(|| by_pid_second.get(&pid))
                .cloned()
                .or_else(|| {
                    (pid != 0 && pid != own_pid)
                        .then(|| encore_common::processes::exe_name_for_pid(pid))
                        .flatten()
                }),
            pid_in_first_snapshot: by_pid_first.contains_key(&pid),
            pid_in_second_snapshot: by_pid_second.contains_key(&pid),
            visible: IsWindowVisible(hwnd).as_bool(),
            minimized: IsIconic(hwnd).as_bool(),
            zoomed: IsZoomed(hwnd).as_bool(),
            client_rect,
            window_rect,
            placement_show_cmd,
            normal_rect,
            style: GetWindowLongW(hwnd, GWL_STYLE) as u32,
            ex_style: GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
            owned: GetWindow(hwnd, GW_OWNER).is_ok(),
            title,
            enumerated: enumerated.contains(&hwnd_raw),
            monitor_area,
            memory_mb: None,
        }
    }
}

/// One-shot copyable diagnostic: for every top-level window, the
/// supervisor's verdict and the exact gate that discarded it, plus
/// fresh `CreateForWindow`/`CreateForMonitor` attempts (with
/// HRESULTs) for the windows that passed. Runs on the IPC thread;
/// the only side effect is creating and dropping capture items.
pub(crate) fn detection_diagnostic(cfg: &Config, status: &RecorderStatus) -> Result<String, String> {
    let processes_first = encore_common::processes::snapshot();
    let by_pid_first: HashMap<u32, String> =
        processes_first.iter().map(|p| (p.pid, p.exe.clone())).collect();
    let (enumerated, enumerate_error) = match Window::enumerate() {
        Ok(windows) => (
            windows.iter().map(|w| w.as_raw_hwnd() as usize).collect::<HashSet<usize>>(),
            None,
        ),
        Err(e) => (HashSet::new(), Some(format!("{e}"))),
    };
    let mut hwnds: Vec<usize> = Vec::new();
    unsafe {
        EnumWindows(Some(collect_hwnd), LPARAM(&mut hwnds as *mut _ as isize))
    }
    .map_err(|e| format!("Could not enumerate windows for the diagnostic: {e}"))?;
    let processes_second = encore_common::processes::snapshot();
    let by_pid_second: HashMap<u32, String> =
        processes_second.iter().map(|p| (p.pid, p.exe.clone())).collect();
    let own_pid = std::process::id();
    let foreground = foreground_hwnd();
    let facts: Vec<WindowFacts> = hwnds
        .iter()
        .map(|&hwnd| window_facts(hwnd, &by_pid_first, &by_pid_second, &enumerated, own_pid))
        .collect();
    let decisions: Vec<RecorderDecision> =
        facts.iter().map(|f| recorder_decision(f, &cfg.games)).collect();

    crate::encoder::ensure_com_mta();
    let mut attempts: HashMap<usize, String> = HashMap::new();
    for (window, decision) in facts.iter().zip(&decisions) {
        if attempts.len() >= 8 {
            break;
        }
        if matches!(decision, RecorderDecision::Capturable | RecorderDecision::MinimizedWaiting) {
            let attempt = match recorder::create_capture_item(CaptureTarget::Window(window.hwnd)) {
                Ok(_item) => "CreateForWindow ok".to_string(),
                Err(e) => format!("CreateForWindow failed: {e}"),
            };
            attempts.insert(window.hwnd, attempt);
        }
    }
    let monitor_attempt = match Monitor::primary() {
        Ok(monitor) => match recorder::create_capture_item(CaptureTarget::Monitor(
            monitor.as_raw_hmonitor() as usize,
        )) {
            Ok(_item) => "CreateForMonitor ok".to_string(),
            Err(e) => format!("CreateForMonitor failed: {e}"),
        },
        Err(e) => format!("primary monitor lookup failed: {e}"),
    };

    let generated_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut out = String::new();
    out.push_str("[recorder]\n");
    out.push_str(&format!("generated_unix_ms: {generated_ms}\n"));
    out.push_str(&format!("app_version: {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!("mode: {:?}\n", cfg.mode));
    out.push_str(&format!("games_count: {}\n", cfg.games.len()));
    out.push_str(&format!("cs2.exe in games: {}\n", exe_in_games("cs2.exe", &cfg.games)));
    out.push_str(&format!(
        "cs2.exe in ignored_games: {}\n",
        exe_in_games("cs2.exe", &cfg.ignored_games)
    ));
    out.push_str(&format!("defaults_version: {}\n", cfg.defaults_version));
    out.push_str(&format!("recorder_elevated: {}\n", status.elevated));
    out.push_str(&format!(
        "clipper_enabled: {}\n",
        status.clipper_enabled.map(|v| v.to_string()).unwrap_or_else(|| "-".into())
    ));
    out.push_str(&format!(
        "status: state={:?} target={} error={}\n",
        status.state,
        status.target.as_deref().unwrap_or("-"),
        status.error.as_deref().unwrap_or("-"),
    ));
    out.push_str(&format!(
        "last_capture_error: {}\n",
        status.last_capture_error.as_deref().unwrap_or("-")
    ));
    out.push_str(&format!("primary_monitor_attempt: {monitor_attempt}\n"));
    if let Some(error) = enumerate_error {
        out.push_str(&format!("window_enumerate_error: {error}\n"));
    }
    out.push_str("note: minimized windows judged by restored size (GetWindowPlacement rcNormalPosition)\n");
    out.push_str(&format!(
        "detection: {}\n",
        status
            .detection
            .as_ref()
            .map(|d| format!("{:?} exe={} reason={} detail={}", d.kind, d.exe.as_deref().unwrap_or("-"), d.reason.as_deref().unwrap_or("-"), d.detail.as_deref().unwrap_or("-")))
            .unwrap_or_else(|| "none".into())
    ));

    out.push_str("\n[audio routing: replay]\n");
    match &status.audio_routing {
        Some(routing) => {
            for line in routing.summary_lines() {
                out.push_str(&line);
                out.push('\n');
            }
        }
        // No session has run yet (the common "game not detected"
        // case): show the routing a session would use now, marked
        // planned, instead of an empty section.
        None => {
            let planned = planned_replay_routing(cfg, &facts, &decisions, generated_ms as u64);
            for line in planned.summary_lines() {
                out.push_str(&line);
                out.push('\n');
            }
        }
    }
    out.push_str("\n[audio routing: screen recording]\n");
    match &status.screen_recording.audio_routing {
        Some(routing) => {
            for line in routing.summary_lines() {
                out.push_str(&line);
                out.push('\n');
            }
        }
        None => {
            let planned = planned_screen_routing(cfg, generated_ms as u64);
            for line in planned.summary_lines() {
                out.push_str(&line);
                out.push('\n');
            }
        }
    }

    out.push_str("\n[processes matching games]\n");
    let mut matched = 0usize;
    for process in &processes_second {
        if exe_in_games(&process.exe, &cfg.games) {
            matched += 1;
            out.push_str(&format!(
                "- pid={} parent={} exe={} elevation={:?}\n",
                process.pid,
                process.parent,
                process.exe,
                process_elevation(process.pid),
            ));
        }
    }
    if matched == 0 {
        out.push_str("none\n");
    }

    out.push_str("\n[recorder windows]\n");
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for decision in &decisions {
        *counts.entry(decision.code()).or_default() += 1;
    }
    let mut count_pairs: Vec<(&str, usize)> = counts.into_iter().collect();
    count_pairs.sort();
    out.push_str(&format!(
        "counts: {}\n",
        count_pairs
            .iter()
            .map(|(code, n)| format!("{code}={n}"))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    let default_games = encore_common::default_games();
    let priority = |window: &WindowFacts, decision: &RecorderDecision| -> u8 {
        let exe = window.exe.as_deref().unwrap_or_default();
        if exe_in_games(exe, &cfg.games) {
            0
        } else if exe_in_games(exe, &default_games) {
            1
        } else if matches!(decision, RecorderDecision::Capturable | RecorderDecision::MinimizedWaiting) {
            2
        } else if Some(window.hwnd) == foreground {
            3
        } else {
            4
        }
    };
    let mut order: Vec<usize> = (0..facts.len()).collect();
    order.sort_by_key(|&i| (priority(&facts[i], &decisions[i]), std::cmp::Reverse(facts[i].client_area())));
    const MAX_DETAIL_LINES: usize = 100;
    for &i in order.iter().take(MAX_DETAIL_LINES) {
        out.push_str(&format!(
            "- decision={} {} capture_attempt={}\n",
            decisions[i].code(),
            format_window_line(&facts[i]),
            attempts.get(&facts[i].hwnd).map(|s| s.as_str()).unwrap_or("-"),
        ));
    }
    if order.len() > MAX_DETAIL_LINES {
        out.push_str(&format!(
            "({} more windows omitted; counts above cover all {})\n",
            order.len() - MAX_DETAIL_LINES,
            order.len()
        ));
    }
    Ok(out)
}

/// Game-detection selection for the supervisor: enumerate running listed
/// games, let [`crate::focus::FocusFollow`] decide whether focus moved
/// capture to another game, then pick that game's best window.
fn desired_game(
    follow: &mut crate::focus::FocusFollow,
    current: Option<Target>,
    saving: bool,
    scan: &GameScan,
) -> Option<CaptureSelection> {
    let candidates = &scan.candidates;
    let foreground = foreground_hwnd();
    let foreground_pid = candidates
        .iter()
        .find(|w| Some(w.target.hwnd) == foreground)
        .map(|w| w.target.pid);
    let mut running: Vec<u32> = candidates.iter().map(|w| w.target.pid).collect();
    running.sort_unstable();
    running.dedup();
    let preferred_pid = follow.observe(current.map(|t| t.pid), &running, foreground_pid, saving);
    select_game_window(candidates, preferred_pid, current, foreground).map(|window| CaptureSelection {
        target: CaptureTarget::Window(window.target.hwnd),
        name: window.name.clone(),
        game_window: Some(window.target),
        minimized: window.minimized,
    })
}

fn desired(cfg: &Config, preferred: Option<Target>) -> Option<CaptureSelection> {
    match cfg.mode {
        CaptureMode::GameDetection => find_game_window(&cfg.games, preferred).map(|window| CaptureSelection {
            target: CaptureTarget::Window(window.target.hwnd),
            name: window.name,
            game_window: Some(window.target),
            minimized: window.minimized,
        }),
        CaptureMode::ScreenCapture => Monitor::primary().ok().map(|monitor| CaptureSelection {
            target: CaptureTarget::Monitor(monitor.as_raw_hmonitor() as usize),
            name: "Primary display".into(),
            game_window: None,
            minimized: false,
        }),
    }
}

fn primary_monitor_handle() -> usize {
    Monitor::primary()
        .map(|monitor| monitor.as_raw_hmonitor() as usize)
        .unwrap_or(0)
}

/// The routing a replay session would use right now, for the
/// diagnostic before any session has run. Targets the first
/// capturable/minimized game window the diagnostic itself found,
/// mirroring what the supervisor would select.
fn planned_replay_routing(
    cfg: &Config,
    facts: &[WindowFacts],
    decisions: &[RecorderDecision],
    generated_ms: u64,
) -> AudioRoutingInfo {
    let (target, name) = facts
        .iter()
        .zip(decisions)
        .find(|(_, decision)| {
            matches!(
                decision,
                RecorderDecision::Capturable | RecorderDecision::MinimizedWaiting
            )
        })
        .map(|(fact, _)| {
            (
                CaptureTarget::Window(fact.hwnd),
                fact.exe.as_deref().map(pretty_game_name),
            )
        })
        .unwrap_or_else(|| {
            (
                CaptureTarget::Monitor(primary_monitor_handle()),
                Some("Primary display".to_string()),
            )
        });
    let inputs =
        recorder::plan_inputs_for_session(cfg, target, name, SessionKind::Replay, false);
    let mut routing = planned_audio_routing(&inputs);
    routing.started_unix_ms = generated_ms;
    routing
}

/// The routing a long recording would use right now, with the
/// recording-profile overrides applied exactly as
/// `ScreenRecorder::start` applies them.
fn planned_screen_routing(cfg: &Config, generated_ms: u64) -> AudioRoutingInfo {
    let rec_cfg = cfg.for_recording();
    let from_profile = cfg.recording.chat_off_fullscreen.is_some();
    let (target, name) = recording_target(&rec_cfg).unwrap_or_else(|_| {
        (
            CaptureTarget::Monitor(primary_monitor_handle()),
            "Primary display".to_string(),
        )
    });
    let inputs = recorder::plan_inputs_for_session(
        &rec_cfg,
        target,
        Some(name),
        SessionKind::ScreenRecording,
        from_profile,
    );
    let mut routing = planned_audio_routing(&inputs);
    routing.started_unix_ms = generated_ms;
    routing
}

pub(crate) fn recording_target(cfg: &Config) -> Result<(CaptureTarget, String), &'static str> {
    let selected = desired(cfg, None).filter(|target| !target.minimized).ok_or(match cfg.mode {
        CaptureMode::GameDetection => "Open a game from your Games list and keep its window visible before recording",
        CaptureMode::ScreenCapture => "Could not find the primary display",
    })?;
    let name = if selected.game_window.is_some() { pretty_game_name(&selected.name) } else { selected.name };
    Ok((selected.target, name))
}

fn start_session(
    perf: Arc<crate::perf::PerfShared>,
    selected: &CaptureSelection,
    cfg: &Config,
    save: Arc<AtomicBool>,
    status: Arc<Mutex<RecorderStatus>>,
    notifier: SaveNotifier,
) -> Result<CaptureControl, Err> {
    let game_name = selected.game_window.map(|_| pretty_game_name(&selected.name));
    recorder::start(perf, selected.target, game_name, cfg, save, status, notifier)
}

/// Polls every 2 s, reacting immediately to `reload` / `stop`, and keeps tray/IPC status updated.
#[allow(clippy::too_many_arguments)]
pub fn supervise(
    perf: Arc<crate::perf::PerfShared>,
    cfg: Arc<Mutex<Config>>,
    save: Arc<AtomicBool>,
    reload: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<RecorderStatus>>,
    hotkey_error: Arc<Mutex<Option<String>>>,
    on_status_change: Arc<dyn Fn() + Send + Sync>,
    notifier: SaveNotifier,
    game_actions: mpsc::Receiver<GameAction>,
    recording_notice_gate: Arc<Mutex<Option<Instant>>>,
    admin_notice_gate: Arc<Mutex<Option<Instant>>>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut current: Option<(CaptureTarget, Option<Target>, CaptureControl)> = None;
        let mut last_perf_key: Option<(bool, Option<(CaptureTarget, Option<Target>)>)> = None;
        let mut preferred = None;
        // Last capture-start failure per game target: while it stands,
        // the detection state names the game as not capturable with
        // the short error instead of "no game detected".
        let mut capture_failure: Option<(Target, String)> = None;
        let mut announced_wait = false;
        let mut watch = UndetectedWatch::default();
        let mut admin_watch = AdminWatch::default();
        let mut follow = crate::focus::FocusFollow::new();
        while !stop.load(Ordering::Relaxed) {
            while let Ok(action) = game_actions.try_recv() {
                apply_game_action(action, &cfg, &reload, &status, &mut watch, &mut admin_watch, &on_status_change);
            }
            let cfg_snap = cfg.lock().unwrap().clone();
            let reloaded = reload.swap(false, Ordering::Relaxed);
            if reloaded {
                preferred = None;
                follow.reset();
            }
            let (enabled, saving, recorder_elevated) = {
                let st = status.lock().unwrap();
                (
                    st.clipper_enabled.unwrap_or(true),
                    st.state == RecorderState::Saving,
                    st.elevated,
                )
            };
            let scan = if enabled && cfg_snap.mode == CaptureMode::GameDetection {
                Some(scan_game_windows(&cfg_snap.games, &cfg_snap.ignored_games))
            } else {
                None
            };
            let selected = if !enabled {
                None
            } else if let Some(scan) = &scan {
                desired_game(&mut follow, preferred, saving, scan)
            } else {
                desired(&cfg_snap, preferred)
            };
            preferred = selected.as_ref().and_then(|w| w.game_window);
            let selected_key = selected.as_ref().map(|s| (s.target, s.game_window));
            let selected_game = selected
                .as_ref()
                .and_then(|s| s.game_window.map(|target| (target, s.name.clone(), s.minimized)));
            // Keep the minimized game selected, but stop capture until restoration.
            // The new session starts a fresh replay history.
            let want = selected.filter(|w| !w.minimized);
            // Foreground facts are computed once per poll and shared by
            // the admin-game and undetected-game watches.
            let in_scope = enabled && cfg_snap.mode == CaptureMode::GameDetection;
            let facts = if in_scope { foreground_facts() } else { None };
            // A working session for the foreground pid suppresses the
            // admin candidate: capture reaching the game proves there
            // is nothing to warn about. A listed game whose session
            // failed to start has no working session and still counts.
            let session_pid = current
                .as_ref()
                .filter(|(_, _, ctl)| !ctl.is_finished())
                .and_then(|(_, game, _)| game.map(|t| t.pid));
            let admin_cand = facts
                .as_ref()
                .and_then(|f| admin_game_candidate(f, &cfg_snap, recorder_elevated, session_pid));
            // The admin prompt takes precedence: while an elevated
            // game is the candidate, the undetected prompt for the
            // same app must not compete with it.
            if admin_cand.is_some() && watch.prompted.is_some() {
                watch.resolved();
                status.lock().unwrap().undetected_game = None;
                on_status_change();
                prompt::hide();
            }
            if in_scope && !recorder_elevated {
                match admin_watch.observe(admin_cand.as_ref()) {
                    WatchEvent::Show => {
                        let candidate = admin_watch.prompted.clone().expect("show implies prompted");
                        status.lock().unwrap().admin_game = Some(candidate.status());
                        on_status_change();
                        prompt::show(PromptRequest {
                            kind: PromptKind::Admin { likely: candidate.likely },
                            exe: candidate.exe.clone().unwrap_or_default(),
                            name: candidate.name.clone(),
                            ignore_key: candidate.ignore_key.clone(),
                            pid: candidate.pid,
                            language: cfg_snap.language,
                            accent_color: cfg_snap.accent_color.clone(),
                        });
                        if admin_notice_due(&admin_notice_gate) {
                            notifier(SaveOutcome::AdminGame {
                                name: candidate.name.clone(),
                                likely: candidate.likely,
                            });
                        }
                    }
                    WatchEvent::Clear => {
                        status.lock().unwrap().admin_game = None;
                        on_status_change();
                        prompt::hide();
                    }
                    WatchEvent::None => {}
                }
            } else if admin_watch.prompted.is_some() {
                admin_watch.resolved();
                status.lock().unwrap().admin_game = None;
                on_status_change();
                prompt::hide();
            }
            // Undetected-game watch: only while nothing is being captured
            // in game-detection mode, and never against an admin candidate.
            if in_scope && want.is_none() && admin_cand.is_none() {
                let candidate = facts.as_ref().and_then(|f| foreground_candidate_from(&cfg_snap, f));
                match watch.observe(candidate.as_ref().map(|(exe, _)| exe.as_str())) {
                    WatchEvent::Show => {
                        let exe = watch.prompted.clone().unwrap_or_default();
                        let pid = candidate.as_ref().map(|(_, pid)| *pid).unwrap_or(0);
                        status.lock().unwrap().undetected_game = Some(exe.clone());
                        on_status_change();
                        prompt::show(PromptRequest {
                            kind: PromptKind::Undetected,
                            name: pretty_game_name(&exe),
                            ignore_key: exe.to_lowercase(),
                            exe,
                            pid,
                            language: cfg_snap.language,
                            accent_color: cfg_snap.accent_color.clone(),
                        });
                    }
                    WatchEvent::Clear => {
                        status.lock().unwrap().undetected_game = None;
                        on_status_change();
                        prompt::hide();
                    }
                    WatchEvent::None => {}
                }
            } else if watch.prompted.is_some() {
                watch.resolved();
                status.lock().unwrap().undetected_game = None;
                on_status_change();
                prompt::hide();
            }
            let same = !reloaded && match (&current, &want) {
                (Some((c, game, ctl)), Some(w)) => *c == w.target && *game == w.game_window && !ctl.is_finished(),
                (None, None) => true,
                _ => false,
            };
            // Drop counter resets only when the clipper toggles or the
            // capture target changes — not on minimize, config reload, or
            // watchdog restarts.
            let perf_key = (enabled, selected_key);
            if last_perf_key.as_ref() != Some(&perf_key) {
                if last_perf_key.is_some() {
                    perf.reset_drops();
                }
                last_perf_key = Some(perf_key);
            }
            if !same {
                // Identity of the session being replaced, so a restart of
                // the same target (config reload, watchdog) can be told
                // apart from acquiring a new one.
                let previous_key = current.as_ref().map(|(c, game, _)| (*c, *game));
                if let Some((_, _, ctl)) = current.take() {
                    let _ = ctl.stop();
                    status.lock().unwrap().audio_warnings = Default::default();
                    println!("Capture stopped.");
                }
                save.store(false, Ordering::Relaxed);
                if let Some(selected) = &want {
                    let t = selected.target;
                    let name = &selected.name;
                    println!("Recording {name} ({t:?})");
                    {
                        let mut st = status.lock().unwrap();
                        st.state = RecorderState::Recording;
                        st.mode = cfg_snap.mode;
                        st.target = Some(name.clone());
                        st.error = if enabled { hotkey_error.lock().unwrap().clone() } else { None };
                    }
                    on_status_change();
                    match start_session(perf.clone(), selected, &cfg_snap, save.clone(), status.clone(), notifier.clone()) {
                        Ok(ctl) => {
                            capture_failure = None;
                            current = Some((t, selected.game_window, ctl));
                            {
                                static FIRST_SESSION: std::sync::atomic::AtomicBool =
                                    std::sync::atomic::AtomicBool::new(true);
                                if FIRST_SESSION.swap(false, std::sync::atomic::Ordering::SeqCst) {
                                    eprintln!(
                                        "ClipaAe boot: first capture session started ({})",
                                        selected.name
                                    );
                                }
                            }
                            // Announce the Idle→Recording transition (or a
                            // focus-driven target switch) through the save
                            // outcome channel, so it gets the same balloon,
                            // sound, overlay, and user gates as a saved
                            // clip. A suppressed notice does not refresh
                            // the cooldown: it is measured from the last
                            // notice actually shown.
                            let target_changed = previous_key != Some((t, selected.game_window));
                            let since_last_notice =
                                recording_notice_gate.lock().unwrap().map(|shown| shown.elapsed());
                            if should_announce_recording_started(
                                target_changed,
                                selected.game_window.is_some(),
                                since_last_notice,
                            ) {
                                mark_recording_notice_shown(&recording_notice_gate);
                                notifier(SaveOutcome::RecordingStarted(pretty_game_name(&selected.name)));
                            }
                        }
                        Err(e) => {
                            eprintln!("could not start capture: {e}");
                            // The game was detected; capture failed
                            // (CreateForWindow failures carry their
                            // HRESULT in this text and in
                            // last_capture_error). The detection state
                            // below names it until a start succeeds.
                            if let Some(game) = selected.game_window {
                                capture_failure = Some((game, e.to_string()));
                            }
                            {
                                let mut st = status.lock().unwrap();
                                st.state = RecorderState::Idle;
                                st.target = None;
                                st.error = Some(e.to_string());
                            }
                            on_status_change();
                        }
                    }
                } else {
                    {
                        let mut st = status.lock().unwrap();
                        st.state = RecorderState::Idle;
                        st.mode = cfg_snap.mode;
                        st.target = None;
                        st.error = hotkey_error.lock().unwrap().clone();
                    }
                    on_status_change();
                }
            }
            if want.is_some() {
                announced_wait = false;
            } else if enabled && !announced_wait && cfg_snap.mode == CaptureMode::GameDetection {
                println!("Waiting for a game window (minimized games are paused)...");
                announced_wait = true;
            }
            // Named detection state for the header/tray: recomputed
            // every poll (the session branches above only run on
            // change), written only when it actually changes.
            let session_active =
                current.as_ref().is_some_and(|(_, _, ctl)| !ctl.is_finished());
            let start_error = capture_failure
                .as_ref()
                .filter(|(target, _)| {
                    selected_game.as_ref().is_some_and(|(selected, _, _)| selected == target)
                })
                .map(|(_, error)| error.as_str());
            let detection = match &scan {
                Some(scan) => detection_state(&DetectionInputs {
                    session_active,
                    selected: selected_game
                        .as_ref()
                        .map(|(_, name, minimized)| (name.as_str(), *minimized)),
                    start_error,
                    listed_without_window: scan
                        .listed_without_window
                        .as_ref()
                        .map(|(exe, reason)| (exe.as_str(), *reason)),
                    unlisted_known: scan.unlisted_known.as_deref(),
                }),
                None => None,
            };
            {
                let mut st = status.lock().unwrap();
                if st.detection != detection {
                    st.detection = detection;
                    drop(st);
                    on_status_change();
                }
            }
            for _ in 0..20 {
                if stop.load(Ordering::Relaxed) || reload.load(Ordering::Relaxed) {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        if let Some((_, _, ctl)) = current.take() {
            let _ = ctl.stop();
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_session_clip_on_the_desktop_reports_no_game() {
        // No foreground app at all.
        assert_eq!(
            decide_no_session_clip(None, None, false, false, false),
            NoSessionClipDecision::NoGame
        );
        // The shell itself, fullscreen and denylisted.
        assert_eq!(
            decide_no_session_clip(Some("explorer.exe"), Some(1.0), is_denylisted("explorer.exe"), false, false),
            NoSessionClipDecision::NoGame
        );
    }

    #[test]
    fn no_session_clip_in_a_fullscreen_browser_reports_no_game() {
        assert_eq!(
            decide_no_session_clip(Some("chrome.exe"), Some(1.0), is_denylisted("chrome.exe"), false, false),
            NoSessionClipDecision::NoGame
        );
        // ClipaAe's own windows are denylisted too.
        assert_eq!(
            decide_no_session_clip(Some("clipaae-ui.exe"), Some(0.99), is_denylisted("clipaae-ui.exe"), false, false),
            NoSessionClipDecision::NoGame
        );
    }

    #[test]
    fn no_session_clip_never_auto_adds_an_ignored_game() {
        // Ignored is absolute, even for a fullscreen, unlisted game.
        assert_eq!(
            decide_no_session_clip(Some("Silksong.exe"), Some(1.0), false, true, false),
            NoSessionClipDecision::NoGame
        );
    }

    #[test]
    fn no_session_clip_auto_adds_a_plausible_unlisted_game() {
        assert_eq!(
            decide_no_session_clip(Some("Silksong.exe"), Some(0.95), false, false, false),
            NoSessionClipDecision::AutoAdd("Silksong.exe".into())
        );
        // The 90% boundary itself counts as fullscreen.
        assert_eq!(
            decide_no_session_clip(Some("Silksong.exe"), Some(FULLSCREEN_COVERAGE), false, false, false),
            NoSessionClipDecision::AutoAdd("Silksong.exe".into())
        );
    }

    #[test]
    fn no_session_clip_with_a_listed_game_reports_no_game() {
        // Listed but sessionless (minimized, or the session failed):
        // adding it again would change nothing.
        assert_eq!(
            decide_no_session_clip(Some("VALORANT-Win64-Shipping.exe"), Some(1.0), false, false, true),
            NoSessionClipDecision::NoGame
        );
    }

    #[test]
    fn no_session_clip_in_a_windowed_app_reports_no_game() {
        assert_eq!(
            decide_no_session_clip(Some("Silksong.exe"), Some(0.5), false, false, false),
            NoSessionClipDecision::NoGame
        );
        assert_eq!(
            decide_no_session_clip(Some("Silksong.exe"), None, false, false, false),
            NoSessionClipDecision::NoGame
        );
    }

    #[test]
    fn denylist_matches_case_insensitively() {
        assert!(is_denylisted("CHROME.EXE"));
        assert!(is_denylisted("SearchHost.exe"));
        assert!(!is_denylisted("Silksong.exe"));
    }

    #[test]
    fn recording_started_announces_the_first_game_session() {
        assert!(should_announce_recording_started(true, true, None));
    }

    #[test]
    fn recording_started_stays_quiet_on_a_same_target_restart() {
        // Config reload / watchdog restart of the session already running.
        assert!(!should_announce_recording_started(false, true, None));
        assert!(!should_announce_recording_started(false, true, Some(Duration::from_secs(3600))));
    }

    #[test]
    fn recording_started_stays_quiet_for_screen_capture() {
        assert!(!should_announce_recording_started(true, false, None));
    }

    #[test]
    fn recording_started_respects_the_cooldown() {
        // Focus switch inside the cooldown: silent.
        assert!(!should_announce_recording_started(true, true, Some(Duration::from_secs(30))));
        assert!(!should_announce_recording_started(true, true, Some(Duration::from_secs(59))));
        // A session starting at or after the cooldown: announced again.
        assert!(should_announce_recording_started(true, true, Some(RECORDING_STARTED_COOLDOWN)));
        assert!(should_announce_recording_started(true, true, Some(Duration::from_secs(61))));
    }

    #[test]
    fn undetected_watch_prompts_after_sustained_focus() {
        let mut watch = UndetectedWatch::default();
        assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::Show);
        // Staying on the prompted game keeps the prompt without re-showing.
        assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::None);
        assert_eq!(watch.prompted.as_deref(), Some("Silksong.exe"));
    }

    #[test]
    fn undetected_watch_resets_streak_when_candidate_changes() {
        let mut watch = UndetectedWatch::default();
        assert_eq!(watch.observe(Some("a.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("a.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("b.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("b.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("b.exe")), WatchEvent::Show);
    }

    #[test]
    fn undetected_watch_clears_after_absence_and_can_prompt_again() {
        let mut watch = UndetectedWatch::default();
        for _ in 0..3 {
            watch.observe(Some("Silksong.exe"));
        }
        for _ in 0..PROMPT_ABSENT_POLLS {
            assert_eq!(watch.observe(None), WatchEvent::None);
        }
        assert_eq!(watch.observe(None), WatchEvent::Clear);
        // Returning later prompts again (absence is not a dismissal).
        assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::None);
        assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::Show);
    }

    #[test]
    fn undetected_watch_never_prompts_a_dismissed_game() {
        let mut watch = UndetectedWatch::default();
        for _ in 0..3 {
            watch.observe(Some("Silksong.exe"));
        }
        watch.dismissed("Silksong.exe");
        for _ in 0..5 {
            assert_eq!(watch.observe(Some("Silksong.exe")), WatchEvent::None);
        }
        assert!(watch.prompted.is_none());
    }

    fn admin_facts(elevation: ProcessElevation) -> ForegroundFacts {
        ForegroundFacts {
            exe: Some("FortniteClient-Win64-Shipping.exe".into()),
            pid: 4242,
            coverage: 1.0,
            title: "Fortnite".into(),
            elevation,
        }
    }

    #[test]
    fn admin_candidate_confirmed_elevated_game() {
        let cfg = Config::default();
        let candidate =
            admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, false, None)
                .expect("elevated listed game is a candidate");
        assert_eq!(candidate.name, "Fortnite");
        assert!(!candidate.likely);
        assert_eq!(candidate.ignore_key, "fortniteclient-win64-shipping.exe");
        assert_eq!(candidate.pid, 4242);
    }

    #[test]
    fn admin_candidate_access_denied_is_likely() {
        let cfg = Config::default();
        let candidate =
            admin_game_candidate(&admin_facts(ProcessElevation::AccessDenied), &cfg, false, None)
                .expect("access-denied game is a likely candidate");
        assert!(candidate.likely);
    }

    #[test]
    fn admin_candidate_normal_and_unknown_elevation_are_none() {
        let cfg = Config::default();
        assert!(admin_game_candidate(&admin_facts(ProcessElevation::NotElevated), &cfg, false, None).is_none());
        assert!(admin_game_candidate(&admin_facts(ProcessElevation::Unknown), &cfg, false, None).is_none());
    }

    #[test]
    fn admin_candidate_ignored_game_is_none() {
        let mut cfg = Config::default();
        cfg.ignored_admin_games.push("fortniteclient-win64-shipping.exe".into());
        assert!(admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, false, None).is_none());
        // The undetected prompt's ignore list suppresses it too.
        let mut cfg = Config::default();
        cfg.ignored_games.push("FortniteClient-Win64-Shipping.exe".into());
        assert!(admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, false, None).is_none());
    }

    #[test]
    fn admin_candidate_denylisted_and_windowed_are_none() {
        let cfg = Config::default();
        let mut facts = admin_facts(ProcessElevation::Elevated);
        facts.exe = Some("chrome.exe".into());
        assert!(admin_game_candidate(&facts, &cfg, false, None).is_none());
        let mut facts = admin_facts(ProcessElevation::Elevated);
        facts.coverage = 0.5;
        assert!(admin_game_candidate(&facts, &cfg, false, None).is_none());
        facts.coverage = FULLSCREEN_COVERAGE;
        assert!(admin_game_candidate(&facts, &cfg, false, None).is_some());
    }

    #[test]
    fn admin_candidate_suppressed_when_recorder_elevated_or_session_works() {
        let cfg = Config::default();
        assert!(admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, true, None).is_none());
        // A working session for the same pid suppresses the warning...
        assert!(admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, false, Some(4242)).is_none());
        // ...but a session for another game does not.
        assert!(admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, false, Some(777)).is_some());
    }

    #[test]
    fn admin_candidate_title_key_when_exe_unknown() {
        let cfg = Config::default();
        let mut facts = admin_facts(ProcessElevation::Elevated);
        facts.exe = None;
        facts.title = "  Some   Game  ".into();
        let candidate = admin_game_candidate(&facts, &cfg, false, None).expect("title-keyed candidate");
        assert_eq!(candidate.ignore_key, "title:some game");
        assert_eq!(candidate.name, "Some   Game");
        assert!(candidate.exe.is_none());
        // No exe and no title: nothing to name or ignore by.
        facts.title = "   ".into();
        assert!(admin_game_candidate(&facts, &cfg, false, None).is_none());
        // A title-keyed ignore suppresses it.
        let mut cfg = Config::default();
        cfg.ignored_admin_games.push("title:some game".into());
        facts.title = "Some Game".into();
        assert!(admin_game_candidate(&facts, &cfg, false, None).is_none());
    }

    #[test]
    fn admin_watch_prompts_after_streak_and_respects_dismissal() {
        let cfg = Config::default();
        let candidate =
            admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, false, None).unwrap();
        let mut watch = AdminWatch::default();
        assert_eq!(watch.observe(Some(&candidate)), WatchEvent::None);
        assert_eq!(watch.observe(Some(&candidate)), WatchEvent::None);
        assert_eq!(watch.observe(Some(&candidate)), WatchEvent::Show);
        assert_eq!(watch.observe(Some(&candidate)), WatchEvent::None);
        watch.dismissed(&candidate.ignore_key);
        for _ in 0..5 {
            assert_eq!(watch.observe(Some(&candidate)), WatchEvent::None);
        }
        assert!(watch.prompted.is_none());
    }

    #[test]
    fn admin_watch_clears_after_absence() {
        let cfg = Config::default();
        let candidate =
            admin_game_candidate(&admin_facts(ProcessElevation::Elevated), &cfg, false, None).unwrap();
        let mut watch = AdminWatch::default();
        for _ in 0..3 {
            watch.observe(Some(&candidate));
        }
        for _ in 0..PROMPT_ABSENT_POLLS {
            assert_eq!(watch.observe(None), WatchEvent::None);
        }
        assert_eq!(watch.observe(None), WatchEvent::Clear);
    }

    #[test]
    fn admin_notice_gate_stamps_once_per_cooldown() {
        let gate = Mutex::new(None);
        assert!(admin_notice_due(&gate));
        assert!(!admin_notice_due(&gate));
        *gate.lock().unwrap() = Some(Instant::now() - ADMIN_NOTICE_COOLDOWN);
        assert!(admin_notice_due(&gate));
    }

    #[test]
    fn games_recording_never_falls_back_to_the_desktop() {
        let cfg = Config { mode: CaptureMode::GameDetection, games: vec![], ..Config::default() };
        assert!(recording_target(&cfg).is_err());
    }

    #[test]
    fn screen_selection_uses_primary_monitor_instead_of_the_foreground_window() {
        let cfg = Config { mode: CaptureMode::ScreenCapture, games: Vec::new(), ..Config::default() };
        let selection = desired(&cfg, Some(Target { hwnd: 1, pid: 1 })).expect("primary display");
        let monitor = Monitor::primary().unwrap();
        assert_eq!(selection.target, CaptureTarget::Monitor(monitor.as_raw_hmonitor() as usize));
        assert!(selection.game_window.is_none());
        assert!(!selection.minimized);
        assert_eq!(desired(&cfg, None).unwrap().target, selection.target);
    }

    fn candidate(hwnd: usize, pid: u32, area: u64) -> GameWindow {
        GameWindow { target: Target { hwnd, pid }, name: "game.exe".into(), area, owned: false, minimized: false }
    }

    #[test]
    fn game_names_match_case_insensitively() {
        let g = vec!["VALORANT-Win64-Shipping.exe".to_string()];
        assert!(is_game("valorant-win64-shipping.exe", &g));
        assert!(!is_game("chrome.exe", &g));
    }

    #[test]
    fn selection_sticks_to_the_preferred_pid_regardless_of_focus() {
        // Switching pids is FocusFollow's decision; selection itself
        // never drifts to the foreground game on its own.
        let first = candidate(10, 1, 1920 * 1080);
        let second = candidate(20, 2, 2560 * 1440);
        let previous = first.target;
        let windows = [second, first];
        assert_eq!(select_game_window(&windows, Some(1), Some(previous), Some(99)).unwrap().target, previous);
        assert_eq!(select_game_window(&windows, Some(1), Some(previous), Some(20)).unwrap().target, previous);
        // Once FocusFollow moves the preference, selection follows it.
        assert_eq!(select_game_window(&windows, Some(2), Some(previous), Some(20)).unwrap().target.pid, 2);
    }

    #[test]
    fn main_window_replaces_splash_and_owned_dialog_does_not_win() {
        let splash = candidate(10, 1, 400 * 300);
        let main = candidate(11, 1, 1920 * 1080);
        let mut dialog = candidate(12, 1, 3840 * 2160);
        dialog.owned = true;
        let previous = splash.target;
        let expected = main.target;
        assert_eq!(select_game_window(&[splash, dialog, main.clone()], Some(1), Some(previous), None).unwrap().target, expected);
        assert_eq!(select_game_window(&[main], Some(1), Some(previous), None).unwrap().target, expected);
    }

    #[test]
    fn minimized_main_window_wins_by_restored_area_without_previous_target() {
        // Both windows minimized before ClipaAe ever saw the game:
        // the main window's restored area beats the splash, so the
        // waiting target is the game window itself.
        let mut splash = candidate(10, 1, 400 * 300);
        splash.minimized = true;
        let mut main = candidate(11, 1, 1920 * 1080);
        main.minimized = true;
        let windows = [splash, main];
        let selected = select_game_window(&windows, Some(1), None, None).unwrap();
        assert_eq!(selected.target.hwnd, 11);
        assert!(selected.minimized);
    }

    #[test]
    fn minimized_game_stays_selected_and_reused_hwnd_changes_identity() {
        let mut minimized = candidate(10, 1, 0);
        minimized.minimized = true;
        let previous = minimized.target;
        let other = candidate(20, 2, 1000 * 1000);
        assert!(select_game_window(&[other.clone(), minimized], Some(1), Some(previous), Some(20)).unwrap().minimized);
        let reused = candidate(10, 3, 800 * 600);
        assert_eq!(select_game_window(&[other, reused], Some(1), Some(previous), Some(20)).unwrap().target.pid, 2);
    }

    #[test]
    fn native_game_window_survives_title_changes_minimize_and_restore() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::{SetWindowTextW, ShowWindow, SW_MINIMIZE, SW_SHOWNOACTIVATE};
        let window = crate::test_window::TestWindow::new();
        let exe = std::env::current_exe().unwrap();
        let games = vec![exe.file_name().unwrap().to_string_lossy().into_owned()];
        // Bootstrap: the window is minimized before the first scan,
        // with no previous target. The restored size must still make
        // it the waiting game (the 0.1.11 CS2 failure). ShowWindow
        // crosses to the window's own thread, so poll briefly for
        // the minimized state to land.
        unsafe { let _ = ShowWindow(window.handle(), SW_MINIMIZE); }
        let mut waiting = None;
        for _ in 0..100 {
            if let Some(found) = find_game_window(&games, None).filter(|w| w.minimized) {
                waiting = Some(found);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let waiting = waiting
            .expect("minimized own test window must be found before any preferred target");
        assert_eq!(waiting.target.hwnd, window.hwnd);
        assert_eq!(waiting.target.pid, std::process::id());
        assert!(waiting.minimized);
        assert!(waiting.area >= 200 * 200, "restored area, got {}", waiting.area);
        unsafe { let _ = ShowWindow(window.handle(), SW_SHOWNOACTIVATE); }
        let initial = find_game_window(&games, Some(waiting.target)).expect("restored window must be capturable");
        assert_eq!(initial.target, waiting.target);
        assert!(!initial.minimized);
        unsafe { SetWindowTextW(window.handle(), w!("Completely different title - channel name")).unwrap(); }
        assert_eq!(find_game_window(&games, Some(initial.target)).unwrap().target, initial.target);
        unsafe { let _ = ShowWindow(window.handle(), SW_MINIMIZE); }
        assert!(find_game_window(&games, Some(initial.target)).unwrap().minimized);
        unsafe { let _ = ShowWindow(window.handle(), SW_SHOWNOACTIVATE); }
        let restored = find_game_window(&games, Some(initial.target)).unwrap();
        assert_eq!(restored.target, initial.target);
        assert!(!restored.minimized);
        drop(window);
        assert!(find_game_window(&games, Some(initial.target)).is_none());
    }
}
