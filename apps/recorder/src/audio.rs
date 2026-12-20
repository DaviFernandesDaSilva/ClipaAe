//! Multi-track WASAPI capture (loopback for game/chat, input for microphone) + QPC timeline.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use wasapi::{AudioClient, Device, DeviceEnumerator, Direction, SampleType, SessionState, StreamMode, WaveFormat};
use encore_common::processes;

use crate::clock;

pub const SAMPLE_RATE: i64 = 48_000;
pub const BYTES_PER_FRAME: usize = 4; // 2 channels * 2 bytes (S16)
const BUFFER_DURATION_HNS: i64 = 2_000_000; // 200 ms shared buffer prevents packet drops
const CONTIGUOUS_TOLERANCE_SAMPLES: i64 = 720; // +/- 15 ms: stay sample-contiguous without clicks

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSourceKind {
    Loopback,
    Capture,
}

pub enum AudioSource {
    Device(AudioSourceKind, Option<String>),
    Process(u32),
    Application(String),
}

/// Raw captured PCM chunk tagged with the QPC timestamp (100-ns units) of its first sample.
#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub start_100ns: i64,
    pub pcm: Vec<u8>,
}

fn find_device(en: &DeviceEnumerator, dir: Direction, want: Option<&str>) -> Result<Device, Box<dyn std::error::Error>> {
    match want {
        Some(w) if !w.eq_ignore_ascii_case("default") && !w.is_empty() => {
            let coll = en.get_device_collection(dir)?;
            let wanted = w.to_lowercase();
            let mut partial_match = None;
            for i in 0..coll.get_nbr_devices()? {
                let d = coll.get_device_at_index(i)?;
                let name = d.get_friendlyname()?.to_lowercase();
                if name == wanted { return Ok(d); }
                if partial_match.is_none() && name.contains(&wanted) { partial_match = Some(d); }
            }
            partial_match.ok_or_else(|| format!("no {:?} device matches '{w}'", dir).into())
        }
        _ => Ok(en.get_default_device(dir)?),
    }
}

/// One active render session on one endpoint, with its current peak.
/// Session enumeration is what separates "nothing is playing" (legitimate
/// silence) from "audio is playing somewhere this capture cannot hear"
/// (wrong endpoint or wrong process tree), which WASAPI reports as
/// successful silence.
struct RenderSession {
    pid: u32,
    peak: f32,
    endpoint_id: String,
    endpoint_name: String,
}

fn render_sessions(en: &DeviceEnumerator) -> Vec<RenderSession> {
    let mut out = Vec::new();
    let Ok(coll) = en.get_device_collection(Direction::Render) else { return out };
    let Ok(count) = coll.get_nbr_devices() else { return out };
    for i in 0..count {
        let Ok(device) = coll.get_device_at_index(i) else { continue };
        let (Ok(endpoint_id), Ok(endpoint_name)) = (device.get_id(), device.get_friendlyname()) else { continue };
        let Ok(manager) = device.get_iaudiosessionmanager() else { continue };
        let Ok(sessions) = manager.get_audiosessionenumerator() else { continue };
        let Ok(total) = sessions.get_count() else { continue };
        for index in 0..total {
            let Ok(session) = sessions.get_session(index) else { continue };
            if !matches!(session.get_state(), Ok(SessionState::Active)) { continue; }
            let Ok(pid) = session.get_process_id() else { continue };
            let peak = session.get_audiometerinformation().and_then(|m| m.get_peak_value()).unwrap_or(0.0);
            out.push(RenderSession { pid, peak, endpoint_id: endpoint_id.clone(), endpoint_name: endpoint_name.clone() });
        }
    }
    out
}

fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Peak of an S16 chunk; loopback silence arrives as exact zeros (or the
/// SILENT buffer flag), so any real signal clears this threshold.
fn chunk_peak(pcm: &[u8]) -> i32 {
    pcm.chunks_exact(2).map(|s| (i16::from_le_bytes([s[0], s[1]]) as i32).abs()).max().unwrap_or(0)
}

const SIGNAL_PEAK: i32 = 32; // about -60 dBFS
const SILENCE_WARN_MS: u64 = 10_000;

/// Default render endpoint, unless it has no active sessions while
/// another endpoint does: then the endpoint where sound actually plays.
fn pick_render_device(en: &DeviceEnumerator) -> Result<Device, Box<dyn std::error::Error>> {
    let default = en.get_default_device(Direction::Render)?;
    let sessions = render_sessions(en);
    if sessions.is_empty() { return Ok(default); }
    let default_id = default.get_id()?;
    if sessions.iter().any(|s| s.endpoint_id == default_id) { return Ok(default); }
    let mut counts: Vec<(String, usize)> = Vec::new();
    for session in &sessions {
        match counts.iter_mut().find(|(id, _)| *id == session.endpoint_id) {
            Some((_, n)) => *n += 1,
            None => counts.push((session.endpoint_id.clone(), 1)),
        }
    }
    counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    let Some((best_id, _)) = counts.into_iter().next() else { return Ok(default) };
    let coll = en.get_device_collection(Direction::Render)?;
    for i in 0..coll.get_nbr_devices()? {
        let device = coll.get_device_at_index(i)?;
        if device.get_id()? == best_id {
            eprintln!("Audio [System] default endpoint has no active sessions; following '{}'", device.get_friendlyname()?);
            return Ok(device);
        }
    }
    Ok(default)
}

/// Upconvert 16-bit mono PCM samples into interleaved stereo S16.
fn mono_to_stereo(mono: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(mono.len() * 2);
    for sample in mono.chunks_exact(2) {
        out.extend_from_slice(sample);
        out.extend_from_slice(sample);
    }
    out
}

/// Runs until `stop` is set, sending 48 kHz stereo S16 chunks tagged with QPC timestamps.
pub fn run(
    kind: AudioSourceKind,
    label: &'static str,
    tx: SyncSender<AudioChunk>,
    want: Option<String>,
    stop: Arc<AtomicBool>,
    warning: impl Fn(Option<String>),
) -> Result<(), Box<dyn std::error::Error>> {
    if want.as_deref().is_some_and(|w| w.eq_ignore_ascii_case("off")) {
        return Ok(());
    }
    wasapi::initialize_mta().ok()?;
    let en = DeviceEnumerator::new()?;
    let enum_dir = match kind {
        AudioSourceKind::Loopback => Direction::Render,
        AudioSourceKind::Capture => Direction::Capture,
    };
    let follows_default = want.as_deref().is_none_or(|name| name.is_empty() || name.eq_ignore_ascii_case("default"));
    while !stop.load(Ordering::Relaxed) {
        // A default-device loopback only hears the mix of the eConsole
        // endpoint. When nothing renders there but another endpoint has
        // active sessions (Voicemeeter, per-app routing, virtual 7.1),
        // follow the sound instead of recording clean silence.
        let device = if follows_default && kind == AudioSourceKind::Loopback {
            pick_render_device(&en)?
        } else {
            find_device(&en, enum_dir, want.as_deref())?
        };
        let id = device.get_id()?;
        let device_name = device.get_friendlyname()?;
        eprintln!("Audio [{label}] connected to {device_name}");

        let mut client = device.get_iaudioclient()?;
        let mut channels = 2usize;
        let fmt_stereo = WaveFormat::new(16, 16, SampleType::Int, SAMPLE_RATE as usize, 2, None);
        let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_DURATION_HNS };
        if client.initialize_client(&fmt_stereo, Direction::Capture, mode, None).is_err() {
            // Some microphones only accept mono even in shared mode; retry 1-ch and upmix.
            client = device.get_iaudioclient()?;
            let fmt_mono = WaveFormat::new(16, 16, SampleType::Int, SAMPLE_RATE as usize, 1, None);
            let mode2 = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_DURATION_HNS };
            client.initialize_client(&fmt_mono, Direction::Capture, mode2, None)?;
            channels = 1;
        }

        let mut check_at = Instant::now() + Duration::from_secs(1);
        let default_changed = || en.get_default_device(enum_dir).and_then(|device| device.get_id()).is_ok_and(|other| other != id);
        let last_signal = Arc::new(AtomicU64::new(unix_ms()));
        let mut moved_checks = 0u32;
        let mut warned_silent = false;
        let result = capture_stream(&client, channels, &tx, &stop, &last_signal, || {
            if !follows_default || Instant::now() < check_at { return false; }
            check_at = Instant::now() + Duration::from_secs(1);
            if kind == AudioSourceKind::Loopback {
                let sessions = render_sessions(&en);
                let here_active = sessions.iter().any(|s| s.endpoint_id == id);
                let elsewhere = sessions.iter().find(|s| s.endpoint_id != id && s.peak > 0.0);
                // Activity moved to another endpoint: follow it after a
                // short grace period so brief overlaps do not flap.
                if !here_active && elsewhere.is_some() {
                    moved_checks += 1;
                    if moved_checks >= 3 { return true; }
                } else {
                    moved_checks = 0;
                }
                // Audio is playing on this endpoint but the loopback hears
                // only zeros (virtual endpoints can do this): say so
                // instead of saving a mute track.
                let silent_for = unix_ms().saturating_sub(last_signal.load(Ordering::Relaxed));
                if here_active && silent_for > SILENCE_WARN_MS && !warned_silent {
                    warned_silent = true;
                    warning(Some(format!("{label} audio has no signal on '{device_name}' even though sound is playing there. Pick the output device in Settings > Audio.")));
                } else if silent_for <= SILENCE_WARN_MS && warned_silent {
                    warned_silent = false;
                    warning(None);
                }
            }
            default_changed()
        });
        match result {
            Ok(true) => continue,
            Err(_) if follows_default && default_changed() => continue,
            result => return result.map(|_| ()),
        }
    }
    Ok(())
}

