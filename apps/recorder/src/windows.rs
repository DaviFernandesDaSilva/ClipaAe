//! ClipaAe headless recorder: multi-track WGC/MF capture, tray icon, named-pipe IPC, global save hotkey.
#[path = "audio.rs"]
pub(crate) mod audio;
#[path = "clip.rs"]
pub(crate) mod clip;
#[path = "clock.rs"]
pub(crate) mod clock;
#[path = "diagnostics.rs"]
pub(crate) mod diagnostics;
#[path = "encoder.rs"]
pub(crate) mod encoder;
#[path = "ipc.rs"]
pub(crate) mod ipc;
#[path = "notify.rs"]
pub(crate) mod notify;
#[path = "overlay.rs"]
pub(crate) mod overlay;
#[path = "packet_sink.rs"]
pub(crate) mod packet_sink;
#[path = "perf.rs"]
pub(crate) mod perf;
#[path = "procs.rs"]
pub(crate) mod procs;
#[path = "prompt.rs"]
pub(crate) mod prompt;
#[path = "recorder.rs"]
pub(crate) mod recorder;
#[path = "save_worker.rs"]
pub(crate) mod save_worker;
#[path = "screen_recording.rs"]
pub(crate) mod screen_recording;
#[path = "target.rs"]
pub(crate) mod target;
#[path = "telemetry.rs"]
pub(crate) mod telemetry;
#[cfg(test)]
#[path = "test_window.rs"]
pub(crate) mod test_window;
#[cfg(test)]
#[path = "library_lifecycle_test.rs"]
pub(crate) mod library_lifecycle_test;
#[cfg(test)]
#[path = "application_audio_test.rs"]
pub(crate) mod application_audio_test;
#[path = "sound.rs"]
pub(crate) mod sound;
#[path = "tray.rs"]
pub(crate) mod tray;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use encore_common::ipc::{RecorderState, RecorderStatus, ScreenRecordingState};
use encore_common::tray_icon::TrayBadge;
use encore_common::{parse_hotkey, pretty_game_name, CaptureMode, Config};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, KillTimer,
    PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetTimer,
    TranslateMessage, MSG, WM_APP, WM_COMMAND,
    WM_DESTROY, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

const WM_UPDATE_TRAY: u32 = WM_APP + 20;
const WM_TRAY_CMD: u32 = WM_APP + 21;
const WM_TRAY_EVENT: u32 = WM_APP + 22;
const WM_RESTORE_TRAY: u32 = WM_APP + 23;
const WM_SAVE_OUTCOME: u32 = WM_APP + 24;

fn taskbar_created_message() -> u32 {
    static MESSAGE: OnceLock<u32> = OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

fn apply_cli_overrides(cfg: &mut Config, args: &[String]) {
    if let Some(d) = args.iter().skip_while(|a| *a != "--device").nth(1) {
        cfg.audio_device = Some(d.clone());
        cfg.audio_mode = encore_common::AudioMode::Devices;
    }
    if let Some(m) = args.iter().skip_while(|a| *a != "--mode").nth(1) {
        // Keep --mode window working for existing launchers while exposing screen mode.
        cfg.mode = if m.starts_with(['w', 's']) { CaptureMode::ScreenCapture } else { CaptureMode::GameDetection };
    }
    if let Some(f) = args.iter().skip_while(|a| *a != "--fps").nth(1).and_then(|s| s.parse::<u32>().ok()) {
        cfg.fps = f.clamp(1, 240);
    }
    if let Some(h) = args.iter().skip_while(|a| *a != "--height").nth(1).and_then(|s| s.parse::<u32>().ok()) {
        cfg.height = h;
    }
}

/// What a clip-save request should do, decided purely from the capture
/// state and the notice throttle so it can be unit-tested.
#[derive(Debug, PartialEq, Eq)]
enum SaveRequest {
    /// A session is buffering: ask it to save.
    Save,
    /// Nothing is recording: auto-add a plausible game in focus, or
    /// announce the failure like any save outcome.
    NotifyNoGame,
    /// A no-game notice went out moments ago: stay quiet.
    Throttled,
}

/// No-game notices repeat at most once per this window, so hotkey spam
/// cannot stack balloons.
const NO_GAME_NOTICE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(3);

fn decide_save_request(state: RecorderState, since_last_notice: Option<std::time::Duration>) -> SaveRequest {
    if matches!(state, RecorderState::Recording | RecorderState::Saving) {
        return SaveRequest::Save;
    }
    match since_last_notice {
        Some(elapsed) if elapsed < NO_GAME_NOTICE_INTERVAL => SaveRequest::Throttled,
        _ => SaveRequest::NotifyNoGame,
    }
}

/// How long a clip save may run before the "saving" overlay appears.
/// Fast saves finish inside this window and only ever show the final
/// notice, so the pending panel never flashes for nothing; slow saves
/// (the rare-keyframe trim) still get their progress signal. The clip
/// sound is not delayed: it is the instant press feedback.
const SAVING_OVERLAY_DELAY: std::time::Duration = std::time::Duration::from_millis(900);
const SAVING_OVERLAY_TIMER: usize = 3;

struct DelayedSavingOverlay {
    due: std::time::Instant,
    request: overlay::OverlayRequest,
    shown: bool,
}

/// Pending "saving" overlays waiting out SAVING_OVERLAY_DELAY, oldest
/// first. A final clip outcome retires the oldest entry whether it
/// was shown or not, so a fast save never surfaces the pending panel
/// and a slow one has it replaced by the final notice.
#[derive(Default)]
struct SavingOverlayGate {
    pending: VecDeque<DelayedSavingOverlay>,
}

impl SavingOverlayGate {
    fn push(&mut self, request: overlay::OverlayRequest, now: std::time::Instant) {
        self.pending.push_back(DelayedSavingOverlay {
            due: now + SAVING_OVERLAY_DELAY,
            request,
            shown: false,
        });
    }

    /// The oldest save reached its final outcome: drop its pending
    /// entry. Returns true when it had already been shown.
    fn retire_oldest(&mut self) -> bool {
        self.pending.pop_front().map(|entry| entry.shown).unwrap_or(false)
    }

    /// Requests whose delay elapsed and that have not shown yet.
    fn take_due(&mut self, now: std::time::Instant) -> Vec<overlay::OverlayRequest> {
        let mut due = Vec::new();
        for entry in &mut self.pending {
            if !entry.shown && entry.due <= now {
                entry.shown = true;
                due.push(entry.request.clone());
            }
        }
        due
    }

    fn next_due(&self) -> Option<std::time::Instant> {
        self.pending.iter().filter(|e| !e.shown).map(|e| e.due).min()
    }

    fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}

#[cfg(test)]
mod saving_overlay_gate_tests {
    use super::*;

    fn request(title: &str) -> overlay::OverlayRequest {
        overlay::OverlayRequest {
            title: title.into(),
            body: String::new(),
            success: false,
            pending: true,
            clip_path: None,
            position: encore_common::OverlayPosition::TopRight,
            duration_secs: 3,
            show_thumbnail: false,
            accent_color: "#c20114".into(),
        }
    }

    #[test]
    fn fast_save_never_shows_the_saving_overlay() {
        let start = std::time::Instant::now();
        let mut gate = SavingOverlayGate::default();
        gate.push(request("saving"), start);
        // Final outcome (saved or failed) lands before the delay.
        assert!(!gate.retire_oldest());
        assert!(gate.take_due(start + SAVING_OVERLAY_DELAY).is_empty());
        assert!(gate.is_empty());
    }

    #[test]
    fn slow_save_shows_saving_once_then_final_retires_it() {
        let start = std::time::Instant::now();
        let mut gate = SavingOverlayGate::default();
        gate.push(request("saving"), start);
        assert!(gate.take_due(start + std::time::Duration::from_millis(100)).is_empty());
        let due = gate.take_due(start + SAVING_OVERLAY_DELAY);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].title, "saving");
        // Shown once only, and the final outcome retires it as shown.
        assert!(gate.take_due(start + SAVING_OVERLAY_DELAY * 2).is_empty());
        assert!(gate.retire_oldest());
        assert!(gate.is_empty());
    }

    #[test]
    fn queued_saves_retire_in_order() {
        let start = std::time::Instant::now();
        let mut gate = SavingOverlayGate::default();
        gate.push(request("first"), start);
        gate.push(request("second"), start + std::time::Duration::from_millis(200));
        assert!(!gate.retire_oldest());
        let due = gate.take_due(start + SAVING_OVERLAY_DELAY + std::time::Duration::from_millis(200));
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].title, "second");
        assert!(gate.retire_oldest());
    }
}

