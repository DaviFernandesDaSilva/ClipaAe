use crate::ipc::*;

/// Acknowledged UI commands let the launcher distinguish an accepted wake from a
/// window whose process has already committed to exiting.
pub fn send_ui_command(command: &str) -> Result<bool, String> {
    send_ui_command_to_pipe(UI_WAKE_PIPE, command, std::time::Duration::from_millis(300))
}

fn send_ui_command_to_pipe(pipe: &str, command: &str, timeout: std::time::Duration) -> Result<bool, String> {
    use std::io::{Read, Write};
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, System::Pipes::PeekNamedPipe};
    if !matches!(command, "show" | "quit" | "restart-admin") { return Err("invalid UI command".into()); }
    let mut file = std::fs::OpenOptions::new().read(true).write(true).open(pipe).map_err(|e| e.to_string())?;
    // A fresh local connection has a 256-byte server buffer; each control request is five bytes.
    writeln!(file, "{command}").map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + timeout;
    let mut answer = Vec::new();
    loop {
        if std::time::Instant::now() >= deadline { return Err("UI acknowledgement timed out".into()); }
        let mut available = 0;
        unsafe { PeekNamedPipe(HANDLE(file.as_raw_handle()), None, 0, None, Some(&mut available), None) }.map_err(|e| e.to_string())?;
        if available != 0 {
            let mut bytes = [0u8; 64];
            let count = file.read(&mut bytes[..(available as usize).min(64)]).map_err(|e| e.to_string())?;
            if count == 0 { return Ok(false); }
            answer.extend_from_slice(&bytes[..count]);
            if answer.contains(&b'\n') { return Ok(answer == b"ok\n" || answer == b"ok\r\n"); }
            if answer.len() >= 64 { return Err("invalid UI acknowledgement".into()); }
        } else { std::thread::sleep(std::time::Duration::from_millis(5)); }
    }
}

/// Enumerate active output and input audio endpoints using WASAPI.
pub fn list_audio_devices() -> Vec<AudioDeviceInfo> {
    let mut out = Vec::new();
    let _ = wasapi::initialize_mta();
    let Ok(en) = wasapi::DeviceEnumerator::new() else {
        return out;
    };
    for (dir, kind) in [
        (wasapi::Direction::Render, AudioDeviceKind::Output),
        (wasapi::Direction::Capture, AudioDeviceKind::Input),
    ] {
        let def_name = en.get_default_device(dir).ok().and_then(|d| d.get_friendlyname().ok());
        if let Ok(coll) = en.get_device_collection(dir) {
            for i in 0..coll.get_nbr_devices().unwrap_or(0) {
                if let Ok(d) = coll.get_device_at_index(i) {
                    if let Ok(name) = d.get_friendlyname() {
                        let is_default = def_name.as_deref() == Some(name.as_str());
                        out.push(AudioDeviceInfo { name, kind, is_default });
                    }
                }
            }
        }
    }
    out
}

/// Send one synchronous JSON-line IPC request to the given named pipe.
pub fn send_to_pipe(pipe_name: &str, req: &IpcRequest) -> Result<IpcResponse, String> {
    send_to_pipe_with_timeout(pipe_name, req, std::time::Duration::from_secs(10))
}

fn send_to_pipe_with_timeout(pipe_name: &str, req: &IpcRequest, read_timeout: std::time::Duration) -> Result<IpcResponse, String> {
    use std::io::Write;
    let mut file = None;
    let mut last_err = String::new();
    // The server serves one connection at a time and can stay busy for
    // seconds inside a control acknowledgement, so opening gets a real
    // budget instead of a few quick retries: a user action (add game,
    // save clip) must not fail just because a status poll or a config
    // reload held the pipe when it arrived. Retries happen only before
    // any write, so replaying is always safe.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(pipe_name) {
            Ok(f) => {
                file = Some(f);
                break;
            }
            Err(e) if matches!(e.raw_os_error(), Some(2 | 231 | 232 | 233)) => {
                // A live single-instance server briefly has no pipe (ERROR_FILE_NOT_FOUND)
                // or reports PIPE_BUSY / NO_DATA / PIPE_NOT_CONNECTED during teardown.
                // Retry only opening: after a write, replaying SaveClip could duplicate it.
                last_err = e.to_string();
                if std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(e) => return Err(format!("open ipc pipe: {e}")),
        }
    }
    let mut client = file.ok_or_else(|| format!("pipe unavailable: {last_err}"))?;
    let msg = serde_json::to_string(req).map_err(|e| e.to_string())?;
    writeln!(client, "{msg}").map_err(|e| format!("write ipc request: {e}"))?;
    client.flush().map_err(|e| format!("flush ipc request: {e}"))?;

    let line = read_line_with_deadline(&mut client, read_timeout)?;
    serde_json::from_str::<IpcResponse>(line.trim()).map_err(|e| format!("invalid ipc response: {e}"))
}

/// Read one newline-terminated response without blocking forever: a
/// recorder that accepted the connection but never answers (dead IPC
/// thread, suspended process) must surface as a named timeout, not a
/// UI action stuck in its busy state. Same PeekNamedPipe pattern as
/// the UI wake channel above. The 10 s budget covers the recorder's
/// 3 s control acknowledgement plus slow WASAPI enumeration.
fn read_line_with_deadline(client: &mut std::fs::File, timeout: std::time::Duration) -> Result<String, String> {
    use std::io::Read;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::HANDLE, System::Pipes::PeekNamedPipe};
    let deadline = std::time::Instant::now() + timeout;
    let mut answer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = answer.iter().position(|b| *b == b'\n') {
            return String::from_utf8(answer[..=end].to_vec()).map_err(|e| format!("invalid ipc response: {e}"));
        }
        if std::time::Instant::now() >= deadline {
            return Err("recorder did not respond within 10s".into());
        }
        let mut available = 0u32;
        unsafe { PeekNamedPipe(HANDLE(client.as_raw_handle()), None, 0, None, Some(&mut available), None) }
            .map_err(|e| format!("read ipc response: {e}"))?;
        if available == 0 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            continue;
        }
        let want = (available as usize).min(chunk.len());
        let count = client.read(&mut chunk[..want]).map_err(|e| format!("read ipc response: {e}"))?;
        if count == 0 {
            return Err("recorder closed the ipc connection without responding".into());
        }
        answer.extend_from_slice(&chunk[..count]);
    }
}

