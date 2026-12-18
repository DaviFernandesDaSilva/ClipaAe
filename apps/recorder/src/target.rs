//! Decides *what* to record and keeps a capture session running for it.
//!
//! - `GameDetection`: stays attached to a known game's main window across focus changes.
//! - `ScreenCapture`: records the primary display independently of focus.
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use encore_common::ipc::{RecorderState, RecorderStatus};
use encore_common::{pretty_game_name, CaptureMode, Config};
use windows_capture::window::Window;
use windows_capture::monitor::Monitor;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetForegroundWindow, GetWindow, GetWindowRect, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, GW_OWNER,
};

use crate::encoder::Err;
use crate::notify::{SaveNotifier, SaveOutcome};
use crate::procs;
use crate::prompt::{self, GameAction, PromptRequest};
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
/// which executable owns it and how much of its monitor it covers.
struct ForegroundFacts {
    exe: String,
    pid: u32,
    coverage: f64,
}

/// The foreground window's executable and monitor coverage, when the
/// window is visible, not minimized, belongs to another process, and
/// has a plausible executable name. Policy (denylist, ignored, listed,
/// coverage threshold) lives in [`decide_no_session_clip`].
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
        let processes = procs::snapshot();
        let exe = processes.get(&pid)?;
        if !encore_common::processes::valid_executable(exe) {
            return None;
        }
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
            exe: exe.clone(),
            pid,
            coverage: win_area / mon_area,
        })
    }
}

/// Decide what the foreground facts mean under the current config.
fn foreground_decision(cfg: &Config, facts: &ForegroundFacts) -> NoSessionClipDecision {
    decide_no_session_clip(
        Some(&facts.exe),
        Some(facts.coverage),
        is_denylisted(&facts.exe),
        cfg.ignored_games.iter().any(|g| g.eq_ignore_ascii_case(&facts.exe)),
        is_game(&facts.exe, &cfg.games),
    )
}

/// The foreground app when it looks like an unlisted fullscreen game:
/// visible, not minimized, covering at least 90% of its monitor, and not
/// a known game, an ignored executable, or a denylisted shell/browser.
fn foreground_candidate(cfg: &Config) -> Option<(String, u32)> {
    let facts = foreground_facts()?;
    match foreground_decision(cfg, &facts) {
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
    match foreground_decision(cfg, &facts) {
        NoSessionClipDecision::AutoAdd(exe) => Some(exe),
        NoSessionClipDecision::NoGame => None,
    }
}

/// Apply a prompt/tray/IPC decision about an undetected game: persist the
/// config change, reload capture, and clear the pending prompt.
fn apply_game_action(
    action: GameAction,
    cfg: &Mutex<Config>,
    reload: &AtomicBool,
    status: &Mutex<RecorderStatus>,
    watch: &mut UndetectedWatch,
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

fn enumerate_game_windows(games: &[String], preferred: Option<Target>) -> Vec<GameWindow> {
    let processes = procs::snapshot();
    let mut candidates = Vec::new();
    let Ok(windows) = Window::enumerate() else { return candidates };
    for w in windows {
        let Ok(pid) = w.process_id() else { continue };
        let Some(name) = processes.get(&pid) else { continue };
        if !is_game(name, games) {
            continue;
        }
        let target = Target { hwnd: w.as_raw_hwnd() as usize, pid };
        let hwnd = HWND(w.as_raw_hwnd());
        let minimized = unsafe { IsIconic(hwnd).as_bool() };
        let mut rect = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut rect) }.is_err() {
            continue;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        if (width < 200 || height < 200) && !(minimized && preferred == Some(target)) {
            continue;
        }
        candidates.push(GameWindow {
            target, name: name.clone(),
            area: width.max(0) as u64 * height.max(0) as u64,
            owned: unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok(), minimized,
        });
    }
    candidates
}

fn foreground_hwnd() -> Option<usize> {
    Window::foreground().ok().map(|w| w.as_raw_hwnd() as usize)
}

fn find_game_window(games: &[String], preferred: Option<Target>) -> Option<GameWindow> {
    let candidates = enumerate_game_windows(games, preferred);
    select_game_window(&candidates, preferred.map(|p| p.pid), preferred, foreground_hwnd()).cloned()
}

/// Game-detection selection for the supervisor: enumerate running listed
/// games, let [`crate::focus::FocusFollow`] decide whether focus moved
/// capture to another game, then pick that game's best window.
fn desired_game(
    cfg: &Config,
    follow: &mut crate::focus::FocusFollow,
    current: Option<Target>,
    saving: bool,
) -> Option<CaptureSelection> {
    let candidates = enumerate_game_windows(&cfg.games, current);
    let foreground = foreground_hwnd();
    let foreground_pid = candidates
        .iter()
        .find(|w| Some(w.target.hwnd) == foreground)
        .map(|w| w.target.pid);
    let mut running: Vec<u32> = candidates.iter().map(|w| w.target.pid).collect();
    running.sort_unstable();
    running.dedup();
    let preferred_pid = follow.observe(current.map(|t| t.pid), &running, foreground_pid, saving);
    select_game_window(&candidates, preferred_pid, current, foreground).map(|window| CaptureSelection {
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
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        let mut current: Option<(CaptureTarget, Option<Target>, CaptureControl)> = None;
        let mut last_perf_key: Option<(bool, Option<(CaptureTarget, Option<Target>)>)> = None;
        let mut preferred = None;
        let mut announced_wait = false;
        let mut watch = UndetectedWatch::default();
        let mut follow = crate::focus::FocusFollow::new();
        while !stop.load(Ordering::Relaxed) {
            while let Ok(action) = game_actions.try_recv() {
                apply_game_action(action, &cfg, &reload, &status, &mut watch, &on_status_change);
            }
            let cfg_snap = cfg.lock().unwrap().clone();
            let reloaded = reload.swap(false, Ordering::Relaxed);
            if reloaded {
                preferred = None;
                follow.reset();
            }
            let (enabled, saving) = {
                let st = status.lock().unwrap();
                (
                    st.clipper_enabled.unwrap_or(true),
                    st.state == RecorderState::Saving,
                )
            };
            let selected = if !enabled {
                None
            } else if cfg_snap.mode == CaptureMode::GameDetection {
                desired_game(&cfg_snap, &mut follow, preferred, saving)
            } else {
                desired(&cfg_snap, preferred)
            };
            preferred = selected.as_ref().and_then(|w| w.game_window);
            let selected_key = selected.as_ref().map(|s| (s.target, s.game_window));
            // Keep the minimized game selected, but stop capture until restoration.
            // The new session starts a fresh replay history.
            let want = selected.filter(|w| !w.minimized);
            // Undetected-game watch: only while nothing is being captured
            // in game-detection mode.
            if enabled && cfg_snap.mode == CaptureMode::GameDetection && want.is_none() {
                let candidate = foreground_candidate(&cfg_snap);
                match watch.observe(candidate.as_ref().map(|(exe, _)| exe.as_str())) {
                    WatchEvent::Show => {
                        let exe = watch.prompted.clone().unwrap_or_default();
                        let pid = candidate.as_ref().map(|(_, pid)| *pid).unwrap_or(0);
                        status.lock().unwrap().undetected_game = Some(exe.clone());
                        on_status_change();
                        prompt::show(PromptRequest {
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
        let initial = find_game_window(&games, None).expect("own test window must be capturable");
        assert_eq!(initial.target.hwnd, window.hwnd);
        assert_eq!(initial.target.pid, std::process::id());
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
