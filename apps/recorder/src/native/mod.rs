//! Native recorder supervisor. Its lifetime and bounded save worker are independent of the UI.
mod ffi;

use encore_common::ipc::{
    self, IpcRequest, IpcResponse, NativeCommand, RecorderState, RecorderStatus,
};
use encore_common::platform::CommandExt;
use encore_common::{pretty_game_name, Config};
use encore_encode::{RingBuffer, Snapshot};
use serde_json::{json, Value};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const REPLAY_BUDGET: usize = 512 * 1024 * 1024;
static TERMINATE: AtomicI32 = AtomicI32::new(0);

extern "C" fn terminate(signal: libc::c_int) { TERMINATE.store(signal, Ordering::Release); }

struct Control {
    request: IpcRequest,
    reply: SyncSender<IpcResponse>,
    deadline: Instant,
}

struct SaveJob {
    packets: Snapshot,
    formats: Vec<ffi::Format>,
    path: PathBuf,
    game: String,
}

struct Saves {
    sender: Option<SyncSender<SaveJob>>,
    pending: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Saves {
    fn new(api: Arc<ffi::Api>, status: Arc<Mutex<RecorderStatus>>) -> Self {
        let (sender, receiver) = mpsc::sync_channel::<SaveJob>(1);
        let pending = Arc::new(AtomicUsize::new(0));
        let worker_pending = pending.clone();
        let worker = thread::spawn(move || {
            while let Ok(job) = receiver.recv() {
                let destination = job.path.clone();
                let result = save_clip(&api, job);
                worker_pending.fetch_sub(1, Ordering::AcqRel);
                let mut status = status.lock().unwrap();
                match result {
                    Ok(()) => {
                        status.last_clip = Some(destination.to_string_lossy().into_owned());
                        status.error = None;
                    }
                    Err(error) => {
                        eprintln!("Native replay save failed: {error}");
                        status.error = Some(error);
                    }
                }
            }
        });
        Self {
            sender: Some(sender),
            pending,
            thread: Some(worker),
        }
    }

    fn submit(
        &self,
        engine: &ffi::Engine,
        replay: &Mutex<RingBuffer>,
        config: &Config,
        target: &str,
    ) -> Result<(), String> {
        let formats = engine.formats()?;
        let packets = replay
            .lock()
            .map_err(|_| "Replay buffer unavailable")?
            .snapshot(Duration::from_secs(config.buffer_secs as u64))
            .ok_or("Replay is warming up or waiting for a keyframe after memory pressure")?;
        let game = pretty_game_name(target);
        let stem: String = game
            .chars()
            .map(|character| {
                if character.is_alphanumeric() || matches!(character, '-' | '_' | '.') {
                    character
                } else {
                    '_'
                }
            })
            .take(80)
            .collect();
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos();
        let path = config.clips_dir.join(format!("ClipaAe_{stem}_{time}.mp4"));
        self.pending.fetch_add(1, Ordering::AcqRel);
        if self
            .sender
            .as_ref()
            .unwrap()
            .try_send(SaveJob {
                packets,
                formats,
                path,
                game,
            })
            .is_err()
        {
            self.pending.fetch_sub(1, Ordering::AcqRel);
            return Err("Replay save queue is busy; wait for the current clips to finish".into());
        }
        Ok(())
    }
}

impl Drop for Saves {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.thread.take() {
            let _ = worker.join();
        }
    }
}