/// Ask for a clip save. With no capture session running the request used
/// to vanish silently; now it reports through the same channel as
/// finished saves, so the outcome gets the identical balloon + sound +
/// overlay treatment (and the same user gates) as a saved clip.
///
/// When an unlisted game is in focus, the press adds it automatically
/// (the same `AddGame` path the undetected-game prompt uses) and reports
/// `GameAutoAdded` instead of the no-game failure. The save itself is
/// deliberately not armed: recording only just started, and the notice
/// tells the user to press again in a bit. The 3 s notice throttle
/// covers the auto-add too, so hotkey spam cannot stack notices while
/// the supervisor brings the new session up.
fn request_save(
    save: &AtomicBool,
    status: &Mutex<RecorderStatus>,
    notifier: &notify::SaveNotifier,
    cfg: &Mutex<Config>,
    game_actions: &mpsc::Sender<prompt::GameAction>,
    recording_notice_gate: &Mutex<Option<std::time::Instant>>,
    admin_notice_gate: &Mutex<Option<std::time::Instant>>,
) {
    static LAST_NOTICE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let state = status.lock().unwrap().state;
    let since_last = LAST_NOTICE.lock().unwrap().map(|t| t.elapsed());
    match decide_save_request(state, since_last) {
        SaveRequest::Save => save.store(true, Ordering::Relaxed),
        SaveRequest::NotifyNoGame => {
            *LAST_NOTICE.lock().unwrap() = Some(std::time::Instant::now());
            let cfg_snap = cfg.lock().unwrap().clone();
            // An elevated game in focus explains the missing session:
            // name it (respecting the 60 s notice gate) instead of the
            // generic no-game failure, and never auto-add it.
            if let Some(candidate) = target::admin_candidate_now(&cfg_snap) {
                if target::admin_notice_due(admin_notice_gate) {
                    notifier(notify::SaveOutcome::AdminGame {
                        name: candidate.name,
                        likely: candidate.likely,
                    });
                }
                return;
            }
            match target::auto_add_candidate(&cfg_snap) {
                Some(exe) => {
                    let pretty = pretty_game_name(&exe);
                    let _ = game_actions.send(prompt::GameAction::AddGame(exe));
                    // The session this starts would announce itself via
                    // RecordingStarted; the auto-added notice already
                    // says recording began, so hold that one back.
                    target::mark_recording_notice_shown(recording_notice_gate);
                    notifier(notify::SaveOutcome::GameAutoAdded(pretty));
                }
                None => notifier(notify::SaveOutcome::NoGame),
            }
        }
        SaveRequest::Throttled => {}
    }
}

fn badge_for_status(st: &RecorderStatus) -> TrayBadge {
    if st.screen_recording.state != ScreenRecordingState::Idle {
        return TrayBadge::Recording;
    }
    match st.state {
        RecorderState::Idle => TrayBadge::Ready,
        RecorderState::Recording | RecorderState::Saving => TrayBadge::Recording,
    }
}