/// One bounded capture queue per track. If the encoder stalls, discard packets
/// instead of blocking WASAPI or allowing raw audio memory to grow indefinitely.
fn capture_stream(
    client: &AudioClient,
    channels: usize,
    tx: &SyncSender<AudioChunk>,
    stop: &AtomicBool,
    last_signal: &AtomicU64,
    mut reconnect: impl FnMut() -> bool,
) -> Result<bool, Box<dyn std::error::Error>> {
    let event = client.set_get_eventhandle()?;
    let cap = client.get_audiocaptureclient()?;
    client.start_stream()?;
    let result = (|| {
        let mut queue = VecDeque::new();
        while !stop.load(Ordering::Relaxed) {
            if reconnect() { return Ok(true); }
            while !stop.load(Ordering::Relaxed) && cap.get_next_packet_size()?.unwrap_or(0) > 0 {
                let info = cap.read_from_device_to_deque(&mut queue)?;
                if queue.is_empty() { continue; }
                let raw: Vec<u8> = queue.drain(..).collect();
                let pcm = if channels == 1 { mono_to_stereo(&raw) } else { raw };
                if chunk_peak(&pcm) > SIGNAL_PEAK { last_signal.store(unix_ms(), Ordering::Relaxed); }
                let frames = (pcm.len() / BYTES_PER_FRAME) as i64;
                let now = clock::qpc_100ns();
                let dur_100ns = (frames * 10_000_000) / SAMPLE_RATE;
                let start_100ns = if info.timestamp > 0 && (now - info.timestamp as i64).abs() < 5_000_000 {
                    info.timestamp as i64
                } else { now - dur_100ns };
                if let Err(TrySendError::Disconnected(_)) = tx.try_send(AudioChunk { start_100ns, pcm }) {
                    return Ok(false);
                }
            }
            let _ = event.wait_for_event(20);
        }
        Ok(false)
    })();
    let _ = client.stop_stream();
    result
}