fn save_clip(api: &ffi::Api, job: SaveJob) -> Result<(), String> {
    let parent = job.path.parent().ok_or("Invalid clip path")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let filename = job
        .path
        .file_name()
        .ok_or("Invalid clip filename")?
        .to_string_lossy();
    let raw = parent.join(format!(".tmp_{filename}_raw.mp4"));
    let ready = parent.join(format!(".tmp_{filename}_ready.mp4"));
    let muxed = api.mux(&raw, &job.game, &job.formats, &job.packets);
    let destination = job.path.clone();
    drop(job); // Release old packets before the disk-only faststart pass.
    let result = muxed.and_then(|()| {
        let output = Command::new(encore_common::ffmpeg_path())
            .background()
            .args(["-y", "-v", "error", "-i"])
            .arg(&raw)
            .args(["-map", "0", "-c", "copy", "-movflags", "+faststart"])
            .arg(&ready)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("Could not start FFmpeg: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "Clip finalization failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        std::fs::rename(&ready, &destination).map_err(|e| e.to_string())
    });
    let _ = std::fs::remove_file(raw);
    if result.is_err() {
        let _ = std::fs::remove_file(ready);
    }
    result
}

fn configuration(config: &Config) -> Result<Value, String> {
    let mut value = serde_json::to_value(config).map_err(|e| e.to_string())?;
    value
        .as_object_mut()
        .ok_or("Invalid recorder configuration")?
        .remove("games");
    value["state_dir"] = json!(Config::dir());
    value["game_targets"] = json!(config
        .games
        .iter()
        .map(|value| json!({"value": value}))
        .collect::<Vec<_>>());
    Ok(json!({"action":"configure", "config":value}))
}

fn serve(
    server: Arc<ipc::LocalServer>,
    status: Arc<Mutex<RecorderStatus>>,
    sender: SyncSender<Control>,
    stop: Arc<AtomicBool>,
) {
    while !stop.load(Ordering::Acquire) {
        let mut stream = match server.accept() {
            Ok(Some(stream)) => stream,
            Ok(None) => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) => {
                eprintln!("Recorder IPC: {error}");
                break;
            }
        };
        let response = match ipc::read_message(&mut stream)
            .and_then(|line| serde_json::from_str::<IpcRequest>(&line).map_err(|e| e.to_string()))
        {
            Ok(IpcRequest::GetStatus) => IpcResponse::Status(status.lock().unwrap().clone()),
            Ok(request) => {
                let (reply, receiver) = mpsc::sync_channel(1);
                let deadline = Instant::now() + Duration::from_secs(2);
                match sender.try_send(Control {
                    request,
                    reply,
                    deadline,
                }) {
                    Ok(()) => receiver
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap_or_else(|_| IpcResponse::Err("Recorder command timed out".into())),
                    Err(_) => IpcResponse::Err("Recorder is busy; try again".into()),
                }
            }
            Err(error) => IpcResponse::Err(error),
        };
        if let Ok(json) = serde_json::to_string(&response) {
            let _ = writeln!(stream, "{json}");
        }
    }
}

fn native_data(engine: &mut ffi::Engine, command: NativeCommand) -> Result<IpcResponse, String> {
    if let NativeCommand::SetAutostart(enabled) = command {
        return Ok(IpcResponse::NativeData(engine.request(&json!({"action":"background", "autostart":enabled}))?));
    }
    if let NativeCommand::RequestPermission(kind) = command {
        return Ok(IpcResponse::NativeData(engine.request(&json!({"action":"request_permission", "kind":kind}))?));
    }
    let action = match command {
        NativeCommand::ListCaptureApplications => "applications",
        NativeCommand::ListAudioApplications => "audio_applications",
        NativeCommand::SelectCaptureSource => "select_source",
        NativeCommand::GetDiagnostics => "diagnostics",
        NativeCommand::GetAutostartPermission => "background_status",
        NativeCommand::GetPermissions => "permissions",
        NativeCommand::SetAutostart(_) | NativeCommand::RequestPermission(_) => unreachable!(),
    };
    Ok(IpcResponse::NativeData(
        engine.request(&json!({"action":action}))?,
    ))
}

fn handle_control(
    control: Control,
    engine: &mut ffi::Engine,
    replay: &Mutex<RingBuffer>,
    saves: &Saves,
    config: &mut Config,
    status: &Mutex<RecorderStatus>,
    stop: &AtomicBool,
) {
    if Instant::now() > control.deadline {
        return;
    }
    let response = (|| -> Result<IpcResponse, String> {
        match control.request {
            IpcRequest::GetStatus => Ok(IpcResponse::Status(status.lock().unwrap().clone())),
            IpcRequest::SaveClip => {
                let target = status.lock().unwrap().target.clone().unwrap_or_default();
                saves.submit(engine, replay, config, &target)?;
                Ok(IpcResponse::Ok)
            }
            IpcRequest::ReloadConfig => {
                let new_config = Config::load();
                let answer = engine.request(&configuration(&new_config)?)?;
                if let Some(error) = answer["error"].as_str().filter(|error| !error.is_empty()) {
                    let error = error.to_owned();
                    let _ = engine.request(&configuration(config)?);
                    return Err(error);
                }
                replay
                    .lock()
                    .map_err(|_| "Replay unavailable")?
                    .set_duration(Duration::from_secs(new_config.buffer_secs as u64));
                *config = new_config;
                Ok(IpcResponse::Ok)
            }
            IpcRequest::Shutdown => {
                eprintln!("ClipaAe recorder: stopping because an IPC Shutdown request was received");
                stop.store(true, Ordering::Release);
                Ok(IpcResponse::Ok)
            }
            IpcRequest::SetTrayVisible(visible) => {
                engine.request(&json!({"action":"tray", "visible": visible}))?;
                Ok(IpcResponse::Ok)
            },
            IpcRequest::ListAudioDevices => {
                let answer = engine.request(&json!({"action":"audio_devices"}))?;
                let devices =
                    serde_json::from_value(answer["devices"].clone()).map_err(|e| e.to_string())?;
                Ok(IpcResponse::AudioDevices(devices))
            }
            IpcRequest::Native(command) => native_data(engine, command),
        }
    })()
    .unwrap_or_else(IpcResponse::Err);
    let _ = control.reply.send(response);
}