fn format_status_text(st: &RecorderStatus, language: encore_common::Language) -> (String, String) {
    let pt = language.is_pt_br();
    let screen_status = match st.screen_recording.state {
        ScreenRecordingState::Starting => Some(if pt { "Iniciando gravação..." } else { "Starting recording..." }.into()),
        ScreenRecordingState::Recording => Some(format!(
            "{} {}",
            if pt { "Gravando" } else { "Recording" },
            st.screen_recording.target.as_deref().unwrap_or(if pt { "fonte selecionada" } else { "selected source" })
        )),
        ScreenRecordingState::Paused => Some(if pt { "Gravação pausada" } else { "Recording paused" }.into()),
        ScreenRecordingState::Saving => Some(if pt { "Salvando gravação..." } else { "Saving recording..." }.into()),
        ScreenRecordingState::Idle => None,
    };
    if let Some(text) = screen_status {
        return (format!("ClipaAe - {text}"), format!("Status: {text}"));
    }
    if st.clipper_enabled == Some(false) {
        let off = if pt { "Clipper desligado" } else { "Clipper off" };
        return (format!("ClipaAe - {off}"), format!("Status: {off}"));
    }
    let recording = if pt { "Gravando" } else { "Recording" };
    let saving_clip = if pt { "Salvando clip..." } else { "Saving clip..." };
    // Idle with a named detection state says what is actually
    // happening (minimized game, unlisted known game, capture
    // failure) instead of a generic "ready".
    let idle_text = match &st.detection {
        Some(detection) => {
            use encore_common::diagnostics::DetectionKind;
            let name = detection
                .name
                .as_deref()
                .or(detection.exe.as_deref())
                .unwrap_or(if pt { "Jogo" } else { "Game" });
            match detection.kind {
                DetectionKind::MinimizedWaiting => {
                    if pt { format!("{name} minimizado") } else { format!("{name} minimized") }
                }
                DetectionKind::KnownGameNotListed => {
                    if pt { format!("{name} aberto, fora da lista") } else { format!("{name} running, not listed") }
                }
                DetectionKind::NotCapturable => {
                    if pt { format!("{name} detectado, sem captura") } else { format!("{name} detected, not capturable") }
                }
            }
        }
        None => if pt { "Pronto para capturar".into() } else { "Ready to capture".into() },
    };
    let tip = match st.state {
        RecorderState::Idle => format!("ClipaAe - {idle_text}"),
        RecorderState::Recording => format!("ClipaAe - {recording} {}", st.target.as_deref().unwrap_or("")),
        RecorderState::Saving => format!("ClipaAe - {saving_clip}"),
    };
    let menu = match st.state {
        RecorderState::Idle => format!("Status: {idle_text}"),
        RecorderState::Recording => format!("Status: {recording} {}", st.target.as_deref().unwrap_or("")),
        RecorderState::Saving => format!("Status: {saving_clip}"),
    };
    (tip, menu)
}

unsafe extern "system" fn msg_wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == taskbar_created_message() && msg != 0 {
        // Broadcasts are delivered directly to the window procedure, bypassing
        // GetMessage. Queue the work for the loop that owns TrayIcon.
        unsafe { let _ = PostMessageW(Some(hwnd), WM_RESTORE_TRAY, WPARAM(0), LPARAM(0)); }
        return LRESULT(0);
    }
    match msg {
        tray::WM_TRAY_CALLBACK => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_TRAY_EVENT, wp, lp);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_TRAY_CMD, wp, lp);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn hotkey_cache_key(role: &str, hotkey_str: &str) -> String {
    format!("{role}\u{1}{hotkey_str}")
}

fn try_register_hotkey(
    manager: &GlobalHotKeyManager,
    role: &str,
    hotkey_str: &str,
    failures: &mut encore_common::HotkeyFailureCache,
) -> Result<HotKey, String> {
    let key = hotkey_cache_key(role, hotkey_str);
    if let Some(error) = failures.cached_error(&key) {
        return Err(error);
    }
    let hk = parse_hotkey(hotkey_str)?;
    match manager.register(hk) {
        Ok(()) => {
            failures.record_success(&key);
            Ok(hk)
        }
        Err(e) => {
            let error = format!(
                "Could not register the {role} hotkey {hotkey_str}: {e}. Another app probably uses it; change the hotkey in Settings."
            );
            failures.record_failure(&key, error.clone());
            Err(error)
        }
    }
}

fn create_message_window() -> HWND {
    unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(msg_wnd_proc),
            lpszClassName: w!("ClipaAeRecorderMsgWin"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        // Message-only windows never receive TaskbarCreated broadcasts. Keep an
        // invisible top-level tool window instead (no taskbar or Alt+Tab entry).
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("ClipaAeRecorderMsgWin"),
            w!("ClipaAeRecorder"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .expect("create message window")
    }
}

#[cfg(test)]
mod tray_window_tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetParent, IsWindowVisible, PeekMessageW, SendMessageW, PM_REMOVE,
    };

    #[test]
    fn hidden_top_level_window_forwards_taskbar_created_to_recorder_loop() {
        let hwnd = create_message_window();
        unsafe {
            assert!(!IsWindowVisible(hwnd).as_bool());
            assert!(GetParent(hwnd).is_err());
            let message = taskbar_created_message();
            assert_ne!(message, 0);
            SendMessageW(hwnd, message, None, None);
            let mut queued = MSG::default();
            assert!(PeekMessageW(&mut queued, Some(hwnd), WM_RESTORE_TRAY, WM_RESTORE_TRAY, PM_REMOVE).as_bool());
            assert_eq!(queued.message, WM_RESTORE_TRAY);
            DestroyWindow(hwnd).unwrap();
        }
    }
}

fn replay_config_changed(old: &Config, new: &Config) -> bool {
    let mut normalized = new.clone();
    normalized.recording = old.recording.clone();
    normalized.recording_hotkey = old.recording_hotkey.clone();
    normalized.start_with_windows = old.start_with_windows;
    normalized.hotkey = old.hotkey.clone();
    // Elevation preferences never restart capture by themselves.
    normalized.open_as_administrator = old.open_as_administrator;
    normalized.ignored_admin_games = old.ignored_admin_games.clone();
    // Telemetria idem: ligar/desligar o toggle (ou o install_id da
    // migracao) nunca reinicia a captura; a thread da telemetria
    // rele a config compartilhada sozinha.
    normalized.install_id = old.install_id.clone();
    normalized.telemetry_enabled = old.telemetry_enabled;
    *old != normalized
}

