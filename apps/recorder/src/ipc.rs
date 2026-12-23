//! Local named-pipe IPC server allowing `encore-ui` to query status, trigger clips, or reload config.
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use crate::audio;
use crate::screen_recording::ScreenRecorder;

use encore_common::ipc::{IpcRequest, IpcResponse, RecorderStatus, PIPE_NAME};
use encore_common::Config;
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::HSTRING;

pub const WM_IPC_SAVE: u32 = WM_APP + 10;
pub const WM_IPC_RELOAD: u32 = WM_APP + 11;
pub const WM_IPC_QUIT: u32 = WM_APP + 12;
pub const WM_IPC_SET_TRAY: u32 = WM_APP + 13;
pub const WM_IPC_SET_CLIPPER: u32 = WM_APP + 14;

/// Acknowledgement from the message loop that owns the global hotkey.
type ControlReply = SyncSender<Result<(), String>>;
pub type ControlAck = Mutex<Option<(isize, ControlReply)>>;

pub struct IpcShared {
    pub perf: Arc<crate::perf::PerfShared>,
    pub status: Arc<Mutex<RecorderStatus>>,
    pub control_ack: ControlAck,
    pub config: Arc<Mutex<Config>>,
    pub screen: Mutex<ScreenRecorder>,
    /// Decisions about undetected games, applied by the supervisor.
    pub game_actions: mpsc::Sender<crate::prompt::GameAction>,
}

/// Lock without dying on poison: if another thread panicked while
/// holding one of these mutexes, the IPC server must keep answering
/// (with the recovered state) instead of panicking in cascade and
/// leaving a live recorder with a dead pipe.
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn window_control(hwnd: isize, message: u32, parameter: usize, ack: &ControlAck) -> IpcResponse {
    if hwnd == 0 { return IpcResponse::Ok; }
    static NEXT_REQUEST: AtomicIsize = AtomicIsize::new(1);
    let request = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = mpsc::sync_channel(1);
    *lock(ack) = Some((request, tx));
    let posted = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), message, WPARAM(parameter), LPARAM(request)) };
    if let Err(error) = posted {
        lock(ack).take();
        return IpcResponse::Err(format!("Could not reach the recorder controls: {error}"));
    }
    match rx.recv_timeout(std::time::Duration::from_secs(3)) {
        Ok(Ok(())) => IpcResponse::Ok,
        Ok(Err(error)) => IpcResponse::Err(error),
        Err(_) => {
            take_window_reply(ack, LPARAM(request));
            IpcResponse::Err("Recorder control timed out".into())
        }
    }
}

pub fn take_window_reply(ack: &ControlAck, request: LPARAM) -> Option<ControlReply> {
    let mut ack = lock(ack);
    if ack.as_ref().is_some_and(|(id, _)| *id == request.0) {
        ack.take().map(|(_, reply)| reply)
    } else {
        None
    }
}