/// Windows application loopback includes descendants without injecting into them.
/// A chat application's executable is resolved again every second; titles never
/// participate. Do not broaden to whole-device recording on failures.
pub fn run_application(
    source: AudioSource, track: usize, tx: SyncSender<AudioChunk>, stop: Arc<AtomicBool>,
    warning: impl Fn(Option<String>),
) {
    if !processes::application_loopback_supported() {
        warning(Some("Application audio requires Windows build 20348 or later. Select Devices to route audio manually.".into()));
        return;
    }
    if let Err(error) = wasapi::initialize_mta().ok() {
        warning(Some(format!("Application audio could not initialize: {error}")));
        return;
    }
    let mut preferred = None;
    // A window source names a pid, not an exe. Resolve its executable
    // once so the capture can re-root itself when that pid dies or the
    // audible session lives under another instance of the same app
    // (browsers keep audio in a utility process, and a stale pid makes
    // process loopback deliver zeros forever without an error).
    let process_exe = match &source {
        AudioSource::Process(pid) => {
            let snapshot = processes::snapshot();
            snapshot.iter().find(|p| p.pid == *pid).map(|p| p.exe.clone())
                .or_else(|| processes::exe_name_for_pid(*pid))
        }
        _ => None,
    };
    while !stop.load(Ordering::Relaxed) {
        let pid = match &source {
            AudioSource::Process(pid) => {
                let snapshot = processes::snapshot();
                let root = processes::tree_root(&snapshot, *pid);
                match (root, process_exe.as_deref()) {
                    (Some(root), _) => Some(root),
                    (None, Some(exe)) => processes::application_root(&snapshot, exe, preferred),
                    (None, None) => None,
                }
            }
            AudioSource::Application(exe) => processes::application_root(&processes::snapshot(), exe, preferred),
            // spawn_audio_track routes devices to `run`; if that ever
            // changes, warn and stop instead of panicking the session.
            AudioSource::Device(..) => {
                warning(Some("Application audio received a device source; this track is silent. Select Devices in Settings.".into()));
                return;
            }
        };
        let Some(pid) = pid else {
            if let AudioSource::Application(exe) = &source {
                warning(Some(format!("{exe} is not running. Chat audio will reconnect when it opens.")));
            } else if let Some(exe) = process_exe.as_deref() {
                warning(Some(format!("{exe} closed, so this track has no audio source. Reopen the window or pick another target.")));
            }
            wait_retry(&stop);
            continue;
        };
        preferred = Some(pid);
        let result = (|| -> Result<bool, Box<dyn std::error::Error>> {
            let client = application_client(pid)?;
            warning(None);
            let en = DeviceEnumerator::new()?;
            let last_signal = Arc::new(AtomicU64::new(unix_ms()));
            let mut warned_silent = false;
            let mut check_at = Instant::now() + Duration::from_secs(1);
            capture_stream(&client, 2, &tx, &stop, &last_signal, || {
                if Instant::now() < check_at { return false; }
                check_at = Instant::now() + Duration::from_secs(1);
                let snapshot = processes::snapshot();
                // Re-root when the tree changed: target pid died, the app
                // restarted, or the audible session sits under another
                // instance of the same executable.
                let exe = match &source {
                    AudioSource::Application(exe) => Some(exe.as_str()),
                    _ => process_exe.as_deref(),
                };
                if let Some(exe) = exe {
                    let session_root = render_sessions(&en).into_iter()
                        .filter(|s| s.peak > 0.0)
                        .filter_map(|s| {
                            let session_exe = snapshot.iter().find(|p| p.pid == s.pid).map(|p| p.exe.as_str())?;
                            session_exe.eq_ignore_ascii_case(exe).then(|| processes::tree_root(&snapshot, s.pid)).flatten()
                        })
                        .next();
                    let resolved = session_root.or_else(|| processes::application_root(&snapshot, exe, preferred));
                    if resolved != Some(pid) { return true; }
                }
                // Sessions are playing but this capture hears only zeros:
                // name it instead of saving a mute track.
                let silent_for = unix_ms().saturating_sub(last_signal.load(Ordering::Relaxed));
                if silent_for > SILENCE_WARN_MS {
                    let audible = render_sessions(&en).into_iter().find(|s| s.peak > 0.0);
                    if let (Some(session), false) = (audible, warned_silent) {
                        warned_silent = true;
                        warning(Some(format!("{} audio has no signal while sound is playing on '{}'. Check the app is not muted in the Windows volume mixer.", if track == 0 { "Game" } else { "Chat" }, session.endpoint_name)));
                    }
                } else if warned_silent {
                    warned_silent = false;
                    warning(None);
                }
                false
            })
        })();
        if matches!(result, Ok(false)) { break; }
        if let Err(error) = result {
            warning(Some(format!("{} application audio is unavailable; retrying. Select Devices if this persists. ({error})", if track == 0 { "Game" } else { "Chat" })));
            wait_retry(&stop);
        }
    }
}