/// Pure decision: should this recorder relaunch itself elevated at
/// startup? Only when the user opted in, this instance is not already
/// elevated, it is not itself the relaunch, and the user did not
/// decline the UAC prompt when the UI opened.
fn should_self_elevate(
    open_as_administrator: bool,
    elevated: bool,
    has_relaunch_arg: bool,
    declined_env: bool,
) -> bool {
    open_as_administrator && !elevated && !has_relaunch_arg && !declined_env
}

/// Probe the clip library database for mixed-elevation write access.
/// The recorder never opens the DB itself; this only surfaces a
/// permission problem in the status instead of letting the library
/// fail silently. Opening read+write without create/truncate and
/// closing immediately does not disturb SQLite.
fn probe_storage_problem() -> Option<String> {
    let db = Config::dir().join("clipaae.db");
    if !db.exists() {
        return None;
    }
    match std::fs::OpenOptions::new().read(true).write(true).open(&db) {
        Ok(_) => None,
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Some(
            "A biblioteca de clips (clipaae.db) está sem permissão de escrita. Ela pode ter sido criada com o ClipaAe como administrador. Reinicia como administrador ou confere as permissões da pasta.".into(),
        ),
        Err(_) => None,
    }
}

/// Probe that the clips folder can actually be written, so a removed
/// drive or a permission change warns before the first clip press
/// discovers it by losing the clip. Creates and removes one small
/// probe file; any failure names the folder and the recovery.
fn probe_clips_folder(cfg: &Config) -> Option<String> {
    let dir = &cfg.clips_dir;
    let probe = dir.join(".clipaae-probe");
    let result = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&probe, b"ok"))
        .and_then(|()| std::fs::remove_file(&probe));
    match result {
        Ok(()) => None,
        Err(e) if e.raw_os_error() == Some(112) => Some(format!(
            "O disco da pasta de clips ({}) encheu. Libera espaço ou troca a pasta nas Configurações — sem isso, os próximos clips não vão salvar.",
            dir.display()
        )),
        Err(e) => Some(format!(
            "Não consigo escrever na pasta de clips ({}): {e}. Confere se o drive está conectado ou troca a pasta nas Configurações — sem isso, os próximos clips não vão salvar.",
            dir.display()
        )),
    }
}

/// The storage banner shows one problem at a time: the database first
/// (the library itself is down), then the clips folder.
fn storage_problem_for(cfg: &Config) -> Option<String> {
    probe_storage_problem().or_else(|| probe_clips_folder(cfg))
}