fn serve_pipe(pipe_name: &str, hwnd_raw: isize, shared: &IpcShared, stop: &AtomicBool) {
    let hname = HSTRING::from(pipe_name);
    while !stop.load(Ordering::Relaxed) {
        let handle: HANDLE = unsafe {
            CreateNamedPipeW(
                &hname,
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                4,
                4096,
                4096,
                0,
                None,
            )
        };
        if handle == INVALID_HANDLE_VALUE || handle.is_invalid() {
            thread::sleep(std::time::Duration::from_millis(100));
            continue;
        }
        // Keep the same instance alive across clients. After DisconnectNamedPipe,
        // Windows can already allow a new client to connect, before the next
        // ConnectNamedPipe call. Dropping/recreating the handle in that interval
        // disconnects that new client after its open succeeded (ERROR_PIPE_NOT_CONNECTED).
        // SAFETY: this File exclusively owns the server handle until shutdown.
        let mut server = unsafe { File::from_raw_handle(handle.0) };
        while !stop.load(Ordering::Relaxed) {
            let connected = unsafe {
                match ConnectNamedPipe(handle, None) {
                    Ok(()) => true,
                    Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
                }
            };
            if !connected || stop.load(Ordering::Relaxed) {
                unsafe {
                    let _ = DisconnectNamedPipe(handle);
                }
                thread::sleep(std::time::Duration::from_millis(15));
                continue;
            }

            let mut reader = BufReader::new(&mut server);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
                // One panicking request must not kill the pipe: answer
                // with an error and keep serving. Without this, a single
                // panic leaves a live recorder whose IPC is dead, and
                // the UI can only report a misleading offline state.
                let resp = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match serde_json::from_str::<IpcRequest>(line.trim()) {
                    Ok(IpcRequest::GetStatus) => {
                        let mut snapshot = lock(&shared.screen).status_snapshot();
                        snapshot.perf = shared.perf.snapshot();
                        IpcResponse::Status(snapshot)
                    }
                    Ok(IpcRequest::ListAudioDevices) => IpcResponse::AudioDevices(audio::list_devices()),
                    Ok(IpcRequest::SaveClip) => {
                        let enabled = lock(&shared.status).clipper_enabled.unwrap_or(true);
                        if !enabled {
                            IpcResponse::Err("Start the clipper before saving a replay".into())
                        } else {
                            if hwnd_raw != 0 {
                                unsafe {
                                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_IPC_SAVE, WPARAM(0), LPARAM(0));
                                }
                            }
                            IpcResponse::Ok
                        }
                    }
                    Ok(IpcRequest::StartScreenRecording) => {
                        let config = lock(&shared.config).clone();
                        let mut screen = lock(&shared.screen);
                        if stop.load(Ordering::Relaxed) {
                            IpcResponse::Err("ClipaAe is shutting down".into())
                        } else {
                            match screen.start(&config) {
                                Ok(()) => IpcResponse::Ok,
                                Err(error) => IpcResponse::Err(error),
                            }
                        }
                    }
                    Ok(IpcRequest::StopScreenRecording) => {
                        lock(&shared.screen).stop();
                        IpcResponse::Ok
                    }
                    Ok(IpcRequest::PauseScreenRecording(paused)) => match lock(&shared.screen).pause(paused) {
                        Ok(()) => IpcResponse::Ok,
                        Err(error) => IpcResponse::Err(error),
                    },
                    Ok(IpcRequest::ReloadConfig) => window_control(hwnd_raw, WM_IPC_RELOAD, 0, &shared.control_ack),
                    Ok(IpcRequest::SetClipperEnabled(enabled)) =>
                        window_control(hwnd_raw, WM_IPC_SET_CLIPPER, usize::from(enabled), &shared.control_ack),
                    Ok(IpcRequest::PreviewClipSound(sound)) => {
                        crate::sound::play_clip_sound(sound);
                        IpcResponse::Ok
                    }
                    Ok(IpcRequest::AddGame(exe)) => {
                        if encore_common::processes::valid_executable(&exe) {
                            let _ = shared.game_actions.send(crate::prompt::GameAction::AddGame(exe));
                            IpcResponse::Ok
                        } else {
                            IpcResponse::Err("Enter an executable filename such as Game.exe".into())
                        }
                    }
                    Ok(IpcRequest::IgnoreGame(exe)) => {
                        if encore_common::processes::valid_executable(&exe) {
                            let _ = shared.game_actions.send(crate::prompt::GameAction::IgnoreGame(exe));
                            IpcResponse::Ok
                        } else {
                            IpcResponse::Err("Enter an executable filename such as Game.exe".into())
                        }
                    }
                    Ok(IpcRequest::IgnoreAdminGame(key)) => {
                        let key = key.trim().to_string();
                        if !key.is_empty()
                            && key.chars().count() <= 256
                            && !key.chars().any(|c| c.is_control())
                        {
                            let _ = shared.game_actions.send(crate::prompt::GameAction::IgnoreAdminGame(key));
                            IpcResponse::Ok
                        } else {
                            IpcResponse::Err("Enter an admin-game ignore key".into())
                        }
                    }
                    Ok(IpcRequest::UseScreenCapture) => {
                        let _ = shared.game_actions.send(crate::prompt::GameAction::UseScreenCapture);
                        IpcResponse::Ok
                    }
                    Ok(IpcRequest::PreviewOverlay) => {
                        let cfg = lock(&shared.config).clone();
                        let newest_clip = std::fs::read_dir(&cfg.clips_dir).ok().and_then(|entries| {
                            entries
                                .flatten()
                                .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4")))
                                .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())
                                .map(|e| e.path())
                        });
                        let (title, body) = crate::notify::overlay_text(
                            &crate::notify::SaveOutcome::ClipSaved {
                                path: newest_clip.clone().unwrap_or_else(|| std::path::PathBuf::from("ClipaAe_exemplo.mp4")),
                                game: None,
                                oversize: None,
                            },
                            cfg.language,
                        );
                        crate::overlay::show(crate::overlay::OverlayRequest {
                            title,
                            body,
                            success: true,
                            pending: false,
                            clip_path: newest_clip,
                            position: cfg.overlay_position,
                            duration_secs: cfg.overlay_duration_secs,
                            show_thumbnail: cfg.overlay_show_thumbnail,
                            accent_color: cfg.accent_color.clone(),
                        });
                        IpcResponse::Ok
                    }
                    Ok(IpcRequest::GetDetectionDiagnostic) => {
                        let cfg = lock(&shared.config).clone();
                        let status = lock(&shared.screen).status_snapshot();
                        match crate::target::detection_diagnostic(&cfg, &status) {
                            Ok(text) => IpcResponse::DetectionDiagnostic(text),
                            Err(error) => IpcResponse::Err(error),
                        }
                    }
                    Ok(IpcRequest::SetTrayVisible(visible)) => {
                        if hwnd_raw != 0 {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(HWND(hwnd_raw as *mut _)),
                                    WM_IPC_SET_TRAY,
                                    WPARAM(usize::from(visible)),
                                    LPARAM(0),
                                );
                            }
                        }
                        IpcResponse::Ok
                    }
                    Ok(IpcRequest::Shutdown) => {
                        if hwnd_raw != 0 {
                            unsafe {
                                let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_IPC_QUIT, WPARAM(0), LPARAM(0));
                            }
                        }
                        IpcResponse::Ok
                    }
                    Err(e) => IpcResponse::Err(format!("invalid ipc request: {e}")),
                }))
                .unwrap_or_else(|_| {
                    eprintln!("ClipaAe IPC: request handler panicked; answering with an error and continuing");
                    IpcResponse::Err("Recorder internal error; try again".into())
                });
                let mut out = serde_json::to_string(&resp).unwrap_or_else(|_| "{\"Err\":\"encode\"}".into());
                out.push('\n');
                let file_mut = reader.get_mut();
                let _ = file_mut.write_all(out.as_bytes());
                let _ = file_mut.flush();
                unsafe {
                    let _ = FlushFileBuffers(handle);
                }
            }
            // Also disconnect empty/invalid requests, so one departed client cannot
            // prevent the persistent instance from accepting the next connection.
            unsafe { let _ = DisconnectNamedPipe(handle); }
        }
    }
}