/// Send one request to the running `encore-recorder` named-pipe server.
pub fn send_request(req: &IpcRequest) -> Result<IpcResponse, String> {
    send_to_pipe(PIPE_NAME, req)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_acknowledgement_distinguishes_wake_close_and_timeout() {
        use std::io::{BufRead, BufReader, Write};
        use std::os::windows::io::FromRawHandle;
        use std::time::Duration;
        use windows::core::HSTRING;
        use windows::Win32::Foundation::ERROR_PIPE_CONNECTED;
        use windows::Win32::Storage::FileSystem::{FlushFileBuffers, PIPE_ACCESS_DUPLEX};
        use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_WAIT};
        for (index, reply) in [Some("ok\n"), Some("closing\n"), None].into_iter().enumerate() {
            let pipe = format!(r"\\.\pipe\EncoreUiAckTest_{}_{}", std::process::id(), index);
            let (ready, started) = std::sync::mpsc::channel();
            let server_name = pipe.clone();
            let server = std::thread::spawn(move || unsafe {
                let handle = CreateNamedPipeW(&HSTRING::from(server_name), PIPE_ACCESS_DUPLEX, PIPE_WAIT, 1, 256, 256, 0, None);
                assert!(!handle.is_invalid());
                ready.send(()).unwrap();
                let connected = ConnectNamedPipe(handle, None);
                assert!(connected.is_ok() || connected.unwrap_err().code() == ERROR_PIPE_CONNECTED.to_hresult());
                let file = std::fs::File::from_raw_handle(handle.0);
                let mut reader = BufReader::new(file);
                let mut request = String::new();
                reader.read_line(&mut request).unwrap();
                assert_eq!(request, "show\n");
                if let Some(reply) = reply {
                    reader.get_mut().write_all(reply.as_bytes()).unwrap();
                    let _ = FlushFileBuffers(handle);
                } else { std::thread::sleep(Duration::from_millis(700)); }
                let _ = DisconnectNamedPipe(handle);
            });
            started.recv_timeout(Duration::from_secs(2)).unwrap();
            let result = send_ui_command_to_pipe(&pipe, "show", Duration::from_millis(500));
            server.join().unwrap();
            match reply {
                Some("ok\n") => assert!(result.unwrap()),
                Some(_) => assert!(!result.unwrap()),
                None => assert!(result.unwrap_err().contains("timed out")),
            }
        }
    }

    #[test]
    fn ipc_read_times_out_when_the_recorder_never_answers() {
        use std::io::{BufRead, BufReader};
        use std::os::windows::io::FromRawHandle;
        use std::time::{Duration, Instant};
        use windows::core::HSTRING;
        use windows::Win32::Foundation::ERROR_PIPE_CONNECTED;
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_WAIT};
        let pipe = format!(r"\\.\pipe\ClipaAeIpcTimeoutTest_{}", std::process::id());
        let (ready, started) = std::sync::mpsc::channel();
        let server_name = pipe.clone();
        let server = std::thread::spawn(move || unsafe {
            let handle = CreateNamedPipeW(&HSTRING::from(server_name), PIPE_ACCESS_DUPLEX, PIPE_WAIT, 1, 4096, 4096, 0, None);
            assert!(!handle.is_invalid());
            ready.send(()).unwrap();
            let connected = ConnectNamedPipe(handle, None);
            assert!(connected.is_ok() || connected.unwrap_err().code() == ERROR_PIPE_CONNECTED.to_hresult());
            let file = std::fs::File::from_raw_handle(handle.0);
            let mut reader = BufReader::new(file);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            // Accept the request and never answer: the client must time
            // out with a named error instead of blocking forever.
            std::thread::sleep(Duration::from_millis(900));
            let _ = DisconnectNamedPipe(handle);
        });
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let began = Instant::now();
        let result = send_to_pipe_with_timeout(&pipe, &IpcRequest::GetStatus, Duration::from_millis(400));
        let elapsed = began.elapsed();
        server.join().unwrap();
        let error = result.unwrap_err();
        assert!(error.contains("did not respond"), "{error}");
        assert!(elapsed < Duration::from_secs(3), "timeout must be prompt, took {elapsed:?}");
    }

    #[test]
    fn ipc_roundtrips_json_lines() {
        let req = IpcRequest::ReloadConfig;
        let line = serde_json::to_string(&req).unwrap();
        let back: IpcRequest = serde_json::from_str(&line).unwrap();
        assert!(matches!(back, IpcRequest::ReloadConfig));

        let resp = IpcResponse::Status(RecorderStatus {
            state: RecorderState::Recording,
            target: Some("VALORANT-Win64-Shipping.exe".into()),
            mode: CaptureMode::GameDetection,
            fps: 60,
            height: 1080,
            buffer_secs: 20,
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
        });
        let s = serde_json::to_string(&resp).unwrap();
        let r2: IpcResponse = serde_json::from_str(&s).unwrap();
        match r2 {
            IpcResponse::Status(st) => {
                assert_eq!(st.state, RecorderState::Recording);
                assert_eq!(st.fps, 60);
            }
            _ => panic!("unexpected variant"),
        }
    }
}