pub fn main() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--audio-diag") {
        audio::diag();
        return;
    }

    // Load the config before the singleton: an opted-in elevated
    // start must relaunch (and exit) without ever claiming the lock.
    let mut initial_cfg = Config::load();
    let config_problem = encore_common::config_load_problem();
    let has_relaunch_arg = args.iter().any(|a| a == encore_common::processes::ADMIN_RELAUNCH_ARG);
    let declined_env = std::env::var(encore_common::processes::ADMIN_RELAUNCH_DECLINED_ENV)
        .is_ok_and(|v| v == "1");
    if should_self_elevate(
        initial_cfg.open_as_administrator,
        encore_common::processes::current_process_elevated(),
        has_relaunch_arg,
        declined_env,
    ) {
        match std::env::current_exe() {
            Ok(exe) => {
                let mut relaunch_args: Vec<String> = args.iter().skip(1).cloned().collect();
                relaunch_args.push(encore_common::processes::ADMIN_RELAUNCH_ARG.to_string());
                match encore_common::processes::relaunch_as_administrator(&exe, &relaunch_args) {
                    Ok(()) => {
                        eprintln!("ClipaAe recorder: relaunched as administrator");
                        return;
                    }
                    Err(encore_common::processes::AdminRelaunchError::Cancelled) => {
                        eprintln!("ClipaAe recorder: administrator start declined; continuing normally");
                    }
                    Err(encore_common::processes::AdminRelaunchError::Failed(error)) => {
                        eprintln!("ClipaAe recorder: administrator start failed ({error}); continuing normally");
                    }
                }
            }
            Err(error) => {
                eprintln!("ClipaAe recorder: cannot locate own executable ({error}); continuing normally");
            }
        }
    }
    apply_cli_overrides(&mut initial_cfg, &args);

    // Single-instance lock so two recorders don't fight over the hotkey and IPC pipe.
    // A relaunched (elevated) instance waits up to ~10 s for the
    // previous instance to release the lock while it exits.
    let _singleton = unsafe {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let h = CreateMutexW(None, false, w!("Local\\ClipaAeRecorderSingleton")).ok();
            if GetLastError() != ERROR_ALREADY_EXISTS {
                break h;
            }
            // Holding our handle would keep the mutex alive forever;
            // close it before waiting for the other instance to exit.
            if let Some(handle) = h {
                let _ = windows::Win32::Foundation::CloseHandle(handle);
            }
            if !has_relaunch_arg || std::time::Instant::now() >= deadline {
                eprintln!("ClipaAe recorder is already running.");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    };
    let res_label = if initial_cfg.height == 0 { "native".to_string() } else { format!("{}p", initial_cfg.height) };
    println!(
        "ClipaAe recorder - mode {:?}, hotkey {}, clip length {}s, {}, {} fps",
        initial_cfg.mode, initial_cfg.hotkey, initial_cfg.buffer_secs, res_label, initial_cfg.fps
    );

    let manager = GlobalHotKeyManager::new().expect("hotkey manager");
    let mut hotkey_failures = encore_common::HotkeyFailureCache::new();
    let (mut recording_hotkey, recording_hotkey_error) = match initial_cfg.validate_recording_shortcut()
        .and_then(|()| try_register_hotkey(&manager, "Start / Stop Recording", &initial_cfg.recording_hotkey, &mut hotkey_failures))
    {
        Ok(hotkey) => (Some(hotkey), None),
        Err(error) => (None, Some(error)),
    };
    let mut clipper_enabled = !args.iter().any(|a| a == "--no-clipper");
    let (mut current_hotkey, initial_hotkey_err) = if clipper_enabled {
        match try_register_hotkey(&manager, "Save Clip", &initial_cfg.hotkey, &mut hotkey_failures) {
            Ok(hk) => (Some(hk), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };

    let hwnd = create_message_window();
    let hotkey_error = Arc::new(Mutex::new(initial_hotkey_err.clone()));
    let status = Arc::new(Mutex::new(RecorderStatus {
        state: RecorderState::Idle,
        clipper_enabled: Some(clipper_enabled),
        target: None,
        mode: initial_cfg.mode,
        fps: initial_cfg.fps,
        height: initial_cfg.height,
        buffer_secs: initial_cfg.buffer_secs,
        hotkey: initial_cfg.hotkey.clone(),
        last_clip: None,
        error: initial_hotkey_err,
        audio_warnings: Default::default(),
        screen_recording: encore_common::ipc::ScreenRecordingStatus {
            shortcut_error: recording_hotkey_error,
            ..Default::default()
        },
        perf: None,
        undetected_game: None,
        elevated: encore_common::processes::current_process_elevated(),
        admin_game: None,
        publish_blocked: None,
        config_problem,
        storage_problem: storage_problem_for(&initial_cfg),
        last_capture_error: None,
        detection: None,
        audio_routing: None,
    }));
    let cfg_shared = Arc::new(Mutex::new(initial_cfg.clone()));
    let save = Arc::new(AtomicBool::new(false));
    let reload = Arc::new(AtomicBool::new(false));
    let stop = Arc::new(AtomicBool::new(false));

    let no_tray = args.iter().any(|a| a == "--no-tray");
    let mut tray_icon = {
        let st = status.lock().unwrap();
        tray::TrayIcon::new(hwnd, &format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st), !no_tray)
    };
    // Settle the tray icon with a MODIFY right after the ADD and pre-create
    // the overlay window, so the first save notice after launch is never
    // the cold-start one (it used to lose its visual while the sound played).
    {
        let st = status.lock().unwrap();
        tray_icon.set_state(&format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st));
    }
    eprintln!("ClipaAe boot: tray ready");
    if cfg_shared.lock().unwrap().overlay_enabled {
        overlay::warm_up();
        eprintln!("ClipaAe boot: overlay warm-up done");
    }

    let hwnd_raw = hwnd.0 as isize;
    let on_status_change = Arc::new(move || unsafe {
        let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_UPDATE_TRAY, WPARAM(0), LPARAM(0));
    });
    // Save workers report finished saves here; the message loop announces them
    // from the tray so capture threads never touch the shell directly.
    let save_outcomes: Arc<Mutex<VecDeque<notify::SaveOutcome>>> =
        Arc::new(Mutex::new(VecDeque::new()));
    let save_notifier: notify::SaveNotifier = {
        let outcomes = save_outcomes.clone();
        Arc::new(move |outcome| {
            outcomes.lock().unwrap().push_back(outcome);
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_SAVE_OUTCOME, WPARAM(0), LPARAM(0));
            }
        })
    };
    let perf = Arc::new(perf::PerfShared::new());
    // Decisions about undetected games (prompt buttons, tray menu, IPC)
    // converge on this channel; the supervisor applies them.
    let (game_action_tx, game_action_rx) = mpsc::channel::<prompt::GameAction>();
    prompt::init(game_action_tx.clone());
    // Shared "a recording notice was just shown" stamp: the supervisor
    // reads it for the RecordingStarted cooldown, and the clip-press
    // auto-add stamps it so its own session does not announce twice.
    let recording_notice_gate = Arc::new(Mutex::new(None::<std::time::Instant>));
    // Shared 60 s gate for admin-game balloon notices: the supervisor
    // stamps it when the prompt shows, clip presses respect it.
    let admin_notice_gate = Arc::new(Mutex::new(None::<std::time::Instant>));
    let supervisor = target::supervise(
        perf.clone(),
        cfg_shared.clone(),
        save.clone(),
        reload.clone(),
        stop.clone(),
        status.clone(),
        hotkey_error.clone(),
        on_status_change.clone(),
        save_notifier.clone(),
        game_action_rx,
        recording_notice_gate.clone(),
        admin_notice_gate.clone(),
    );
    eprintln!("ClipaAe boot: supervisor started");
    // Telemetria anonima: thread propria, depois do singleton pra
    // instancia duplicada nao contar duas vezes. O encerramento
    // (finish) fica pro fim do main, depois que o supervisor drena
    // os saves pendentes.
    let telemetry = telemetry::Telemetry::start(cfg_shared.clone());

    let screen = screen_recording::ScreenSession::new(
        status.clone(),
        on_status_change.clone(),
        save_notifier.clone(),
    );
    let ipc_shared = Arc::new(ipc::IpcShared {
        perf: perf.clone(),
        status: status.clone(),
        control_ack: Mutex::new(None),
        config: cfg_shared.clone(),
        screen: Mutex::new(screen_recording::ScreenRecorder::new(screen)),
        game_actions: game_action_tx.clone(),
    });
    ipc::start(hwnd, ipc_shared.clone(), stop.clone());

    let mut saving_overlays = SavingOverlayGate::default();
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);

            match msg.message {
                WM_RESTORE_TRAY => {
                    let st = status.lock().unwrap();
                    tray_icon.taskbar_created(&format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st));
                }
                WM_TIMER if msg.wParam.0 == tray::RETRY_TIMER => {
                    let st = status.lock().unwrap();
                    tray_icon.retry(&format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st));
                }
                WM_TIMER if msg.wParam.0 == tray::BALLOON_RETRY_TIMER => {
                    tray_icon.retry_notification();
                }
                WM_TIMER if msg.wParam.0 == SAVING_OVERLAY_TIMER => {
                    for request in saving_overlays.take_due(std::time::Instant::now()) {
                        if !overlay::show(request) {
                            eprintln!("ClipaAe: delayed saving overlay failed to show");
                        }
                    }
                    match saving_overlays.next_due() {
                        Some(due) => {
                            let wait = due
                                .saturating_duration_since(std::time::Instant::now())
                                .as_millis()
                                .clamp(1, u32::MAX as u128) as u32;
                            SetTimer(Some(hwnd), SAVING_OVERLAY_TIMER, wait, None);
                        }
                        None => {
                            let _ = KillTimer(Some(hwnd), SAVING_OVERLAY_TIMER);
                        }
                    }
                }
                WM_TRAY_EVENT | tray::WM_TRAY_CALLBACK => {
                    let (menu_status, hk, screen_state, undetected, admin_game) = {
                        let st = status.lock().unwrap();
                        (format_status_text(&st, cfg_shared.lock().unwrap().language).1, st.hotkey.clone(), st.screen_recording.state, st.undetected_game.clone(), st.admin_game.clone())
                    };
                    let recording_key = cfg_shared.lock().unwrap().recording_hotkey.clone();
                    if let Some(cmd) = tray_icon.handle_callback(msg.lParam, &menu_status, &hk, screen_state, clipper_enabled, &recording_key, cfg_shared.lock().unwrap().language, undetected.as_deref(), admin_game.as_ref()) {
                        let _ = PostMessageW(Some(hwnd), WM_TRAY_CMD, WPARAM(cmd), LPARAM(0));
                    }
                }
                WM_TRAY_CMD => {
                    let cmd = msg.wParam.0 & 0xffff;
                    match cmd {
                        tray::CMD_SAVE_CLIP if clipper_enabled => {
                            println!("Saving clip (tray)...");
                            request_save(&save, &status, &save_notifier, &cfg_shared, &game_action_tx, &recording_notice_gate, &admin_notice_gate);
                        }
                        tray::CMD_ADD_GAME => {
                            if let Some(exe) = status.lock().unwrap().undetected_game.clone() {
                                let _ = game_action_tx.send(prompt::GameAction::AddGame(exe));
                            }
                        }
                        tray::CMD_IGNORE_GAME => {
                            if let Some(exe) = status.lock().unwrap().undetected_game.clone() {
                                let _ = game_action_tx.send(prompt::GameAction::IgnoreGame(exe));
                            }
                        }
                        tray::CMD_RESTART_ADMIN => {
                            tray::request_admin_restart();
                        }
                        tray::CMD_IGNORE_ADMIN_GAME => {
                            if let Some(admin) = status.lock().unwrap().admin_game.clone() {
                                let _ = game_action_tx.send(prompt::GameAction::IgnoreAdminGame(admin.ignore_key));
                            }
                        }
                        tray::CMD_TOGGLE_RECORDING => {
                            let config = cfg_shared.lock().unwrap().clone();
                            ipc_shared.screen.lock().unwrap().toggle(&config);
                        }
                        tray::CMD_OPEN_UI => {
                            let dir = cfg_shared.lock().unwrap().clips_dir.clone();
                            tray::launch_ui_or_folder(&dir);
                        }
                        tray::CMD_OPEN_FOLDER => {
                            let dir = cfg_shared.lock().unwrap().clips_dir.clone();
                            tray::open_folder(&dir);
                        }
                        tray::CMD_QUIT => {
                            tray::close_ui();
                            stop.store(true, Ordering::Relaxed);
                            let _ = DestroyWindow(hwnd);
                        }
                        _ => {}
                    }
                }
                WM_UPDATE_TRAY => {
                    let (tip, badge) = {
                        let st = status.lock().unwrap();
                        (format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st))
                    };
                    tray_icon.set_state(&tip, badge);
                }
                WM_SAVE_OUTCOME => {
                    let outcomes: Vec<_> =
                        save_outcomes.lock().unwrap().drain(..).collect();
                    {
                        static FIRST_OUTCOME: std::sync::atomic::AtomicBool =
                            std::sync::atomic::AtomicBool::new(true);
                        if FIRST_OUTCOME.swap(false, std::sync::atomic::Ordering::SeqCst) {
                            eprintln!("ClipaAe boot: first save outcome handled");
                        }
                    }
                    let (notify, clip_sound, language, overlay_cfg) = {
                        let cfg = cfg_shared.lock().unwrap();
                        (
                            cfg.notify_on_clip_saved,
                            cfg.clip_sound,
                            cfg.language,
                            (
                                cfg.overlay_enabled,
                                cfg.overlay_position,
                                cfg.overlay_duration_secs,
                                cfg.overlay_show_thumbnail,
                                cfg.accent_color.clone(),
                            ),
                        )
                    };
                    let (overlay_enabled, overlay_position, overlay_duration_secs, overlay_show_thumbnail, accent_color) = overlay_cfg;
                    for outcome in &outcomes {
                        // The admin-game prompt panel is this outcome's
                        // overlay and it carries its own buttons: only
                        // the balloon (click opens the UI banner), no
                        // generic overlay and no sound.
                        let is_admin_game = matches!(outcome, notify::SaveOutcome::AdminGame { .. });
                        // Immediate press feedback: the clip sound now,
                        // the overlay says saving, and no tray balloon
                        // yet, so the final outcome keeps the one
                        // balloon and does not ding a second time. A
                        // later failure still gets its balloon, overlay
                        // and failure sound, so the early feedback
                        // never becomes a false promise.
                        let is_pending = outcome.is_pending();
                        // A final clip outcome retires its delayed
                        // "saving" overlay: unshown when the save was
                        // fast, replaced by this notice when slow.
                        if matches!(
                            outcome,
                            notify::SaveOutcome::ClipSaved { .. }
                                | notify::SaveOutcome::ClipFailed(_)
                                | notify::SaveOutcome::PublishBlocked { .. }
                        ) {
                            saving_overlays.retire_oldest();
                            if saving_overlays.next_due().is_none() {
                                let _ = KillTimer(Some(hwnd), SAVING_OVERLAY_TIMER);
                            }
                        }
                        let opens_ui = is_admin_game
                            || matches!(outcome, notify::SaveOutcome::PublishBlocked { .. });
                        let mut tray_ok = true;
                        if notify && !is_pending {
                            let (title, body) = notify::notification_text(outcome, language);
                            tray_ok = if opens_ui {
                                tray_icon.show_notification_open_ui(&title, &body)
                            } else {
                                tray_icon.show_notification(&title, &body)
                            };
                        }
                        if notify && !is_admin_game {
                            // Success already sounded at press time;
                            // only failures and the other notices
                            // sound here.
                            let already_sounded = matches!(outcome, notify::SaveOutcome::ClipSaved { .. });
                            if !already_sounded {
                                sound::play_save_sound(outcome.is_success() || is_pending, clip_sound);
                            }
                        }
                        let mut overlay_ok = true;
                        if overlay_enabled && !is_admin_game {
                            let (title, body) = notify::overlay_text(outcome, language);
                            let clip_path = match outcome {
                                notify::SaveOutcome::ClipSaved { path, .. }
                                | notify::SaveOutcome::RecordingSaved(path) => Some(path.clone()),
                                _ => None,
                            };
                            let request = overlay::OverlayRequest {
                                title,
                                body,
                                success: outcome.is_success(),
                                pending: is_pending,
                                clip_path,
                                position: overlay_position,
                                duration_secs: overlay_duration_secs,
                                show_thumbnail: overlay_show_thumbnail,
                                accent_color: accent_color.clone(),
                            };
                            if is_pending {
                                // Hold the "saving" panel back: the
                                // sound already confirmed the press,
                                // and a fast save should only ever
                                // show the final notice.
                                saving_overlays.push(request.clone(), std::time::Instant::now());
                                SetTimer(
                                    Some(hwnd),
                                    SAVING_OVERLAY_TIMER,
                                    SAVING_OVERLAY_DELAY.as_millis() as u32,
                                    None,
                                );
                                overlay_ok = true;
                            } else {
                                overlay_ok = overlay::show(request.clone());
                            }
                            if !overlay_ok {
                                eprintln!("ClipaAe: overlay notice failed for {outcome:?}; retrying once in 300 ms");
                                std::thread::spawn(move || {
                                    std::thread::sleep(std::time::Duration::from_millis(300));
                                    if !overlay::show(request) {
                                        eprintln!("ClipaAe: overlay notice failed after retry");
                                    }
                                });
                            }
                        }
                        // A failed channel is never silent: the tray retries
                        // its balloon itself, the overlay retries above, and
                        // whichever channel the user left enabled covers the
                        // visual meanwhile.
                        if notify && !tray_ok && tray_icon.is_visible() {
                            eprintln!(
                                "ClipaAe: tray balloon failed for {outcome:?}; {}",
                                if overlay_enabled && overlay_ok {
                                    "overlay notice covers the visual"
                                } else {
                                    "no visual fallback available"
                                }
                            );
                        }
                        if overlay_enabled && !overlay_ok && notify && tray_ok {
                            eprintln!("ClipaAe: overlay notice failed for {outcome:?}; tray balloon covers the visual");
                        }
                    }
                    let (tip, badge) = {
                        let st = status.lock().unwrap();
                        (format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st))
                    };
                    tray_icon.set_state(&tip, badge);
                }
                ipc::WM_IPC_SET_TRAY => {
                    let (tip, badge) = {
                        let st = status.lock().unwrap();
                        (format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st))
                    };
                    tray_icon.set_visible(msg.wParam.0 != 0, &tip, badge);
                }
                ipc::WM_IPC_SAVE => {
                    if clipper_enabled { request_save(&save, &status, &save_notifier, &cfg_shared, &game_action_tx, &recording_notice_gate, &admin_notice_gate); }
                }
                ipc::WM_IPC_SET_CLIPPER => {
                    let Some(ack) = ipc::take_window_reply(&ipc_shared.control_ack, msg.lParam) else { continue };
                    let enabled = msg.wParam.0 != 0;
                    if enabled != clipper_enabled {
                        let error = if enabled {
                            let config = cfg_shared.lock().unwrap();
                            hotkey_failures.forget(&hotkey_cache_key("Save Clip", &config.hotkey));
                            match try_register_hotkey(&manager, "Save Clip", &config.hotkey, &mut hotkey_failures) {
                                Ok(hotkey) => { current_hotkey = Some(hotkey); None }
                                Err(error) => Some(error),
                            }
                        } else {
                            if let Some(hotkey) = current_hotkey.take() { let _ = manager.unregister(hotkey); }
                            save.store(false, Ordering::Relaxed);
                            None
                        };
                        clipper_enabled = enabled;
                        *hotkey_error.lock().unwrap() = error.clone();
                        {
                            let mut st = status.lock().unwrap();
                            st.clipper_enabled = Some(enabled);
                            st.error = error;
                        }
                        reload.store(true, Ordering::Relaxed);
                        on_status_change();
                    }
                    let _ = ack.send(Ok(()));
                }
                ipc::WM_IPC_RELOAD => {
                    let Some(ack) = ipc::take_window_reply(&ipc_shared.control_ack, msg.lParam) else { continue };
                    let mut new_cfg = Config::load();
                    apply_cli_overrides(&mut new_cfg, &args);
                    // An explicit save is the user asking again: forget cached
                    // registration failures so a freed combination works.
                    hotkey_failures.forget(&hotkey_cache_key("Save Clip", &new_cfg.hotkey));
                    hotkey_failures.forget(&hotkey_cache_key("Start / Stop Recording", &new_cfg.recording_hotkey));
                    let changing_source = cfg_shared.lock().unwrap().mode != new_cfg.mode;
                    let recording = status.lock().unwrap().screen_recording.state != ScreenRecordingState::Idle;
                    let hotkey = if changing_source && recording {
                        Err("Stop the recording before changing its source".into())
                    } else {
                        parse_hotkey(&new_cfg.hotkey)
                    };
                    let mut new_recording_hotkey = None;
                    let hotkey = hotkey.and_then(|clip_key| {
                        new_cfg.validate_recording_shortcut()?;
                        let key = parse_hotkey(&new_cfg.recording_hotkey)?;
                        if !recording_hotkey.is_some_and(|current| current.id() == key.id()) {
                            new_recording_hotkey = Some(try_register_hotkey(&manager, "Start / Stop Recording", &new_cfg.recording_hotkey, &mut hotkey_failures)?);
                        }
                        Ok(clip_key)
                    });
                    let res = match hotkey {
                        Ok(_) if !clipper_enabled => Ok(()),
                        Ok(new_hk) if current_hotkey.is_some_and(|cur| cur.id() == new_hk.id()) => Ok(()),
                        Ok(_) => {
                            if let Some(prev) = current_hotkey {
                                let _ = manager.unregister(prev);
                            }
                            match try_register_hotkey(&manager, "Save Clip", &new_cfg.hotkey, &mut hotkey_failures) {
                                Ok(new_hk) => {
                                    current_hotkey = Some(new_hk);
                                    *hotkey_error.lock().unwrap() = None;
                                    Ok(())
                                }
                                Err(e) => {
                                    if let Some(prev) = current_hotkey {
                                        if manager.register(prev).is_err() {
                                            current_hotkey = None;
                                            *hotkey_error.lock().unwrap() = Some(e.clone());
                                        }
                                    } else {
                                        *hotkey_error.lock().unwrap() = Some(e.clone());
                                    }
                                    Err(e)
                                }
                            }
                        }
                        Err(e) => Err(e),
                    };
                    if res.is_ok() {
                        if let Some(key) = new_recording_hotkey {
                            if let Some(previous) = recording_hotkey.replace(key) { let _ = manager.unregister(previous); }
                        }
                        let should_reload = {
                            let mut cfg_guard = cfg_shared.lock().unwrap();
                            let changed = replay_config_changed(&cfg_guard, &new_cfg);
                            *cfg_guard = new_cfg.clone();
                            changed
                        };
                        let storage_problem = storage_problem_for(&new_cfg);
                        {
                            let mut st = status.lock().unwrap();
                            st.mode = new_cfg.mode;
                            st.fps = new_cfg.fps;
                            st.height = new_cfg.height;
                            st.buffer_secs = new_cfg.buffer_secs;
                            st.hotkey = new_cfg.hotkey;
                            st.error = None;
                            st.config_problem = encore_common::config_load_problem();
                            st.storage_problem = storage_problem;
                            st.screen_recording.shortcut_error = None;
                        }
                        if should_reload {
                            reload.store(true, Ordering::Relaxed);
                        }
                        let (tip, badge) = {
                            let st = status.lock().unwrap();
                            (format_status_text(&st, cfg_shared.lock().unwrap().language).0, badge_for_status(&st))
                        };
                        tray_icon.set_state(&tip, badge);
                    } else if let Some(key) = new_recording_hotkey { let _ = manager.unregister(key); }
                    let _ = ack.send(res);
                }
                ipc::WM_IPC_QUIT => {
                    stop.store(true, Ordering::Relaxed);
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }

            while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
                if ev.state != HotKeyState::Pressed { continue; }
                if recording_hotkey.is_some_and(|hk| ev.id == hk.id()) {
                    let config = cfg_shared.lock().unwrap().clone();
                    ipc_shared.screen.lock().unwrap().toggle(&config);
                } else if current_hotkey.is_some_and(|hk| ev.id == hk.id()) {
                    println!("Saving clip...");
                    request_save(&save, &status, &save_notifier, &cfg_shared, &game_action_tx, &recording_notice_gate, &admin_notice_gate);
                }
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    ipc_shared.screen.lock().unwrap().shutdown();
    // CaptureControl drains accepted replay saves. Keep the process alive until it does.
    if supervisor.join().is_err() {
        eprintln!("Capture supervisor stopped unexpectedly during shutdown");
    }
    // Saves drenados: a telemetria faz a tentativa final de envio
    // com a contagem fechada e encerra a thread.
    telemetry.finish();
}