fn wait_retry(stop: &AtomicBool) {
    for _ in 0..20 {
        if stop.load(Ordering::Relaxed) { break; }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn application_client(pid: u32) -> Result<AudioClient, Box<dyn std::error::Error>> {
    let mut client = AudioClient::new_application_loopback_client(pid, true)?;
    let format = WaveFormat::new(16, 16, SampleType::Int, SAMPLE_RATE as usize, 2, None);
    client.initialize_client(&format, Direction::Capture,
        StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_DURATION_HNS }, None)?;
    Ok(client)
}

pub use encore_common::ipc::list_audio_devices as list_devices;

fn is_sonar_system_output(name: &str, chat_device: Option<&str>) -> bool {
    if chat_device.is_some_and(|chat| name.eq_ignore_ascii_case(chat)) { return false; }
    let name = name.to_ascii_lowercase();
    let Some(channel) = name.strip_prefix("steelseries sonar - ") else { return false; };
    let channel = channel.split_once(" (").map_or(channel, |(label, _)| label);
    matches!(channel, "gaming" | "game" | "media" | "aux" | "auxiliary")
}

/// Resolve the selected Sonar playback group without including its chat bus or hardware mix.
pub fn sonar_system_outputs(chat_device: Option<&str>) -> Vec<String> {
    use encore_common::ipc::AudioDeviceKind::Output;
    let outputs: Vec<_> = list_devices().into_iter().filter(|device| device.kind == Output).collect();
    let chat_output = chat_device.filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("off")).and_then(|name| {
        if name.eq_ignore_ascii_case("default") {
            outputs.iter().find(|device| device.is_default)
        } else {
            let partial = name.to_lowercase();
            outputs.iter().find(|device| device.name.eq_ignore_ascii_case(name))
                .or_else(|| outputs.iter().find(|device| device.name.to_lowercase().contains(&partial)))
        }
    });
    let chat_name = chat_output.map(|device| device.name.as_str());
    outputs.iter().filter(|device| is_sonar_system_output(&device.name, chat_name))
        .map(|device| device.name.clone()).collect()
}

/// Diagnostic: probe every output (loopback) and input (mic) device for 4s and report bytes received.
pub fn diag() {
    wasapi::initialize_mta().ok().unwrap();
    let en = DeviceEnumerator::new().unwrap();
    for (title, enum_dir) in [("Output (Loopback)", Direction::Render), ("Input (Microphone)", Direction::Capture)] {
        let def = en
            .get_default_device(enum_dir)
            .ok()
            .and_then(|d| d.get_friendlyname().ok())
            .unwrap_or_else(|| "<none>".into());
        println!("=== {title} | default: {def} ===");
        let Ok(coll) = en.get_device_collection(enum_dir) else { continue };
        for i in 0..coll.get_nbr_devices().unwrap_or(0) {
            let Ok(dev) = coll.get_device_at_index(i) else { continue };
            let name = dev.get_friendlyname().unwrap_or_default();
            let Ok(mut client) = dev.get_iaudioclient() else { continue };
            let fmt = WaveFormat::new(16, 16, SampleType::Int, SAMPLE_RATE as usize, 2, None);
            let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: BUFFER_DURATION_HNS };
            if let Err(e) = client.initialize_client(&fmt, Direction::Capture, mode, None) {
                println!("  [{name}] init failed: {e}");
                continue;
            }
            let ev = client.set_get_eventhandle().unwrap();
            let cap = client.get_audiocaptureclient().unwrap();
            client.start_stream().unwrap();
            let mut q = VecDeque::new();
            let t = Instant::now();
            let mut bytes = 0usize;
            while t.elapsed() < Duration::from_secs(4) {
                while cap.get_next_packet_size().ok().flatten().unwrap_or(0) > 0 {
                    let _ = cap.read_from_device_to_deque(&mut q);
                    bytes += q.len();
                    q.clear();
                }
                let _ = ev.wait_for_event(20);
            }
            println!("  [{name}] {bytes} bytes");
        }
    }
}