fn run() -> Result<(), String> {
    let runtime = encore_common::platform::native_runtime()
        .ok_or("Native capture runtime is missing; reinstall the platform build")?;
    let name = if cfg!(target_os = "macos") {
        "libencore_capture.dylib"
    } else {
        "libencore_capture.so"
    };
    let api = ffi::Api::load(&runtime.join("lib").join(name))?;
    let mut config = Config::load();
    let replay = Arc::new(Mutex::new(RingBuffer::new(
        Duration::from_secs(config.buffer_secs as u64),
        REPLAY_BUDGET,
    )));
    let status = Arc::new(Mutex::new(RecorderStatus {
        state: RecorderState::Idle,
        target: None,
        mode: config.mode,
        fps: config.fps,
        height: config.height,
        buffer_secs: config.buffer_secs,
        hotkey: config.hotkey.clone(),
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
    let server = Arc::new(ipc::LocalServer::bind(ipc::PIPE_NAME)?);
    eprintln!("ClipaAe recorder: initializing native runtime at {}", runtime.display());
    let mut engine = ffi::Engine::open(api.clone(), &runtime, replay.clone())?;
    eprintln!("ClipaAe recorder: applying capture settings");
    let answer = engine.request(&configuration(&config)?)?;
    if let Some(error) = answer["error"].as_str().filter(|error| !error.is_empty()) {
        return Err(error.into());
    }
    if std::env::var_os("FLATPAK_ID").is_some() {
        engine.request(&json!({"action":"background", "autostart":config.start_with_windows}))?;
    }
    let saves = Saves::new(api, status.clone());
    let (sender, receiver): (SyncSender<Control>, Receiver<Control>) = mpsc::sync_channel(8);
    let stop = Arc::new(AtomicBool::new(false));
    let listener = thread::spawn({
        let status = status.clone();
        let stop = stop.clone();
        let server = server.clone();
        move || serve(server, status, sender, stop)
    });
    let mut next_status = Instant::now();
    let mut previous_engine_error = String::new();
    unsafe {
        libc::signal(libc::SIGTERM, terminate as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, terminate as *const () as libc::sighandler_t);
    }
    eprintln!("ClipaAe recorder: background service ready (pid {})", std::process::id());
    while !stop.load(Ordering::Acquire) && TERMINATE.load(Ordering::Acquire) == 0 {
        while let Ok(control) = receiver.try_recv() {
            handle_control(
                control,
                &mut engine,
                &replay,
                &saves,
                &mut config,
                &status,
                &stop,
            );
        }
        engine.tick();
        if Instant::now() >= next_status {
            next_status = Instant::now() + Duration::from_millis(100);
            match engine.request(&json!({"action":"status"})) {
                Ok(native) => {
                    if native["quit_requested"].as_bool().unwrap_or(false) {
                        eprintln!("ClipaAe recorder: stopping because Quit ClipaAe was selected in the native menu");
                        let _ = ipc::send_ui_command("quit");
                        stop.store(true, Ordering::Release);
                    }
                    if native["open_library"].as_bool().unwrap_or(false) {
                        if let Err(error) = open_library() { status.lock().unwrap().error = Some(error); }
                    }
                    if native["open_folder"].as_bool().unwrap_or(false) {
                        let _ = std::fs::create_dir_all(&config.clips_dir);
                        if let Err(error) = encore_common::platform::reveal_path(&config.clips_dir) {
                            status.lock().unwrap().error = Some(error);
                        }
                    }
                    let target = native["target"].as_str().unwrap_or_default();
                    if native["save_requested"].as_bool().unwrap_or(false) {
                        if let Err(error) = saves.submit(&engine, &replay, &config, target) {
                            status.lock().unwrap().error = Some(error);
                        }
                    }
                    let mut status = status.lock().unwrap();
                    status.state = if saves.pending.load(Ordering::Acquire) != 0 {
                        RecorderState::Saving
                    } else if native["recording"].as_bool().unwrap_or(false) {
                        RecorderState::Recording
                    } else {
                        RecorderState::Idle
                    };
                    status.target = if target.is_empty() {
                        None
                    } else {
                        Some(target.into())
                    };
                    status.mode = config.mode;
                    status.fps = config.fps;
                    status.height = config.height;
                    status.buffer_secs = config.buffer_secs;
                    status.hotkey = config.hotkey.clone();
                    let mut error = native["error"].as_str().unwrap_or_default();
                    if error.is_empty() { error = native["hotkey_warning"].as_str().unwrap_or_default(); }
                    if error.is_empty() { error = native["background_warning"].as_str().unwrap_or_default(); }
                    if error != previous_engine_error {
                        status.error = if error.is_empty() {
                            None
                        } else {
                            Some(error.into())
                        };
                        previous_engine_error = error.into();
                    }
                    for i in 0..3 {
                        let warning = native[format!("audio_warning_{i}")]
                            .as_str()
                            .unwrap_or_default();
                        status.audio_warnings[i] = if warning.is_empty() {
                            None
                        } else {
                            Some(warning.into())
                        };
                    }
                }
                Err(error) => status.lock().unwrap().error = Some(error),
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    let signal = TERMINATE.load(Ordering::Acquire);
    if signal != 0 { eprintln!("ClipaAe recorder: stopping because signal {signal} was received"); }
    stop.store(true, Ordering::Release);
    // Drain accepted exports before releasing the IPC singleton or native library.
    drop(engine);
    drop(saves);
    let _ = listener.join();
    drop(server);
    Ok(())
}

fn open_library() -> Result<(), String> {
    if ipc::send_ui_command("show").unwrap_or(false) { return Ok(()); }
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(target_os = "macos")]
    for ancestor in executable.ancestors() {
        if ancestor.extension().is_some_and(|extension| extension == "app")
            && ancestor.file_name().is_some_and(|name| name != "ClipaAe Recorder.app") {
            Command::new("open").arg("-a").arg(ancestor).spawn().map_err(|e| e.to_string())?;
            return Ok(());
        }
    }
    for ancestor in executable.ancestors().skip(1) {
        for relative in ["clipaae-ui", "bin/clipaae-ui"] {
            let candidate = ancestor.join(relative);
            if candidate.is_file() {
                Command::new(candidate).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
                    .spawn().map_err(|e| e.to_string())?;
                return Ok(());
            }
        }
    }
    Err("ClipaAe library executable is missing; reinstall the application".into())
}

pub fn main() {
    let arguments: Vec<_> = std::env::args().collect();
    let result = if arguments.get(1).map(String::as_str) == Some("--idle-self-test") {
        match arguments.get(2) {
            Some(directory) => idle_self_test(PathBuf::from(directory)),
            None => Err("Usage: clipaae-recorder --idle-self-test OUTPUT_DIRECTORY".into()),
        }
    } else if arguments.get(1).map(String::as_str) == Some("--autostart") {
        match arguments.get(2).map(String::as_str) {
            Some("yes") => background_permission(true),
            Some("no") => background_permission(false),
            _ => Err("Usage: clipaae-recorder --autostart yes|no".into()),
        }
    } else if arguments.get(1).map(String::as_str) == Some("--save") {
        match ipc::send_request(&IpcRequest::SaveClip) {
            Ok(IpcResponse::Ok) => Ok(()),
            Ok(IpcResponse::Err(error)) | Err(error) => Err(error),
            _ => Err("Unexpected recorder response".into()),
        }
    } else if arguments.get(1).map(String::as_str) == Some("--query") {
        match arguments.get(2).map(String::as_str) {
            Some(action @ ("applications" | "audio_applications" | "audio_devices" | "diagnostics")) => query(action),
            _ => Err("Usage: clipaae-recorder --query applications|audio_applications|audio_devices|diagnostics".into()),
        }
    } else if matches!(arguments.get(1).map(String::as_str), Some("--self-test" | "--capture-self-test")) {
        match arguments.get(2) {
            Some(directory) => self_test(PathBuf::from(directory), arguments[1] == "--capture-self-test"),
            None => Err("Usage: clipaae-recorder --self-test OUTPUT_DIRECTORY".into()),
        }
    } else {
        run()
    };
    if let Err(error) = result {
        eprintln!("ClipaAe recorder: {error}");
        std::process::exit(1);
    }
}

fn query(action: &str) -> Result<(), String> {
    let runtime = encore_common::platform::native_runtime().ok_or("Native capture runtime missing")?;
    let name = if cfg!(target_os = "macos") { "libencore_capture.dylib" } else { "libencore_capture.so" };
    let api = ffi::Api::load(&runtime.join("lib").join(name))?;
    let replay = Arc::new(Mutex::new(RingBuffer::new(Duration::from_secs(1), 1024 * 1024)));
    let mut engine = ffi::Engine::open(api, &runtime, replay)?;
    // Third-party capture plugins may write directly to stdout. Frame the helper
    // response so their diagnostics cannot corrupt device discovery in the UI.
    println!("\nENCORE_QUERY {}", engine.request(&json!({"action":action}))?);
    Ok(())
}

/// Exercise the normal Cocoa/GTK menu lifecycle without screen, microphone, or hotkey prompts.
fn idle_self_test(directory: PathBuf) -> Result<(), String> {
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let runtime = encore_common::platform::native_runtime().ok_or("Native capture runtime missing")?;
    let name = if cfg!(target_os = "macos") { "libencore_capture.dylib" } else { "libencore_capture.so" };
    let api = ffi::Api::load(&runtime.join("lib").join(name))?;
    let replay = Arc::new(Mutex::new(RingBuffer::new(Duration::from_secs(1), 1024 * 1024)));
    let mut engine = ffi::Engine::open(api, &runtime, replay)?;
    let config = Config { games: vec![], ..Config::default() };
    let mut request = configuration(&config)?;
    request["config"]["state_dir"] = json!(directory);
    request["config"]["diagnostic_no_permission_prompts"] = json!(true);
    let answer = engine.request(&request)?;
    if let Some(error) = answer["error"].as_str().filter(|error| !error.is_empty()) { return Err(error.into()); }
    eprintln!("ClipaAe idle regression: configured; polling devices and background events");
    let mut device_queries = 0;
    let started = Instant::now();
    let mut next_devices = started;
    let mut step = 0;
    while started.elapsed() < Duration::from_secs(15) {
        if step == 50 || step == 75 {
            engine.request(&json!({"action":"tray", "visible":step == 75}))?;
        }
        engine.tick();
        if Instant::now() >= next_devices {
            if device_queries == 0 { eprintln!("ClipaAe idle regression: first audio device query"); }
            let devices = engine.request(&json!({"action":"audio_devices"}))?;
            if !devices["devices"].is_array() { return Err("Device discovery returned an invalid response".into()); }
            device_queries += 1;
            if device_queries == 1 { eprintln!("ClipaAe idle regression: first audio device query completed"); }
            next_devices = Instant::now() + Duration::from_millis(250);
        }
        let status = engine.request(&json!({"action":"status"}))?;
        if status["quit_requested"].as_bool() == Some(true) { return Err("Native menu requested quit without a user action".into()); }
        if status["recording"].as_bool() == Some(true) { return Err("Idle test unexpectedly captured content".into()); }
        if let Some(error) = status["error"].as_str().filter(|error| !error.is_empty()) { return Err(error.into()); }
        thread::sleep(Duration::from_millis(20));
        step += 1;
    }
    drop(engine);
    if device_queries < 2 { return Err("Repeated audio device discovery was not exercised".into()); }
    println!("{}", json!({"ok":true, "idle_menu_lifecycle":true, "device_queries":device_queries}));
    Ok(())
}

fn background_permission(enabled: bool) -> Result<(), String> {
    let runtime = encore_common::platform::native_runtime().ok_or("Native capture runtime missing")?;
    let name = if cfg!(target_os = "macos") { "libencore_capture.dylib" } else { "libencore_capture.so" };
    let api = ffi::Api::load(&runtime.join("lib").join(name))?;
    let replay = Arc::new(Mutex::new(RingBuffer::new(Duration::from_secs(1), 1024 * 1024)));
    let mut engine = ffi::Engine::open(api, &runtime, replay)?;
    let mut answer = engine.request(&json!({"action":"background", "autostart":enabled}))?;
    let deadline = Instant::now() + Duration::from_secs(120);
    while answer["pending"].as_bool().unwrap_or(false) {
        if Instant::now() > deadline { return Err("Login startup permission dialog timed out".into()); }
        engine.tick();
        thread::sleep(Duration::from_millis(20));
        answer = engine.request(&json!({"action":"background_status"}))?;
    }
    println!("\nENCORE_QUERY {answer}");
    Ok(())
}

/// Exercise real GPU rendering, H.264/AAC encoders, RAM replay and muxing without
/// capturing the screen, microphone, or user applications.
fn self_test(directory: PathBuf, desktop_window: bool) -> Result<(), String> {
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let directory = std::fs::canonicalize(directory).map_err(|e| e.to_string())?;
    let runtime =
        encore_common::platform::native_runtime().ok_or("Native capture runtime missing")?;
    let name = if cfg!(target_os = "macos") {
        "libencore_capture.dylib"
    } else {
        "libencore_capture.so"
    };
    let api = ffi::Api::load(&runtime.join("lib").join(name))?;
    let replay = Arc::new(Mutex::new(RingBuffer::new(
        Duration::from_secs(3),
        8 * 1024 * 1024,
    )));
    let mut engine = ffi::Engine::open(api.clone(), &runtime, replay.clone())?;
    let mut config = Config {
        fps: 30,
        height: 360,
        buffer_secs: 3,
        clips_dir: directory.clone(),
        ..Config::default()
    };
    if desktop_window {
        config.games = vec!["encore-capture-fixture".into()];
        config.audio_device = Some("off".into());
        config.chat_device = Some("off".into());
        config.mic_device = Some("off".into());
    }
    let mut request = configuration(&config)?;
    request["config"]["diagnostic_source"] = json!(!desktop_window);
    if !desktop_window {
        if let Ok(encoder) = std::env::var("ENCORE_SELF_TEST_ENCODER") {
            request["config"]["diagnostic_encoder"] = json!(encoder);
        }
    }
    request["config"]["diagnostic_no_shortcut"] = json!(true);
    request["config"]["diagnostic_no_tray"] = json!(true);
    request["config"]["state_dir"] = json!(directory);
    let answer = engine.request(&request)?;
    if let Some(error) = answer["error"].as_str().filter(|error| !error.is_empty()) {
        return Err(error.into());
    }
    let start = Instant::now();
    let mut last_status = Value::Null;
    let mut recording_since = None;
    while start.elapsed() < Duration::from_secs(45) {
        engine.tick();
        last_status = engine.request(&json!({"action":"status"}))?;
        if last_status["recording"].as_bool().unwrap_or(false) {
            let since = recording_since.get_or_insert_with(Instant::now);
            // A virtual Mac can render slower than real time and VideoToolbox
            // may buffer its first packets. Encoder startup alone does not mean
            // that a complete A/V replay has reached the ring buffer yet.
            if since.elapsed() >= Duration::from_secs(5)
                && replay.lock().map_err(|_| "Replay unavailable")?
                    .available_duration() >= Duration::from_secs(3)
            {
                break;
            }
        } else { recording_since = None; }
        thread::sleep(Duration::from_millis(10));
    }
    if !last_status["recording"].as_bool().unwrap_or(false) {
        return Err(format!("Diagnostic encoder did not start: {last_status}"));
    }
    if replay.lock().map_err(|_| "Replay unavailable")?.available_duration() < Duration::from_secs(3) {
        return Err(format!("Timed out waiting for three seconds of diagnostic A/V replay: {last_status}"));
    }
    let formats = engine.formats()?;
    let packets = replay
        .lock()
        .map_err(|_| "Replay unavailable")?
        .snapshot(Duration::from_secs(3))
        .ok_or_else(|| format!("Diagnostic A/V replay is incomplete: {last_status}"))?;
    let live_bytes = replay.lock().unwrap().live_bytes();
    if live_bytes > 8 * 1024 * 1024 {
        return Err("Replay exceeded its diagnostic memory budget".into());
    }
    let output = directory.join("encore-self-test.mp4");
    let worker = thread::spawn({
        let api = api.clone();
        move || {
            save_clip(
                &api,
                SaveJob {
                    packets,
                    formats,
                    path: output,
                    game: "ClipaAe diagnostics".into(),
                },
            )
        }
    });
    // Continue pumping the capture loop while the accepted save runs.
    while !worker.is_finished() {
        engine.tick();
        thread::sleep(Duration::from_millis(10));
    }
    worker
        .join()
        .map_err(|_| "Diagnostic save worker panicked")??;
    let report = json!({"ok":true,"encoder":last_status["encoder"],"memory_bytes":live_bytes,"streams":4,"clip":directory.join("encore-self-test.mp4")});
    std::fs::write(
        directory.join("encore-self-test.json"),
        serde_json::to_vec_pretty(&report).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    println!("{report}");
    Ok(())
}