#[cfg(test)]
mod reload_tests {
    use super::*;

    #[test]
    fn reload_ignores_recording_only_and_hotkey_changes() {
        let old = Config::default();
        let mut only_recording = old.clone();
        only_recording.recording.fps = Some(30);
        only_recording.recording_hotkey = "Ctrl+Alt+F9".into();
        only_recording.hotkey = "Ctrl+Shift+S".into();
        only_recording.start_with_windows = !old.start_with_windows;
        assert!(!replay_config_changed(&old, &only_recording));

        let mut clip_fps_changed = old.clone();
        clip_fps_changed.fps = 120;
        assert!(replay_config_changed(&old, &clip_fps_changed));

        // Elevation preferences alone never restart capture.
        let mut admin_changed = old.clone();
        admin_changed.open_as_administrator = true;
        admin_changed.ignored_admin_games.push("fortniteclient-win64-shipping.exe".into());
        assert!(!replay_config_changed(&old, &admin_changed));

        // O toggle da telemetria (e o install_id da migracao) tambem
        // nunca reinicia a captura.
        let mut telemetry_changed = old.clone();
        telemetry_changed.telemetry_enabled = false;
        telemetry_changed.install_id = "123e4567-e89b-42d3-a456-426614174000".into();
        assert!(!replay_config_changed(&old, &telemetry_changed));
    }

    #[test]
    fn self_elevate_only_when_opted_in_and_not_declined() {
        assert!(should_self_elevate(true, false, false, false));
        assert!(!should_self_elevate(false, false, false, false), "opt-in required");
        assert!(!should_self_elevate(true, true, false, false), "already elevated");
        assert!(!should_self_elevate(true, false, true, false), "this is the relaunch");
        assert!(!should_self_elevate(true, false, false, true), "UAC declined at UI open");
    }

    #[test]
    fn save_request_saves_while_recording_and_announces_without_a_game() {
        use std::time::Duration;
        assert_eq!(decide_save_request(RecorderState::Recording, None), SaveRequest::Save);
        assert_eq!(
            decide_save_request(RecorderState::Saving, Some(Duration::ZERO)),
            SaveRequest::Save
        );
        assert_eq!(decide_save_request(RecorderState::Idle, None), SaveRequest::NotifyNoGame);
        assert_eq!(
            decide_save_request(RecorderState::Idle, Some(Duration::from_secs(10))),
            SaveRequest::NotifyNoGame
        );
        assert_eq!(
            decide_save_request(RecorderState::Idle, Some(Duration::from_secs(1))),
            SaveRequest::Throttled
        );
    }
}