/// Aligns timestamped audio chunks onto a gap-free sample timeline anchored at `t0_100ns`.
pub struct AudioTimeline {
    t0_100ns: i64,
    cursor_samples: i64,
    stream_sample_pos: Option<i64>,
    chunks: VecDeque<(i64, Vec<u8>)>,
}

impl AudioTimeline {
    pub fn new(t0_100ns: i64) -> Self {
        Self {
            t0_100ns,
            cursor_samples: 0,
            stream_sample_pos: None,
            chunks: VecDeque::new(),
        }
    }

    /// Push a captured chunk, placing it on the timeline relative to `t0_100ns`.
    pub fn push(&mut self, chunk: AudioChunk) {
        let frames = (chunk.pcm.len() / BYTES_PER_FRAME) as i64;
        if frames == 0 {
            return;
        }
        let rel_100ns = chunk.start_100ns - self.t0_100ns;
        let qpc_sample = ((rel_100ns as i128 * SAMPLE_RATE as i128) / 10_000_000) as i64;
        // Keep consecutive packets seamless within +/-15 ms to avoid micro-clicks from QPC jitter;
        // snap to the true QPC position after silence gaps or cumulative clock drift > 15 ms.
        let placed = match self.stream_sample_pos {
            Some(prev) if (qpc_sample - prev).abs() <= CONTIGUOUS_TOLERANCE_SAMPLES => prev,
            _ => qpc_sample,
        };
        let end = placed + frames;
        self.stream_sample_pos = Some(end);
        if end > self.cursor_samples {
            self.chunks.push_back((placed, chunk.pcm));
        }
    }

    /// Pop exactly `count` stereo S16 sample frames (`count * 4` bytes), filling any silence with zeros.
    pub fn pop_samples(&mut self, count: usize) -> Vec<u8> {
        let mut out = vec![0u8; count * BYTES_PER_FRAME];
        let win_start = self.cursor_samples;
        let win_end = win_start + count as i64;

        for (chunk_start, pcm) in &self.chunks {
            let chunk_frames = (pcm.len() / BYTES_PER_FRAME) as i64;
            let chunk_end = *chunk_start + chunk_frames;
            let ov_start = win_start.max(*chunk_start);
            let ov_end = win_end.min(chunk_end);
            if ov_start < ov_end {
                let src_off = ((ov_start - *chunk_start) as usize) * BYTES_PER_FRAME;
                let dst_off = ((ov_start - win_start) as usize) * BYTES_PER_FRAME;
                let len = ((ov_end - ov_start) as usize) * BYTES_PER_FRAME;
                out[dst_off..dst_off + len].copy_from_slice(&pcm[src_off..src_off + len]);
            }
        }

        self.advance_to(win_end);
        out
    }