/// Start the IPC named-pipe server on a background thread.
pub fn start(hwnd: HWND, shared: Arc<IpcShared>, stop: Arc<AtomicBool>) {
    let hwnd_raw = hwnd.0 as isize;
    thread::spawn(move || serve_pipe(PIPE_NAME, hwnd_raw, &shared, &stop));
}

#[cfg(test)]
mod tests {
    use super::*;
    use encore_common::CaptureMode;
    use encore_common::ipc::RecorderState;
    use std::fs::OpenOptions;

    #[test]
    fn named_pipe_serves_consecutive_requests_without_disconnecting_new_clients() {
        let pipe = format!(r"\\.\pipe\EncoreTestPipe_{}", std::process::id());
        let status = Arc::new(Mutex::new(RecorderStatus {
                state: RecorderState::Idle,
                target: None,
                mode: CaptureMode::GameDetection,
                fps: 60,
                height: 1080,
                buffer_secs: 60,
                hotkey: "Ctrl+Alt+K".into(),
                last_clip: None,
                error: None,
                audio_warnings: Default::default(),
                clipper_enabled: None,
                screen_recording: Default::default(),
            perf: None,
            undetected_game: None,
            elevated: false,
            admin_game: None,
            publish_blocked: None,
            config_problem: None,
            storage_problem: None,
            last_capture_error: None,
            detection: None,
            audio_routing: None,
        }));
        let screen = crate::screen_recording::ScreenSession::new(status.clone(), Arc::new(|| {}), crate::notify::noop_notifier());
        let shared = Arc::new(IpcShared {
            perf: Arc::new(crate::perf::PerfShared::new()),
            status,
            control_ack: Mutex::new(None),
            config: Arc::new(Mutex::new(Config::default())),
            screen: Mutex::new(ScreenRecorder::new(screen)),
            game_actions: mpsc::channel().0,
        });
        let stop = Arc::new(AtomicBool::new(false));
        let p_srv = pipe.clone();
        let sh_srv = shared.clone();
        let st_srv = stop.clone();
        let h = thread::spawn(move || serve_pipe(&p_srv, 0, &sh_srv, &st_srv));

        thread::sleep(std::time::Duration::from_millis(80));
        for _ in 0..1000 {
            let resp = encore_common::ipc::send_to_pipe(&pipe, &IpcRequest::GetStatus).expect("pipe request");
            match resp {
                IpcResponse::Status(s) => {
                    assert_eq!(s.state, RecorderState::Idle);
                    assert_eq!(s.hotkey, "Ctrl+Alt+K");
                }
                _ => panic!("expected status"),
            }
        }
        stop.store(true, Ordering::Relaxed);
        // Wake blocked ConnectNamedPipe cleanly (retry briefly if server is between iterations).
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !h.is_finished() && std::time::Instant::now() < deadline {
            let _ = OpenOptions::new().read(true).write(true).open(&pipe);
            thread::sleep(std::time::Duration::from_millis(15));
        }
        let _ = h.join();
    }
}