    /// Discard old audio when the capture clock skips forward.
    pub fn advance_to(&mut self, sample: i64) {
        self.cursor_samples = self.cursor_samples.max(sample);
        while let Some((chunk_start, pcm)) = self.chunks.front() {
            let chunk_end = *chunk_start + (pcm.len() / BYTES_PER_FRAME) as i64;
            if chunk_end <= self.cursor_samples {
                self.chunks.pop_front();
            } else {
                break;
            }
        }

    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk_with_val(start_ms: i64, samples: usize, val: i16) -> AudioChunk {
        let mut pcm = Vec::with_capacity(samples * BYTES_PER_FRAME);
        for _ in 0..samples {
            pcm.extend_from_slice(&val.to_le_bytes());
            pcm.extend_from_slice(&val.to_le_bytes());
        }
        AudioChunk { start_100ns: start_ms * 10_000, pcm }
    }

    fn read_sample(buf: &[u8], idx: usize) -> i16 {
        let off = idx * BYTES_PER_FRAME;
        i16::from_le_bytes([buf[off], buf[off + 1]])
    }

    #[test]
    fn discards_preroll_and_trims_straddling_first_chunk() {
        let mut tl = AudioTimeline::new(100 * 10_000);
        tl.push(chunk_with_val(50, 480, 111));
        tl.push(chunk_with_val(95, 480, 222));
        let out = tl.pop_samples(480);
        assert_eq!(out.len(), 480 * BYTES_PER_FRAME);
        assert_eq!(read_sample(&out, 0), 222);
        assert_eq!(read_sample(&out, 239), 222);
        assert_eq!(read_sample(&out, 240), 0);
    }

    #[test]
    fn pads_short_silence_gap_without_deadband_drift() {
        let mut tl = AudioTimeline::new(0);
        tl.push(chunk_with_val(0, 480, 100));
        tl.push(chunk_with_val(40, 480, 300));
        let out = tl.pop_samples(2400);
        assert_eq!(read_sample(&out, 0), 100);
        assert_eq!(read_sample(&out, 479), 100);
        assert_eq!(read_sample(&out, 480), 0);
        assert_eq!(read_sample(&out, 1919), 0);
        assert_eq!(read_sample(&out, 1920), 300);
        assert_eq!(read_sample(&out, 2399), 300);
    }

    #[test]
    fn reads_current_audio_after_the_capture_clock_skips() {
        let mut timeline = AudioTimeline::new(0);
        timeline.push(chunk_with_val(0, 480, 100));
        timeline.push(chunk_with_val(1000, 960, 300));
        timeline.advance_to(48_480);
        let output = timeline.pop_samples(480);
        assert_eq!(read_sample(&output, 0), 300);
        assert_eq!(read_sample(&output, 479), 300);
        assert!(timeline.chunks.is_empty());
    }

    #[test]
    fn sonar_system_bus_excludes_chat_and_the_final_hardware_mix() {
        let gaming = "SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)";
        let media = "SteelSeries Sonar - Media (SteelSeries Sonar Virtual Audio Device)";
        assert!(is_sonar_system_output(gaming, None));
        assert!(is_sonar_system_output(media, None));
        assert!(!is_sonar_system_output(media, Some(media)));
        assert!(!is_sonar_system_output("SteelSeries Sonar - Chat", None));
        assert!(!is_sonar_system_output("SteelSeries Sonar - Stream", None));
        assert!(!is_sonar_system_output("Headphones (SteelSeries Arctis)", None));
    }

    #[test]
    fn absorbs_small_qpc_jitter_without_gaps_and_clamps_large_drift() {
        let mut tl = AudioTimeline::new(0);
        tl.push(chunk_with_val(0, 480, 10));
        tl.push(chunk_with_val(11, 480, 20));
        tl.push(chunk_with_val(40, 480, 30));
        let out = tl.pop_samples(2400);
        assert_eq!(read_sample(&out, 479), 10);
        assert_eq!(read_sample(&out, 480), 20);
        assert_eq!(read_sample(&out, 959), 20);
        assert_eq!(read_sample(&out, 960), 0);
        assert_eq!(read_sample(&out, 1920), 30);
    }

    #[test]
    fn mono_to_stereo_duplicates_samples() {
        let mono = [100i16.to_le_bytes(), (-200i16).to_le_bytes()].concat();
        let stereo = mono_to_stereo(&mono);
        assert_eq!(stereo.len(), 8);
        assert_eq!(read_sample(&stereo, 0), 100);
        assert_eq!(i16::from_le_bytes([stereo[2], stereo[3]]), 100);
        assert_eq!(read_sample(&stereo, 1), -200);
        assert_eq!(i16::from_le_bytes([stereo[6], stereo[7]]), -200);
    }
}
