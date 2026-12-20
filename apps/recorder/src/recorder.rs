//! Rate-limited WGC capture + continuous Media Foundation encoding + bounded RAM replay.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use encore_common::diagnostics::{
    plan_audio_sources, AudioPlanInputs, AudioSourceSpec, KnownGameProcess, RoutingTargetKind,
    SessionKind,
};
use encore_common::ipc::{RecorderState, RecorderStatus, ScreenRecordingState};
use encore_common::{AudioMode, Config, FilenameParts};

/// Local date/time parts for clip file names.
pub(crate) fn local_filename_parts() -> FilenameParts {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    FilenameParts {
        year: t.wYear,
        month: t.wMonth as u8,
        day: t.wDay as u8,
        hour: t.wHour as u8,
        minute: t.wMinute as u8,
        second: t.wSecond as u8,
    }
}

/// `dir/name.mp4`, with a `_2`, `_3`… suffix when the name is taken.
pub(crate) fn unique_clip_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(format!("{name}.mp4"));
    if !first.exists() {
        return first;
    }
    for n in 2..1000 {
        let candidate = dir.join(format!("{name}_{n}.mp4"));
        if !candidate.exists() {
            return candidate;
        }
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    dir.join(format!("{name}_{stamp}.mp4"))
}
use encore_encode::RingBuffer;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::SizeInt32;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, IsIconic, IsWindow};
use windows::core::{IInspectable, IUnknown, Interface};

use crate::audio::{self, AudioChunk, AudioTimeline};
use crate::clock::{self, HighResTimer};
use crate::diagnostics::{CaptureCounters, ReplayCounters, Stats};
use crate::encoder::{self, Err, MfGpu, ReplayEncoder};
use crate::notify::SaveNotifier;
use crate::save_worker::SaveWorker;
use crate::screen_recording::{RecordingFile, ScreenSession, SavedRecording};
#[cfg(test)]
use crate::clip;
use crate::encoder::SampleWriter;

pub(crate) const AUDIO_LOOKBACK_100NS: i64 = 250_000; // 25 ms behind real time so WASAPI packets have arrived
const INITIAL_GPU_SLOTS: usize = 6;
const MAX_GPU_SLOTS: usize = 24;
const REPLAY_MAX_BYTES: usize = 512 * 1024 * 1024;

/// One copy per recording-time bucket, even on Windows versions without MinUpdateInterval.
/// Fixed buckets tolerate delivery jitter without accidentally halving the recording rate.
struct FrameLimiter {
    fps: u32,
    origin: Option<i64>,
    last_bucket: i128,
}

impl FrameLimiter {
    fn new(fps: u32) -> Self { Self { fps: fps.clamp(1, 240), origin: None, last_bucket: -1 } }

    fn allow(&mut self, timestamp: i64) -> bool {
        let origin = *self.origin.get_or_insert(timestamp);
        if timestamp < origin {
            self.origin = Some(timestamp);
            self.last_bucket = -1;
        }
        let elapsed = timestamp as i128 - self.origin.unwrap() as i128;
        // Center buckets around nominal capture times so small timestamp jitter does not
        // move every other 60 Hz frame into the preceding bucket. Startup can admit one
        // extra frame; there is no accumulating rate overshoot.
        let bucket = (elapsed * self.fps as i128 + 5_000_000) / 10_000_000;
        if bucket <= self.last_bucket { return false; }
        self.last_bucket = bucket;
        true
    }
}

/// What to capture without holding WinRT types across threads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureTarget {
    Monitor(usize),
    Window(usize),
}

/// Handle to stop a running capture session cleanly.
pub struct CaptureControl {
    stop: Arc<AtomicBool>,
    notify: Arc<Condvar>,
    state: Arc<Mutex<SharedFrames>>,
    thread: Option<JoinHandle<()>>,
}

impl CaptureControl {
    pub fn is_finished(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || self.thread.as_ref().is_none_or(|t| t.is_finished())
    }

    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        let _guard = self.state.lock().unwrap();
        self.notify.notify_all();
    }

    pub fn stop(mut self) -> Result<(), Err> {
        self.request_stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        Ok(())
    }
}

impl Drop for CaptureControl {
    fn drop(&mut self) {
        self.request_stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct SharedFrames {
    perf: Arc<crate::perf::PerfShared>,
    dims: (u32, u32),
    slots: Vec<ID3D11Texture2D>,
    latest: Option<usize>,
    enc_in_use: Option<usize>,
    seq: u64,
    first_frame_qpc: Option<i64>,
    latest_qpc: i64,
    encoded_seq: u64,
    limiter: FrameLimiter,
    counters: CaptureCounters,
}

impl SharedFrames {
    fn new(perf: Arc<crate::perf::PerfShared>, dims: (u32, u32), fps: u32) -> Self {
        Self {
            perf,
            dims,
            slots: Vec::new(),
            latest: None,
            enc_in_use: None,
            seq: 0,
            first_frame_qpc: None,
            latest_qpc: 0,
            encoded_seq: 0,
            limiter: FrameLimiter::new(fps),
            counters: CaptureCounters::default(),
        }
    }
}

fn create_gpu_texture(gpu: &MfGpu, w: u32, h: u32) -> Result<ID3D11Texture2D, Err> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex))? };
    Ok(tex.ok_or("CreateTexture2D returned None")?)
}

fn create_gpu_slots(gpu: &MfGpu, w: u32, h: u32) -> Result<Vec<ID3D11Texture2D>, Err> {
    (0..INITIAL_GPU_SLOTS)
        .map(|_| create_gpu_texture(gpu, w, h))
        .collect()
}

struct LetterboxSlot {
    tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    cleared_for: Option<(u32, u32)>,
}

struct LetterboxPool {
    dims: (u32, u32),
    slots: Vec<LetterboxSlot>,
}

impl LetterboxPool {
    fn new(dims: (u32, u32)) -> Self {
        Self { dims, slots: Vec::new() }
    }

    fn copy_frame(
        &mut self,
        gpu: &MfGpu,
        src: &ID3D11Texture2D,
        src_dims: (u32, u32),
    ) -> Result<ID3D11Texture2D, Err> {
        let idx = if let Some(i) = (0..self.slots.len()).find(|&i| com_ref_count(&self.slots[i].tex) == 1) {
            i
        } else if self.slots.len() < MAX_GPU_SLOTS {
            let tex = create_gpu_texture(gpu, self.dims.0, self.dims.1)?;
            let mut rtv = None;
            unsafe { gpu.device.CreateRenderTargetView(&tex, None, Some(&mut rtv))? };
            let rtv = rtv.ok_or("CreateRenderTargetView returned None")?;
            self.slots.push(LetterboxSlot { tex, rtv, cleared_for: None });
            self.slots.len() - 1
        } else {
            0
        };
        let slot = &mut self.slots[idx];
        if slot.cleared_for != Some(src_dims) {
            unsafe {
                gpu.context.ClearRenderTargetView(&slot.rtv, &[0.0, 0.0, 0.0, 1.0]);
            }
            slot.cleared_for = Some(src_dims);
        }
        let cw = src_dims.0.min(self.dims.0);
        let ch = src_dims.1.min(self.dims.1);
        if cw > 0 && ch > 0 {
            let copy_box = D3D11_BOX { left: 0, top: 0, front: 0, right: cw, bottom: ch, back: 1 };
            unsafe {
                gpu.context.CopySubresourceRegion(&slot.tex, 0, 0, 0, 0, src, 0, Some(&copy_box));
            }
        }
        unsafe {
            gpu.context.Flush();
        }
        Ok(slot.tex.clone())
    }
}

/// COM refcount of `tex` (1 when only `SharedFrames` holds it; >1 while MF holds an `IMFSample`).
fn com_ref_count(tex: &ID3D11Texture2D) -> u32 {
    let unk: IUnknown = tex.cast().expect("IUnknown");
    unsafe {
        let _ = (Interface::vtable(&unk).AddRef)(unk.as_raw());
        // `cast` itself owns one extra reference until `unk` drops on return.
        (Interface::vtable(&unk).Release)(unk.as_raw()).saturating_sub(1)
    }
}

fn free_gpu_slot(st: &SharedFrames) -> Option<usize> {
    (0..st.slots.len()).find(|&i| {
        Some(i) != st.latest && Some(i) != st.enc_in_use && com_ref_count(&st.slots[i]) == 1
    })
}

/// Create the WGC capture item for a target. Failures name the exact
/// interop call and its HRESULT so the detection diagnostic can tell
/// "detected but not capturable" apart from "not detected".
pub(crate) fn create_capture_item(target: CaptureTarget) -> Result<GraphicsCaptureItem, Err> {
    let interop: IGraphicsCaptureItemInterop =
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(|e| {
            format!(
                "GraphicsCaptureItem factory failed: HRESULT 0x{:08X} ({e})",
                e.code().0 as u32
            )
        })?;
    let (operation, item) = match target {
        CaptureTarget::Monitor(h) => (
            "CreateForMonitor",
            unsafe { interop.CreateForMonitor(HMONITOR(h as *mut _)) },
        ),
        CaptureTarget::Window(h) => (
            "CreateForWindow",
            unsafe { interop.CreateForWindow(HWND(h as *mut _)) },
        ),
    };
    item.map_err(|e| {
        format!(
            "{operation} failed: HRESULT 0x{:08X} ({e})",
            e.code().0 as u32
        )
        .into()
    })
}

fn target_process_id(target: CaptureTarget) -> Option<u32> {
    match target {
        CaptureTarget::Monitor(_) => None,
        CaptureTarget::Window(handle) => {
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(HWND(handle as *mut _), Some(&mut pid)); }
            (pid != 0).then_some(pid)
        }
    }
}

fn target_is_available(target: CaptureTarget, owner_pid: Option<u32>) -> bool {
    match target {
        CaptureTarget::Monitor(handle) => {
            let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            unsafe { GetMonitorInfoW(HMONITOR(handle as *mut _), &mut info).as_bool() }
        }
        CaptureTarget::Window(handle) => {
            let hwnd = HWND(handle as *mut _);
            (unsafe { IsWindow(Some(hwnd)).as_bool() && !IsIconic(hwnd).as_bool() })
                && owner_pid.is_some() && target_process_id(target) == owner_pid
        }
    }
}

fn open_replay_encoder(
    gpu: &MfGpu, replay: Arc<Mutex<RingBuffer>>, input: (u32, u32), height: u32, fps: u32,
    quality: encore_common::RecordingQuality, display: Option<(u32, u32)>, stretch: bool,
    perf: Arc<crate::perf::PerfShared>,
) -> Result<ReplayEncoder, Err> {
    let output = encore_common::output_dimensions(input.0, input.1, height, display, stretch);
    if output != encore_common::scale_dimensions(input.0, input.1, height) {
        eprintln!(
            "stretched resolution: frame {}x{} on display {:?} -> encoding {}x{}",
            input.0, input.1, display, output.0, output.1
        );
    }
    ReplayEncoder::open(gpu, replay, input, output, fps, encore_common::target_bitrate(output.0, output.1, fps, quality), perf)
}

/// Display size + whether the target window fills it, for stretched
/// resolution detection. A fullscreen game at 1280x960 on a
/// 1920x1080 monitor is stretched by the GPU; the capture frame is
/// 4:3 while the player sees 16:9.
fn display_stretch_info(target: CaptureTarget) -> (Option<(u32, u32)>, bool) {
    unsafe {
        let monitor = match target {
            CaptureTarget::Monitor(handle) => HMONITOR(handle as *mut _),
            CaptureTarget::Window(handle) => {
                windows::Win32::Graphics::Gdi::MonitorFromWindow(
                    HWND(handle as *mut _),
                    windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONEAREST,
                )
            }
        };
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return (None, false);
        }
        let rect = info.rcMonitor;
        let display = ((rect.right - rect.left).max(0) as u32, (rect.bottom - rect.top).max(0) as u32);
        let fills = match target {
            CaptureTarget::Monitor(_) => true,
            CaptureTarget::Window(handle) => {
                let mut wr = windows::Win32::Foundation::RECT::default();
                windows::Win32::UI::WindowsAndMessaging::GetWindowRect(HWND(handle as *mut _), &mut wr).is_ok()
                    && wr.left <= rect.left + 2
                    && wr.top <= rect.top + 2
                    && wr.right >= rect.right - 2
                    && wr.bottom >= rect.bottom - 2
            }
        };
        (Some(display), fills)
    }
}

/// Whether this capture should stretch to the display aspect under
/// the configured mode.
fn stretch_active(cfg: &Config, target: CaptureTarget) -> (Option<(u32, u32)>, bool) {
    let (display, fills) = display_stretch_info(target);
    let stretch = match cfg.stretch_mode {
        encore_common::StretchMode::Always => display.is_some(),
        encore_common::StretchMode::Auto => fills,
        encore_common::StretchMode::Never => false,
    };
    (display, stretch)
}

/// Map one resolved routing spec to the WASAPI source the recorder
/// spawns. The routing itself is decided by
/// [`plan_audio_sources`], the same value that is logged and written
/// into saved clips.
fn spec_to_source(spec: &AudioSourceSpec) -> audio::AudioSource {
    match spec {
        AudioSourceSpec::Process { pid } => audio::AudioSource::Process(*pid),
        AudioSourceSpec::Application { exe } => audio::AudioSource::Application(exe.clone()),
        AudioSourceSpec::LoopbackDevice { device } => {
            audio::AudioSource::Device(audio::AudioSourceKind::Loopback, device.clone())
        }
        AudioSourceSpec::CaptureDevice { device } => {
            audio::AudioSource::Device(audio::AudioSourceKind::Capture, device.clone())
        }
    }
}

fn routing_target_kind(target: CaptureTarget) -> RoutingTargetKind {
    match target {
        CaptureTarget::Monitor(_) => RoutingTargetKind::Monitor,
        CaptureTarget::Window(_) => RoutingTargetKind::Window,
    }
}

/// The game process this session can trust for a process primary:
/// the capture window's owner, else (monitor capture in
/// Applications mode) a listed game in the foreground, else the
/// configured `game_application` while it is running. `None` means
/// the planner falls back to the labelled System primary.
fn known_game_process(
    cfg: &Config,
    target: CaptureTarget,
    owner_pid: Option<u32>,
) -> Option<KnownGameProcess> {
    match target {
        CaptureTarget::Window(_) => owner_pid.map(|pid| KnownGameProcess {
            pid: Some(pid),
            exe: None,
            source: "window_owner".into(),
        }),
        CaptureTarget::Monitor(_) => {
            if cfg.audio_mode != AudioMode::Applications || !cfg.game_audio_enabled {
                return None;
            }
            if let Some((pid, exe)) = crate::target::foreground_game_process(cfg) {
                return Some(KnownGameProcess {
                    pid: Some(pid),
                    exe: Some(exe),
                    source: "foreground".into(),
                });
            }
            let exe = cfg
                .game_application
                .as_deref()
                .filter(|exe| encore_common::processes::valid_executable(exe))?;
            encore_common::processes::application_root(
                &encore_common::processes::snapshot(),
                exe,
                None,
            )
            .map(|_| KnownGameProcess {
                pid: None,
                exe: Some(exe.to_string()),
                source: "game_application".into(),
            })
        }
    }
}

/// Resolve a configured output setting to the actual device name it
/// selects, mirroring `audio::find_device`: empty/`default` follows
/// the Windows default, otherwise an exact name wins over a partial
/// match. `None` when nothing matches (device unplugged).
fn resolve_output_name(
    outputs: &[encore_common::ipc::AudioDeviceInfo],
    want: Option<&str>,
) -> Option<String> {
    match want {
        Some(w) if !w.is_empty() && !w.eq_ignore_ascii_case("default") => outputs
            .iter()
            .find(|device| device.name.eq_ignore_ascii_case(w))
            .or_else(|| {
                outputs
                    .iter()
                    .find(|device| device.name.to_lowercase().contains(&w.to_lowercase()))
            })
            .map(|device| device.name.clone()),
        _ => outputs
            .iter()
            .find(|device| device.is_default)
            .map(|device| device.name.clone()),
    }
}

fn output_setting_enabled(device: &Option<String>) -> bool {
    device
        .as_deref()
        .is_some_and(|d| !d.is_empty() && !d.eq_ignore_ascii_case("off"))
}

/// Build the planner inputs for a target exactly as a live session
/// would: known-game resolution plus device-name resolution. Shared
/// by `run_session` and by the diagnostic's planned-routing
/// fallback, so the plan shown without a session is the plan a
/// session would execute.
pub(crate) fn plan_inputs_for_session(
    cfg: &Config,
    target: CaptureTarget,
    target_name: Option<String>,
    session_kind: SessionKind,
    chat_off_from_profile: bool,
) -> AudioPlanInputs {
    let mut plan_inputs = AudioPlanInputs::from_config(
        cfg,
        routing_target_kind(target),
        target_name,
        session_kind,
        chat_off_from_profile,
    );
    plan_inputs.known_game = known_game_process(cfg, target, target_process_id(target));
    if cfg.audio_mode == AudioMode::Devices {
        if cfg.audio_device.as_deref() == Some("sonar") {
            plan_inputs.sonar_outputs = audio::sonar_system_outputs(cfg.chat_device.as_deref());
        }
        let outputs: Vec<_> = audio::list_devices()
            .into_iter()
            .filter(|device| device.kind == encore_common::ipc::AudioDeviceKind::Output)
            .collect();
        // The primary device defaults to the Windows default output;
        // only an explicit "off" disables it.
        let primary_off = cfg
            .audio_device
            .as_deref()
            .is_some_and(|device| device.eq_ignore_ascii_case("off"));
        if cfg.audio_device.as_deref() != Some("sonar") && !primary_off {
            plan_inputs.resolved_primary_output =
                resolve_output_name(&outputs, cfg.audio_device.as_deref());
        }
        if output_setting_enabled(&cfg.chat_device) {
            plan_inputs.resolved_chat_output =
                resolve_output_name(&outputs, cfg.chat_device.as_deref());
        }
    }
    plan_inputs
}

fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn spawn_audio_track(
    source: audio::AudioSource,
    track: usize,
    label: &'static str,
    stop: &Arc<AtomicBool>,
    status: &Arc<Mutex<RecorderStatus>>,
    screen: bool,
) -> (Receiver<AudioChunk>, JoinHandle<()>) {
    let (tx, rx) = mpsc::sync_channel(32);
    let stop_c = stop.clone();
    let status = status.clone();
    let h = thread::spawn(move || {
        let warning = |message: Option<String>| {
            let mut status = status.lock().unwrap();
            let warnings = if screen { &mut status.screen_recording.audio_warnings } else { &mut status.audio_warnings };
            if warnings[track] != message {
                if let Some(message) = &message { eprintln!("audio: {message}"); }
                warnings[track] = message;
            }
        };
        match source {
            audio::AudioSource::Device(kind, want) => {
                if let Err(e) = audio::run(kind, label, tx, want, stop_c, &warning) {
                    warning(Some(format!("{label} audio device is unavailable; this track is silent. Check Settings. ({e})")));
                }
            }
            application => audio::run_application(application, track, tx, stop_c, warning),
        }
    });
    (rx, h)
}

enum CapturePurpose {
    Replay { game: Option<String>, save: Arc<AtomicBool> },
    Screen(ScreenSession),
}

struct ReplaySession {
    buffer: Arc<Mutex<RingBuffer>>,
    saver: SaveWorker,
    save: Arc<AtomicBool>,
    game: Option<String>,
}

struct AudioInput {
    receiver: Receiver<AudioChunk>,
    timeline: AudioTimeline,
}

fn render_audio_track(inputs: &mut [AudioInput], start: u64, end: u64, output_count: usize) -> Vec<u8> {
    let mut sources = inputs.iter_mut().map(|input| {
        input.timeline.advance_to(start as i64);
        input.timeline.pop_samples((end - start) as usize)
    });
    let output_bytes = output_count * audio::BYTES_PER_FRAME;
    let Some(mut pcm) = sources.next() else { return vec![0; output_bytes]; };
    for source in sources {
        for (sample, extra) in pcm.chunks_exact_mut(2).zip(source.chunks_exact(2)) {
            let total = i16::from_le_bytes([sample[0], sample[1]]).saturating_add(i16::from_le_bytes([extra[0], extra[1]]));
            sample.copy_from_slice(&total.to_le_bytes());
        }
    }
    if pcm.len() > output_bytes {
        pcm.truncate(output_bytes);
    } else if pcm.len() < output_bytes {
        // Repeat the last frame to cover a one-frame phase difference
        // between the global and local sample clocks; an empty buffer
        // (not reachable with today's frame math) pads with silence
        // instead of underflowing the subtraction.
        if pcm.len() >= audio::BYTES_PER_FRAME {
            let last_frame = pcm.len() - audio::BYTES_PER_FRAME;
            pcm.extend_from_within(last_frame..);
        }
        pcm.resize(output_bytes, 0);
    }
    pcm
}

enum CaptureWriter {
    Replay(ReplayEncoder),
    Screen(SampleWriter),
}

impl CaptureWriter {
    fn samples(&self) -> &SampleWriter {
        match self {
            Self::Replay(writer) => writer.samples(),
            Self::Screen(writer) => writer,
        }
    }
}

struct WindowsFrames {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame: i64,
    closed: Option<i64>,
}

impl Drop for WindowsFrames {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.frame);
        if let Some(token) = self.closed { let _ = self.item.RemoveClosed(token); }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[allow(clippy::too_many_arguments)]
fn start_windows_capture(
    item: GraphicsCaptureItem, init_size: SizeInt32, gpu: &Arc<MfGpu>, fps: u32,
    stop: &Arc<AtomicBool>, shared: &Arc<Mutex<SharedFrames>>, notify: &Arc<Condvar>,
) -> Result<WindowsFrames, Err> {
    // Bound capture delivery to the recording rate where Windows supports it.
    let pool = match Direct3D11CaptureFramePool::CreateFreeThreaded(
        &gpu.winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        3,
        init_size,
    ) {
        Ok(p) => p,
        Err(e) => {
            return Err(format!("Could not create the Windows capture frame pool: {e}").into());
        }
    };
    let session = match pool.CreateCaptureSession(&item) {
        Ok(s) => s,
        Err(e) => {
            let _ = pool.Close();
            return Err(format!("Could not create the Windows capture session: {e}").into());
        }
    };
    // Windows retains the indicator when borderless capture permission is unavailable.
    let _ = session.SetIsBorderRequired(false);
    match session.SetMinUpdateInterval(TimeSpan { Duration: 10_000_000 / fps as i64 }) {
        Ok(()) => println!("WGC capture interval set to {fps} fps; software copy limiter enabled."),
        Err(e) => println!("WGC interval unavailable ({e}); using software copy limiter at {fps} fps."),
    }

    let closed_tok = item
        .Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new({
            let stop = stop.clone();
            let shared = shared.clone();
            let notify = notify.clone();
            move |_, _| {
                stop.store(true, Ordering::Relaxed);
                let _g = shared.lock().unwrap();
                notify.notify_all();
                Ok(())
            }
        }))
        .ok();

    let pool_w = Arc::new(AtomicI32::new(init_size.Width));
    let pool_h = Arc::new(AtomicI32::new(init_size.Height));
    // Do not let overlapping event callbacks reserve/copy the same slot or race a resize.
    let callback_gate = Arc::new(Mutex::new(()));
    let frame_tok = pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new({
        let gpu = gpu.clone();
        let shared = shared.clone();
        let notify = notify.clone();
        let pool_ref = pool.clone();
        let stop = stop.clone();
        let pool_w = pool_w.clone();
        let pool_h = pool_h.clone();
        let callback_gate = callback_gate.clone();
        move |p_arg, _| {
            if stop.load(Ordering::Relaxed) {
                return Ok(());
            }
            let Ok(_callback) = callback_gate.try_lock() else { return Ok(()) };
            let cb_t0 = Instant::now();
            let Some(p) = p_arg.as_ref() else { return Ok(()) };
            // Drain to newest available frame if more than one queued.
            let mut latest_frame = None;
            let mut received = 0u64;
            while let Ok(f) = p.TryGetNextFrame() {
                received += 1;
                if let Some(old) = latest_frame.replace(f) {
                    let _ = old.Close();
                }
            }
            let Some(f) = latest_frame else { return Ok(()) };
            {
                let mut st = shared.lock().unwrap();
                st.counters.received += received;
                st.counters.drained += received.saturating_sub(1);
            }

            let csize = f.ContentSize()?;
            if csize.Width != pool_w.load(Ordering::Relaxed) || csize.Height != pool_h.load(Ordering::Relaxed) {
                let _ = f.Close();
                if csize.Width >= 2 && csize.Height >= 2 {
                    pool_ref.Recreate(
                        &gpu.winrt_device,
                        DirectXPixelFormat::B8G8R8A8UIntNormalized,
                        3,
                        csize,
                    )?;
                    pool_w.store(csize.Width, Ordering::Relaxed);
                    pool_h.store(csize.Height, Ordering::Relaxed);
                }
                return Ok(());
            }

            let even = ((csize.Width as u32) & !1, (csize.Height as u32) & !1);
            if even.0 == 0 || even.1 == 0 {
                let _ = f.Close();
                return Ok(());
            }

            let now_qpc = clock::qpc_100ns();
            let frame_qpc = f
                .SystemRelativeTime()
                .ok()
                .map(|t| t.Duration)
                .filter(|&t| (now_qpc - t).abs() < 5_000_000)
                .unwrap_or(now_qpc);

            let copied = copy_capture_frame(&gpu, &shared, &notify, fps, || {
                let surf = f.Surface()?;
                let access: IDirect3DDxgiInterfaceAccess = surf.cast()?;
                unsafe { access.GetInterface() }
            }, even, frame_qpc, cb_t0);
            let _ = f.Close();
            copied
        }
    }));

    if let Err(e) = &frame_tok {
        if let Some(tok) = closed_tok { let _ = item.RemoveClosed(tok); }
        let _ = session.Close();
        let _ = pool.Close();
        return Err(format!("Could not subscribe to Windows capture frames: {e}").into());
    }

    if let Err(e) = session.StartCapture() {
        if let Ok(tok) = frame_tok {
            let _ = pool.RemoveFrameArrived(tok);
        }
        if let Some(tok) = closed_tok {
            let _ = item.RemoveClosed(tok);
        }
        let _ = session.Close();
        let _ = pool.Close();
        return Err(format!("Could not start Windows capture: {e}").into());
    }

    Ok(WindowsFrames { item, pool, session, frame: frame_tok?, closed: closed_tok })
}

#[allow(clippy::too_many_arguments)]
fn copy_capture_frame(
    gpu: &MfGpu, shared: &Mutex<SharedFrames>, notify: &Condvar, fps: u32,
    source: impl FnOnce() -> windows::core::Result<ID3D11Texture2D>, even: (u32, u32), frame_qpc: i64, cb_t0: Instant,
) -> windows::core::Result<()> {
    let (slot, dst_tex) = {
        let mut st = shared.lock().unwrap();
        if st.dims != even || st.slots.is_empty() {
            if let Ok(new_slots) = create_gpu_slots(&gpu, even.0, even.1) {
                st.slots = new_slots;
                st.dims = even;
                st.latest = None;
                st.enc_in_use = None;
                st.limiter = FrameLimiter::new(fps);
            } else {
                return Ok(());
            }
        }
        if !st.limiter.allow(frame_qpc) {
            st.counters.throttled += 1;
            return Ok(());
        }
        let slot = match free_gpu_slot(&st) {
            Some(i) => i,
            None if st.slots.len() < MAX_GPU_SLOTS => {
                if let Ok(extra) = create_gpu_texture(&gpu, even.0, even.1) {
                    st.slots.push(extra);
                    st.slots.len() - 1
                } else {
                    st.counters.busy_drops += 1;
                    st.perf.add_dropped(1);
                    return Ok(());
                }
            }
            None => {
                st.counters.busy_drops += 1;
                st.perf.add_dropped(1);
                return Ok(());
            }
        };
        let dst = st.slots[slot].clone();
        (slot, dst)
    };

    let src_tex = source()?;
    let mut src_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { src_tex.GetDesc(&mut src_desc) };
    let cw = even.0.min(src_desc.Width);
    let ch = even.1.min(src_desc.Height);
    if cw == 0 || ch == 0 {
        return Ok(());
    }
    let copy_box = D3D11_BOX { left: 0, top: 0, front: 0, right: cw, bottom: ch, back: 1 };
    unsafe {
        gpu.context.CopySubresourceRegion(&dst_tex, 0, 0, 0, 0, &src_tex, 0, Some(&copy_box));
        gpu.context.Flush();
    }

    let cb_ns = cb_t0.elapsed().as_nanos() as u64;
    {
        let mut st = shared.lock().unwrap();
        if st.dims == even {
            if st.seq > st.encoded_seq {
                st.counters.superseded += 1;
                st.perf.add_dropped(1);
            }
            st.latest = Some(slot);
            st.seq += 1;
            st.latest_qpc = frame_qpc;
            st.counters.copied += 1;
            if st.first_frame_qpc.is_none() {
                st.first_frame_qpc = Some(frame_qpc);
            }
            st.counters.copy_callback_ns += cb_ns;
            st.counters.copy_callback_max_ns = st.counters.copy_callback_max_ns.max(cb_ns);
        }
        notify.notify_one();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_session(
    perf: Arc<crate::perf::PerfShared>,
    target: CaptureTarget,
    purpose: CapturePurpose,
    cfg: Config,
    chat_off_from_profile: bool,
    stop: Arc<AtomicBool>,
    shared: Arc<Mutex<SharedFrames>>,
    notify: Arc<Condvar>,
    status: Arc<Mutex<RecorderStatus>>,
    notifier: SaveNotifier,
) -> Result<Option<SavedRecording>, Err> {
    if stop.load(Ordering::Relaxed) { return Ok(None); }
    encoder::ensure_com_mta();
    let owner_pid = target_process_id(target);
    if !target_is_available(target, owner_pid) {
        return Err("The capture source is unavailable".into());
    }
    // Resolve the audio routing once: the same value spawns the WASAPI
    // sources below, lands in the status/diagnostic log, and is
    // written into every clip this session saves.
    let (session_kind, target_name) = match &purpose {
        CapturePurpose::Replay { game, .. } => (
            SessionKind::Replay,
            match target {
                CaptureTarget::Monitor(_) => Some("Primary display".to_string()),
                CaptureTarget::Window(_) => game.clone(),
            },
        ),
        CapturePurpose::Screen(_) => (
            SessionKind::ScreenRecording,
            status.lock().unwrap().screen_recording.target.clone(),
        ),
    };
    let plan_inputs = plan_inputs_for_session(
        &cfg,
        target,
        target_name,
        session_kind,
        chat_off_from_profile,
    );
    let mut routing = plan_audio_sources(&plan_inputs);
    routing.started_unix_ms = unix_ms_now();
    let gpu = Arc::new(MfGpu::new().map_err(|e| format!("GPU/MF initialization failed: {e}"))?);
    let item = match create_capture_item(target) {
        Ok(item) => {
            status.lock().unwrap().last_capture_error = None;
            item
        }
        Err(e) => {
            let message = format!("Could not create the Windows capture source: {e}");
            status.lock().unwrap().last_capture_error = Some(message.clone());
            return Err(message.into());
        }
    };
    let init_size = item.Size()?;
    if init_size.Width < 2 || init_size.Height < 2 {
        return Err("The capture source has no visible area".into());
    }
    let init_dims = ((init_size.Width as u32) & !1, (init_size.Height as u32) & !1);
    {
        let mut st = shared.lock().unwrap();
        st.dims = init_dims;
    }

    let fps = cfg.fps.clamp(1, 240);
    let (screen, replay, writer) = match purpose {
        CapturePurpose::Replay { game, save } => {
            let buffer = Arc::new(Mutex::new(RingBuffer::new(Duration::from_secs(cfg.buffer_secs.max(1) as u64), REPLAY_MAX_BYTES)));
            let writer = open_replay_encoder(&gpu, buffer.clone(), init_dims, cfg.height, fps, cfg.quality, stretch_active(&cfg, target).0, stretch_active(&cfg, target).1, perf.clone())
                .map_err(|error| format!("RAM replay encoder initialization failed: {error}"))?;
            let out = encore_common::output_dimensions(init_dims.0, init_dims.1, cfg.height, stretch_active(&cfg, target).0, stretch_active(&cfg, target).1);
            perf.set_session(buffer.clone(), encoder::encoder_display_name_for(&gpu.device).to_string(), out.0, out.1);
            let saver = SaveWorker::new(gpu.clone(), game.clone(), routing.clone(), status.clone(), notifier);
            (None, Some(ReplaySession { buffer, saver, save, game }), CaptureWriter::Replay(writer))
        }
        CapturePurpose::Screen(session) => {
            status.lock().unwrap().screen_recording.capture_method = Some("Windows Graphics Capture".into());
            let file = RecordingFile::new(&cfg.clips_dir, target, &cfg.clip_filename_pattern)?;
            let writer = file.open(&gpu, init_dims, cfg.height, fps, cfg.quality)?;
            (Some((session, file)), None, CaptureWriter::Screen(writer))
        }
    };
    let mut active = Some(writer);
    let mut active_dims = init_dims;

    let windows_frames = start_windows_capture(item, init_size, &gpu, fps, &stop, &shared, &notify)?;

    // Route sources into the same three tracks for replay clips and full recordings.
    let audio_stop = Arc::new(AtomicBool::new(false));
    let mut audio_rxs: [Vec<Receiver<AudioChunk>>; 3] = std::array::from_fn(|_| Vec::new());
    let mut audio_threads: Vec<JoinHandle<()>> = Vec::new();

    if screen.is_none() { status.lock().unwrap().audio_warnings = Default::default(); }
    {
        let mut status = status.lock().unwrap();
        if screen.is_some() {
            status.screen_recording.audio_routing = Some(routing.clone());
        } else {
            status.audio_routing = Some(routing.clone());
        }
    }
    eprintln!(
        "[audio-routing] {}",
        serde_json::to_string(&routing).unwrap_or_default()
    );
    {
        let mut warnings: [Option<String>; 3] = Default::default();
        let pt = cfg.language == encore_common::Language::PtBr;
        if routing.tracks[0].reason.as_deref() == Some("sonar_outputs_unavailable") {
            warnings[0] = Some(if pt {
                "Os canais de reprodução do Sonar estão indisponíveis. Verifique o Sonar ou escolha um dispositivo de reprodução nas Configurações.".into()
            } else {
                "Sonar playback channels are unavailable. Check Sonar or choose a playback device in Settings.".into()
            });
        }
        if routing.tracks[1].reason.as_deref() == Some("chat_same_output_as_primary") {
            warnings[1] = Some(if pt {
                "Faixa separada de chat desligada: o chat usa a mesma saída da primeira faixa, então já é gravado nela. Direcione o chat para outra saída para separar.".into()
            } else {
                "Separate chat track is off: chat uses the same output as the first track, so it is already recorded there. Route chat to a different output to separate it.".into()
            });
        }
        // Caution suppression (unknown containment) must not be
        // silent: chat that does not use the Windows default output
        // is missing from this clip entirely.
        if routing.tracks[1].reason.as_deref() == Some("chat_off_fullscreen_monitor")
            && routing.chat_containment == "unknown"
        {
            warnings[1] = Some(if pt {
                "Chat separado desligado por cautela: sem um jogo conhecido, não dá pra saber se o chat já está na faixa Sistema. Se ele não sai pela saída padrão do Windows, pode ficar fora do clip. Para separar, capture a janela do jogo ou direcione o chat para a saída padrão.".into()
            } else {
                "Separate chat track is off by caution: without a known game, the app cannot tell whether chat is already in the System track. If chat does not use the Windows default output, it may be missing from the clip. To separate it, capture the game window or route chat to the default output.".into()
            });
        }
        if warnings.iter().any(Option::is_some) {
            let mut status = status.lock().unwrap();
            if screen.is_some() {
                status.screen_recording.audio_warnings = warnings;
            } else {
                status.audio_warnings = warnings;
            }
        }
    }
    let labels = [routing.primary_role().title(), "Chat", "Microphone"];
    for track in &routing.tracks {
        for spec in &track.sources {
            let (rx, thread) = spawn_audio_track(
                spec_to_source(spec),
                track.index,
                labels[track.index],
                &audio_stop,
                &status,
                screen.is_some(),
            );
            audio_rxs[track.index].push(rx);
            audio_threads.push(thread);
        }
    }

    // Wait for Frame 0
    let mut interruption = None;
    let t0_100ns = {
        let mut st = shared.lock().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while st.latest.is_none() && !stop.load(Ordering::Relaxed) {
            st = notify.wait_timeout(st, Duration::from_millis(250)).unwrap().0;
            if !target_is_available(target, owner_pid) {
                interruption = Some("The capture source became unavailable".into());
                stop.store(true, Ordering::Relaxed);
            }
            if screen.is_some() && Instant::now() >= deadline && st.latest.is_none() && !stop.load(Ordering::Relaxed) {
                interruption = Some("Windows did not deliver any screen frames".into());
                stop.store(true, Ordering::Relaxed);
            }
        }
        st.first_frame_qpc.unwrap_or_else(clock::qpc_100ns)
    };

    let mut recorded_frame = false;
    if !stop.load(Ordering::Relaxed) {
        let mut audio_inputs = audio_rxs.map(|receivers| receivers.into_iter().map(|receiver| AudioInput {
            receiver, timeline: AudioTimeline::new(t0_100ns),
        }).collect::<Vec<_>>());
        let timer = HighResTimer::new();
        let mut stats = Stats::from_env();

        let mut global_idx: u64 = 0;
        let mut local_idx: u64 = 0;
        let mut last_seq: u64 = 0;
        let mut next_target_check = Instant::now();
        let mut next_meter_update = Instant::now();
        let mut audio_peaks = [0; 3];
        let mut metering_active = false;
        let mut letterbox = LetterboxPool::new(active_dims);
        // Encoder stall watchdog: a hardware encoder that stops
        // accepting samples blocks WriteSample and freezes the whole
        // capture loop (testers reported the app hanging, one PC-wide).
        // Count slow submits; after a sustained stall, restart the
        // replay encoder epoch instead of hanging forever.
        let mut slow_writes: u32 = 0;
        let mut restart_encoder = false;
        // Throttled failure logging: an encoder that rejects every
        // sample used to write 4 log lines per frame (a tester log
        // reached 118 MB / 1M lines and the I/O itself stutters).
        // Log the first failure and every 500th, with the running total.
        let mut video_failures: u64 = 0;
        let mut audio_failures: u64 = 0;
        // Resize debounce: only restart the encoder epoch when the new
        // size has been stable for ~500 ms (windowed games flap dims
        // during alt-tab/resize and each restart clears the buffer).
        let mut pending_dims: Option<((u32, u32), Instant)> = None;

        // Hard-hang watchdog: the slow-write counter above only runs
        // after write_video returns, so a WriteSample that never
        // returns would still freeze the loop forever. A separate
        // thread watches a heartbeat the loop refreshes every tick;
        // if it goes stale, the recorder exits with code 75 and the
        // interface relaunches it (see lib.rs). The 1.5 s grace after
        // the first stale reading keeps OS sleep/wake from tripping it.
        let session_start = Instant::now();
        let heartbeat_ms = Arc::new(AtomicU64::new(0));
        let watchdog_done = Arc::new(AtomicBool::new(false));
        {
            let heartbeat_ms = heartbeat_ms.clone();
            let watchdog_done = watchdog_done.clone();
            thread::spawn(move || {
                let mut stale_since: Option<Instant> = None;
                while !watchdog_done.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(500));
                    let age_ms = (session_start.elapsed().as_millis() as u64)
                        .saturating_sub(heartbeat_ms.load(Ordering::Relaxed));
                    if age_ms > 5_000 {
                        match stale_since {
                            None => stale_since = Some(Instant::now()),
                            Some(since) if since.elapsed() > Duration::from_millis(1_500) => {
                                eprintln!("capture loop heartbeat stale for {age_ms} ms; exiting for watchdog restart");
                                std::process::exit(75);
                            }
                            _ => {}
                        }
                    } else {
                        stale_since = None;
                    }
                }
            });
        }
        // Manual watchdog test: CLIPAAE_SIMULATE_ENCODER_STALL=1 makes
        // the loop sleep 8 s once, ~5 s into the session.
        let simulate_stall = std::env::var_os("CLIPAAE_SIMULATE_ENCODER_STALL").is_some();
        let mut stall_simulated = false;

        while !stop.load(Ordering::Relaxed) {
            heartbeat_ms.store(session_start.elapsed().as_millis() as u64, Ordering::Relaxed);
            // Closed events are not delivered reliably on every Windows/driver combination.
            // Poll window lifetime independently, including before the very first frame.
            if Instant::now() >= next_target_check {
                next_target_check = Instant::now() + std::time::Duration::from_millis(250);
                if !target_is_available(target, owner_pid) {
                    interruption = Some("The capture source became unavailable".into());
                    stop.store(true, Ordering::Relaxed);
                    break;
                }
            }
            let window_end_100ns = t0_100ns + encoder::ticks_100ns(global_idx + 1, fps);
            let wakeup_100ns = window_end_100ns + AUDIO_LOOKBACK_100NS;
            timer.sleep_until_100ns(wakeup_100ns);
            if stop.load(Ordering::Relaxed) {
                break;
            }

            // Guard against large OS sleep / pause (>500 ms late): skip forward cleanly without a burst.
            let now = clock::qpc_100ns();
            if now - wakeup_100ns >= 10_000_000 / fps as i64 {
                if let Some(stats) = stats.as_mut() { stats.late_tick(); }
            }
            if now - wakeup_100ns > 5_000_000 {
                let behind_frames = (((now - wakeup_100ns) as i128 * fps as i128) / 10_000_000) as i64;
                if behind_frames > 0 {
                    global_idx += behind_frames as u64;
                }
            }

            for input in audio_inputs.iter_mut().flatten() {
                while let Ok(chunk) = input.receiver.try_recv() {
                    input.timeline.push(chunk);
                }
            }

            let capture_begin = encoder::audio_samples_at_frame(global_idx, fps);
            let capture_end = encoder::audio_samples_at_frame(global_idx + 1, fps);
            if screen.is_some() && status.lock().unwrap().screen_recording.state == ScreenRecordingState::Paused {
                for input in audio_inputs.iter_mut().flatten() { input.timeline.advance_to(capture_end as i64); }
                audio_peaks = [0; 3];
                global_idx += 1;
                continue;
            }

            let (slot, tex, cur_dims, seq, frame_qpc) = {
                let mut st = shared.lock().unwrap();
                let s = match st.latest {
                    Some(s) => s,
                    None => continue,
                };
                st.enc_in_use = Some(s);
                let tex = st.slots[s].clone();
                (s, tex, st.dims, st.seq, st.latest_qpc)
            };

            if restart_encoder {
                restart_encoder = false;
                slow_writes = 0;
                if let Some(replay) = &replay {
                    eprintln!("encoder stall watchdog: restarting replay encoder");
                    if let Some(CaptureWriter::Replay(writer)) = active.take() {
                        if let Err(error) = writer.finish() { eprintln!("draining stalled replay encoder: {error}"); }
                    }
                    replay.buffer.lock().unwrap().clear();
                    local_idx = 0;
                    match open_replay_encoder(&gpu, replay.buffer.clone(), active_dims, cfg.height, fps, cfg.quality, stretch_active(&cfg, target).0, stretch_active(&cfg, target).1, perf.clone()) {
                        Ok(writer) => {
                            active = Some(CaptureWriter::Replay(writer));
                            let out = encore_common::output_dimensions(active_dims.0, active_dims.1, cfg.height, stretch_active(&cfg, target).0, stretch_active(&cfg, target).1);
                            perf.set_session(replay.buffer.clone(), encoder::encoder_display_name_for(&gpu.device).to_string(), out.0, out.1);
                        }
                        Err(e) => {
                            interruption = Some(format!("Replay encoder restart failed after stall: {e}"));
                            break;
                        }
                    }
                }
            }

            // Drain the old epoch before clearing history. Pending saves still own their
            // immutable old-size snapshots and remain charged to this same memory budget.
            let dims_changed = if cur_dims != active_dims {
                match pending_dims {
                    Some((dims, since)) if dims == cur_dims => {
                        since.elapsed() >= Duration::from_millis(500)
                    }
                    _ => {
                        pending_dims = Some((cur_dims, Instant::now()));
                        false
                    }
                }
            } else {
                pending_dims = None;
                false
            };
            let encode_tex = if dims_changed {
                if let Some(replay) = &replay {
                    if let Some(CaptureWriter::Replay(writer)) = active.take() {
                        if let Err(error) = writer.finish() { eprintln!("draining replay encoder: {error}"); }
                    }
                    replay.buffer.lock().unwrap().clear();
                    active_dims = cur_dims;
                    local_idx = 0;
                    match open_replay_encoder(&gpu, replay.buffer.clone(), active_dims, cfg.height, fps, cfg.quality, stretch_active(&cfg, target).0, stretch_active(&cfg, target).1, perf.clone()) {
                        Ok(writer) => {
                            active = Some(CaptureWriter::Replay(writer));
                            let out = encore_common::output_dimensions(active_dims.0, active_dims.1, cfg.height, stretch_active(&cfg, target).0, stretch_active(&cfg, target).1);
                            perf.set_session(replay.buffer.clone(), encoder::encoder_display_name_for(&gpu.device).to_string(), out.0, out.1);
                        }
                        Err(e) => {
                            interruption = Some(format!("Replay encoder restart failed after resize: {e}"));
                            break;
                        }
                    }
                    tex
                } else {
                    match letterbox.copy_frame(&gpu, &tex, cur_dims) {
                        Ok(lb_tex) => lb_tex,
                        Err(e) => {
                            interruption = Some(format!("Could not prepare resized recording frame: {e}"));
                            break;
                        }
                    }
                }
            } else {
                tex
            };

            let s0 = encoder::audio_samples_at_frame(local_idx, fps);
            let s1 = encoder::audio_samples_at_frame(local_idx + 1, fps);
            let a_pts = encoder::ticks_100ns(s0, 48_000);
            let a_dur = encoder::ticks_100ns(s1, 48_000) - a_pts;
            let sample_count = (s1 - s0) as usize;
            let mut pcms: [Vec<u8>; 3] = std::array::from_fn(|t| render_audio_track(&mut audio_inputs[t], capture_begin, capture_end, sample_count));
            // Microphone capture gain (track 2 only), applied before the
            // meters and the encoder so both see the recorded level.
            encore_common::apply_gain_s16(&mut pcms[2], cfg.mic_gain_percent);
            if let Some((session, _)) = &screen {
                let requested = session.meters_requested(now);
                if requested {
                    for ((peak, pcm), inputs) in audio_peaks.iter_mut().zip(&pcms).zip(&audio_inputs) {
                        if inputs.is_empty() { continue; }
                        let new_peak = pcm.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs()).max().unwrap_or(0);
                        *peak = (*peak).max(new_peak);
                    }
                } else {
                    audio_peaks = [0; 3];
                }
                if (requested || metering_active) && Instant::now() >= next_meter_update {
                    let mut status = status.lock().unwrap();
                    if status.screen_recording.state != ScreenRecordingState::Paused {
                        status.screen_recording.audio_peaks = std::mem::take(&mut audio_peaks);
                    }
                    next_meter_update = Instant::now() + Duration::from_millis(100);
                    metering_active = requested;
                }
            }
            {
                let writer = active.as_ref().unwrap().samples();
                let v_pts = encoder::ticks_100ns(local_idx, fps);
                let v_dur = encoder::ticks_100ns(local_idx + 1, fps) - v_pts;
                if simulate_stall && !stall_simulated && global_idx > fps as u64 * 5 {
                    stall_simulated = true;
                    eprintln!("simulating an 8 s encoder stall (CLIPAAE_SIMULATE_ENCODER_STALL)");
                    thread::sleep(Duration::from_secs(8));
                }
                let submit_start = Instant::now();
                let frame_age = clock::qpc_100ns() - frame_qpc;
                let result = writer.write_video(&encode_tex, v_pts, v_dur);
                let submit_ms = submit_start.elapsed().as_millis();
                if submit_ms > 250 {
                    slow_writes += 1;
                    eprintln!("slow write_video submit: {submit_ms} ms (slow #{slow_writes})");
                    if submit_ms > 2000 || slow_writes >= 5 {
                        restart_encoder = true;
                    }
                } else if slow_writes > 0 {
                    slow_writes -= 1;
                }
                if let Some(stats) = stats.as_mut() {
                    stats.video(result.is_ok(), seq == last_seq, submit_start.elapsed().as_nanos(), frame_age);
                }
                if let Err(e) = result {
                    if screen.is_some() {
                        interruption = Some(format!("Could not write recording video: {e}"));
                        break;
                    }
                    video_failures += 1;
                    if video_failures == 1 || video_failures % 500 == 0 {
                        eprintln!("write_video failed ({video_failures} total): {e}");
                    }
                } else {
                    if !recorded_frame {
                        recorded_frame = true;
                        if let Some((session, _)) = &screen { session.recording(); }
                    }
                    last_seq = seq;
                    let mut st = shared.lock().unwrap();
                    st.encoded_seq = st.encoded_seq.max(seq);
                }
                for (t, pcm) in pcms.iter().enumerate() {
                    if let Err(e) = writer.write_audio(t, pcm, a_pts, a_dur) {
                        audio_failures += 1;
                        if audio_failures == 1 || audio_failures % 500 == 0 {
                            eprintln!("write_audio[{t}] failed ({audio_failures} total): {e}");
                        }
                        if screen.is_some() {
                            interruption = Some(format!("Could not write recording audio: {e}"));
                            break;
                        }
                        if let Some(stats) = stats.as_mut() { stats.audio_error(); }
                    }
                }
            }
            if interruption.is_some() { break; }

            {
                let mut st = shared.lock().unwrap();
                if st.enc_in_use == Some(slot) {
                    st.enc_in_use = None;
                }
            }

            global_idx += 1;
            local_idx += 1;

            if let Some(stats) = stats.as_mut() {
                if stats.due() {
                    let (counters, slots) = {
                        let mut st = shared.lock().unwrap();
                        (std::mem::take(&mut st.counters), st.slots.len())
                    };
                    let out_dims = encore_common::scale_dimensions(active_dims.0, active_dims.1, cfg.height);
                    let replay_stats = replay.as_ref().map_or_else(ReplayCounters::default, |replay| {
                        let buffer = replay.buffer.lock().unwrap();
                        ReplayCounters {
                            bytes: buffer.live_bytes(), limit: buffer.max_bytes(), history_ms: buffer.available_duration().as_millis(),
                            memory_drops: buffer.memory_drops(), memory_evictions: buffer.memory_evictions(), pending_saves: replay.saver.pending(),
                        }
                    });
                    stats.report(counters, slots, active_dims, out_dims, fps, replay_stats);
                }
            }

            if let (Some(replay), Some(CaptureWriter::Replay(writer))) = (&replay, &active) {
                if !replay.save.swap(false, Ordering::Relaxed) { continue; }
                let result = (|| -> Result<(), String> {
                    if replay.saver.pending() >= 2 { return Err("Replay save queue is busy; wait for the current clips to finish".into()); }
                    let snapshot = writer.snapshot(std::time::Duration::from_secs(cfg.buffer_secs.max(1) as u64)).map_err(|e| e.to_string())?;
                    let name = encore_common::format_clip_filename(
                        &cfg.clip_filename_pattern,
                        replay.game.as_deref().unwrap_or("Clip"),
                        &local_filename_parts(),
                    );
                    replay.saver.submit(snapshot, cfg.clips_dir.clone(), name)
                })();
                if let Err(error) = result {
                    eprintln!("Replay save request: {error}");
                    status.lock().unwrap().error = Some(error);
                }
            }
        }
        watchdog_done.store(true, Ordering::Relaxed);
    }

    if let Some((session, _)) = &screen { session.saving(); }

    drop(windows_frames);

    audio_stop.store(true, Ordering::Relaxed);
    for h in audio_threads {
        let _ = h.join();
    }
    match active {
        Some(CaptureWriter::Replay(writer)) => {
            if recorded_frame {
                if let Err(error) = writer.finish() { eprintln!("draining replay encoder: {error}"); }
            }
        }
        Some(CaptureWriter::Screen(writer)) => {
            if recorded_frame {
                let (_, file) = screen.unwrap();
                return file.finalize(writer, interruption, &routing).map(Some);
            }
        }
        None => {}
    }
    // Finish pending replay saves before Media Foundation shuts down.
    drop(replay);
    interruption.map_or(Ok(None), |error| Err(error.into()))
}

/// Start capturing `target` (a monitor or a window) in the background.
pub fn start(
    perf: Arc<crate::perf::PerfShared>,
    target: CaptureTarget,
    game_name: Option<String>,
    cfg: &Config,
    save: Arc<AtomicBool>,
    status: Arc<Mutex<RecorderStatus>>,
    notifier: SaveNotifier,
) -> Result<CaptureControl, Err> {
    spawn_session(perf, target, CapturePurpose::Replay { game: game_name, save }, cfg, false, status, notifier)
}

pub(crate) fn start_screen(
    target: CaptureTarget,
    cfg: &Config,
    chat_off_from_profile: bool,
    status: Arc<Mutex<RecorderStatus>>,
    session: ScreenSession,
) -> Result<CaptureControl, Err> {
    // Screen recordings announce through their session, not the replay saver.
    spawn_session(Arc::new(crate::perf::PerfShared::new()), target, CapturePurpose::Screen(session), cfg, chat_off_from_profile, status, crate::notify::noop_notifier())
}

#[allow(clippy::too_many_arguments)]
fn spawn_session(
    perf: Arc<crate::perf::PerfShared>,
    target: CaptureTarget,
    purpose: CapturePurpose,
    cfg: &Config,
    chat_off_from_profile: bool,
    status: Arc<Mutex<RecorderStatus>>,
    notifier: SaveNotifier,
) -> Result<CaptureControl, Err> {
    let stop = Arc::new(AtomicBool::new(false));
    let notify = Arc::new(Condvar::new());
    let shared = Arc::new(Mutex::new(SharedFrames::new(perf.clone(), (0, 0), cfg.fps)));

    let cfg_c = cfg.clone();
    let stop_c = stop.clone();
    let shared_c = shared.clone();
    let notify_c = notify.clone();
    let screen = match &purpose {
        CapturePurpose::Screen(session) => Some(session.clone()),
        CapturePurpose::Replay { .. } => None,
    };
    let thread = thread::Builder::new().spawn(move || {
        let result = run_session(perf.clone(), target, purpose, cfg_c, chat_off_from_profile, stop_c.clone(), shared_c.clone(), notify_c.clone(), status.clone(), notifier);
        perf.clear_session();
        if let Some(session) = &screen {
            session.finished(result);
        } else if let Err(error) = result {
            eprintln!("Replay capture: {error}");
        }
        // Also wake the supervisor/consumers when startup or an encoder failed asynchronously.
        if !stop_c.swap(true, Ordering::Relaxed) && screen.is_none() {
            let mut st = status.lock().unwrap();
            st.state = RecorderState::Idle;
            st.target = None;
            st.error = Some("Capture session ended; waiting to retry the capture target.".into());
        }
        let _guard = shared_c.lock().unwrap();
        notify_c.notify_all();
    })?;

    Ok(CaptureControl { stop, notify, state: shared, thread: Some(thread) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn planned_routing(
        cfg: &Config,
        target: CaptureTarget,
        known_game: Option<KnownGameProcess>,
    ) -> encore_common::diagnostics::AudioRoutingInfo {
        let mut inputs = AudioPlanInputs::from_config(
            cfg,
            routing_target_kind(target),
            None,
            SessionKind::Replay,
            false,
        );
        inputs.known_game = known_game;
        plan_audio_sources(&inputs)
    }

    fn primary_source(cfg: &Config, target: CaptureTarget, owner_pid: Option<u32>) -> Option<audio::AudioSource> {
        let known_game = owner_pid.map(|pid| KnownGameProcess {
            pid: Some(pid),
            exe: None,
            source: "window_owner".into(),
        });
        planned_routing(cfg, target, known_game).tracks[0].sources.first().map(spec_to_source)
    }

    #[test]
    fn screen_audio_uses_system_loopback_while_game_audio_keeps_its_process() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Applications;
        assert!(matches!(primary_source(&cfg, CaptureTarget::Monitor(1), None),
            Some(audio::AudioSource::Device(audio::AudioSourceKind::Loopback, None))));
        assert!(matches!(primary_source(&cfg, CaptureTarget::Window(2), Some(42)),
            Some(audio::AudioSource::Process(42))));
        cfg.game_audio_enabled = false;
        assert!(primary_source(&cfg, CaptureTarget::Monitor(1), None).is_none());
        assert!(primary_source(&cfg, CaptureTarget::Window(2), Some(42)).is_none());
    }

    #[test]
    fn primary_audio_follows_device_and_application_settings_in_both_capture_modes() {
        use audio::{AudioSource, AudioSourceKind};
        let mut cfg = Config { audio_device: Some("Secondary output".into()), ..Config::default() };
        let screen = CaptureTarget::Monitor(1);
        let game = CaptureTarget::Window(2);
        for target in [screen, game] {
            assert!(matches!(primary_source(&cfg, target, Some(42)), Some(AudioSource::Device(AudioSourceKind::Loopback, Some(device))) if device == "Secondary output"));
        }
        cfg.audio_device = Some("OFF".into());
        assert!(primary_source(&cfg, screen, None).is_none());
        cfg.audio_mode = AudioMode::Applications;
        assert!(matches!(primary_source(&cfg, game, Some(42)), Some(AudioSource::Process(42))));
        assert!(matches!(primary_source(&cfg, screen, None), Some(AudioSource::Device(AudioSourceKind::Loopback, None))));
        cfg.game_audio_enabled = false;
        assert!(primary_source(&cfg, game, Some(42)).is_none());
        assert!(primary_source(&cfg, screen, None).is_none());
    }

    #[test]
    fn monitor_applications_uses_a_known_game_process_and_keeps_chat() {
        let mut cfg = Config::default();
        cfg.audio_mode = AudioMode::Applications;
        cfg.chat_application = Some("Discord.exe".into());
        cfg.chat_off_fullscreen = true;
        let routing = planned_routing(
            &cfg,
            CaptureTarget::Monitor(1),
            Some(KnownGameProcess {
                pid: Some(4242),
                exe: Some("cs2.exe".into()),
                source: "foreground".into(),
            }),
        );
        assert!(matches!(
            routing.tracks[0].sources.first().map(spec_to_source),
            Some(audio::AudioSource::Process(4242))
        ));
        assert!(!routing.tracks[1].suppressed);
        assert_eq!(routing.primary_role(), encore_common::diagnostics::TrackRole::Game);

        // Without a known game process the same session falls back
        // to System and the chat track stays off.
        let routing = planned_routing(&cfg, CaptureTarget::Monitor(1), None);
        assert!(matches!(
            routing.tracks[0].sources.first().map(spec_to_source),
            Some(audio::AudioSource::Device(audio::AudioSourceKind::Loopback, None))
        ));
        assert!(routing.tracks[1].suppressed);
    }

    #[test]
    fn disconnected_monitor_is_unavailable() {
        assert!(!target_is_available(CaptureTarget::Monitor(0), None));
    }

    #[test]
    fn copy_limiter_handles_high_refresh_and_fractional_intervals() {
        for fps in [30, 60, 120, 144, 240] {
            let mut limiter = FrameLimiter::new(fps);
            let accepted = (0..14_400).filter(|&i| limiter.allow(i * 10_000_000 / 1440)).count();
            assert!((fps as usize * 10..=fps as usize * 10 + 1).contains(&accepted), "copy count {accepted} at {fps} fps");
        }
        let mut limiter = FrameLimiter::new(60);
        // Real delivery jitters around 60 Hz; comparing each delta to 16.667 ms would halve FPS.
        let accepted = (0..600).filter(|&i| {
            let jitter = if i % 2 == 0 { 100 } else { -100 };
            limiter.allow(1_000 + i * 10_000_000 / 60 + jitter)
        }).count();
        assert!(accepted >= 598, "only {accepted} frames survived delivery jitter");
        assert!(limiter.allow(200_000_000));
        assert!(!limiter.allow(200_000_000)); // no catch-up burst
    }

    #[test]
    fn gpu_slots_exclude_encoder_owned_samples_and_recover_after_release() {
        let gpu = MfGpu::new().expect("MfGpu");
        let mut st = SharedFrames::new(Arc::new(crate::perf::PerfShared::new()), (64, 64), 60);
        st.slots = create_gpu_slots(&gpu, 64, 64).unwrap();
        assert_eq!(com_ref_count(&st.slots[0]), 1, "checking ownership must not count its own temporary reference");
        st.latest = Some(0);
        st.enc_in_use = Some(1);
        let held: Vec<_> = st.slots.iter().skip(2).map(|tex| unsafe {
            windows::Win32::Media::MediaFoundation::MFCreateDXGISurfaceBuffer(
                &ID3D11Texture2D::IID, tex, 0, false,
            ).unwrap()
        }).collect();
        assert!(free_gpu_slot(&st).is_none(), "never overwrite a surface still owned by an MF buffer");
        drop(held);
        assert_eq!(free_gpu_slot(&st), Some(2));
        assert_eq!(st.slots.len(), INITIAL_GPU_SLOTS);
    }

    #[test]
    #[ignore = "requires Windows capture permission and an interactive desktop; records only the generated test window"]
    fn window_capture_limits_copies_saves_motion_and_stops_when_window_closes() {
        let window = crate::test_window::TestWindow::new();
        encoder::ensure_com_mta();
        let size = create_capture_item(CaptureTarget::Window(window.hwnd)).unwrap().Size().unwrap();
        let expected_dims = ((size.Width as u32) & !1, (size.Height as u32) & !1);
        let root = std::env::temp_dir().join(format!("encore_window_test_{}_{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let cfg = Config {
            fps: 60, height: 0, buffer_secs: 2, clips_dir: root.join("clips"),
            audio_device: Some("off".into()), chat_device: Some("off".into()), mic_device: Some("off".into()),
            ..Config::default()
        };
        let save = Arc::new(AtomicBool::new(false));
        let status = test_status();
        let ctl = start(Arc::new(crate::perf::PerfShared::new()), CaptureTarget::Window(window.hwnd), Some("Controlled test".into()),
            &cfg, save.clone(), status.clone(), crate::notify::noop_notifier()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(8);
        loop {
            if ctl.state.lock().unwrap().seq > 0 { break; }
            assert!(!ctl.is_finished(), "capture stopped during startup: {:?}", status.lock().unwrap().error);
            assert!(Instant::now() < deadline, "no WGC frame arrived");
            thread::sleep(std::time::Duration::from_millis(20));
        }
        let began = Instant::now();
        let first_seq = ctl.state.lock().unwrap().seq;
        thread::sleep(std::time::Duration::from_secs(3));
        let (count, dims, slots, busy) = {
            let st = ctl.state.lock().unwrap();
            (st.seq - first_seq, st.dims, st.slots.len(), st.counters.busy_drops)
        };
        assert!(count as f64 <= began.elapsed().as_secs_f64() * 60.0 + 3.0, "too many GPU copies: {count}");
        assert_eq!(dims, expected_dims, "capture must match the test window in physical pixels (including DPI scaling)");
        assert!(slots <= MAX_GPU_SLOTS);
        assert_eq!(busy, 0, "test workload should not exhaust GPU slots");
        assert!(!root.exists(), "recording must not create any segment or clip files before saving");
        save.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let clip = loop {
            if let Some(path) = status.lock().unwrap().last_clip.clone() { break PathBuf::from(path); }
            assert!(Instant::now() < deadline, "clip save timed out: {:?}", status.lock().unwrap().error);
            thread::sleep(std::time::Duration::from_millis(20));
        };
        unsafe {
            use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER};
            SetWindowPos(window.handle(), None, 0, 0, 800, 450, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER).unwrap();
        }
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        let resized_dims = loop {
            let current_dims = ctl.state.lock().unwrap().dims;
            if current_dims != dims { break current_dims; }
            assert!(Instant::now() < deadline, "WGC did not resize with its target window");
            thread::sleep(std::time::Duration::from_millis(20));
        };
        thread::sleep(std::time::Duration::from_secs(3));
        save.store(true, Ordering::Relaxed);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let resized_clip = loop {
            if let Some(path) = status.lock().unwrap().last_clip.clone() {
                if Path::new(&path) != clip { break PathBuf::from(path); }
            }
            assert!(Instant::now() < deadline, "resized clip save timed out");
            thread::sleep(std::time::Duration::from_millis(20));
        };
        drop(window);
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while !ctl.is_finished() {
            assert!(Instant::now() < deadline, "closed window did not stop WGC");
            thread::sleep(std::time::Duration::from_millis(20));
        }
        ctl.stop().unwrap();
        let result = Command::new(clip::ffmpeg_path()).args(["-i"]).arg(&clip)
            .args(["-vf", "tblend=all_mode=difference,signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-", "-an", "-f", "null", "-"])
            .output().unwrap();
        assert!(result.status.success(), "saved window clip must decode");
        let decoded = String::from_utf8_lossy(&result.stderr);
        assert!(decoded.contains(&format!("{}x{}", dims.0, dims.1)), "wrong output dimensions: {decoded}");
        let changed = String::from_utf8_lossy(&result.stdout).lines()
            .filter_map(|line| line.strip_prefix("lavfi.signalstats.YAVG="))
            .filter_map(|v| v.parse::<f64>().ok()).filter(|&v| v > 0.2).count();
        assert!(changed >= 80, "only {changed} changing frames in a 2-second 60 fps clip");
        let resized = Command::new(clip::ffmpeg_path()).args(["-i"]).arg(resized_clip)
            .args(["-an", "-f", "null", "-"]).output().unwrap();
        assert!(resized.status.success(), "resized clip must decode independently of the old dimensions");
        assert!(String::from_utf8_lossy(&resized.stderr).contains(&format!("{}x{}", resized_dims.0, resized_dims.1)));
        std::fs::remove_dir_all(root).unwrap();
    }

    fn test_status() -> Arc<Mutex<RecorderStatus>> {
        Arc::new(Mutex::new(RecorderStatus {
            state: RecorderState::Recording,
            target: Some("Test".into()),
            mode: encore_common::CaptureMode::GameDetection,
            fps: 60,
            height: 0,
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
        }))
    }

    #[test]
    fn recording_meter_demand_expires_without_status_requests() {
        use crate::screen_recording::ScreenRecorder;

        let status = test_status();
        let session = ScreenSession::new(status.clone(), Arc::new(|| {}), crate::notify::noop_notifier());
        let recorder = ScreenRecorder::new(session.clone());

        recorder.status_snapshot();
        assert!(!session.meters_requested(clock::qpc_100ns()));

        status.lock().unwrap().screen_recording.state = ScreenRecordingState::Recording;
        let before = clock::qpc_100ns();
        recorder.status_snapshot();
        let after = clock::qpc_100ns();
        assert!(session.meters_requested(before));
        assert!(!session.meters_requested(after + 10_000_000));
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop; records only the generated test window"]
    fn screen_recording_writes_the_full_session_and_publishes_after_stop() {
        use crate::screen_recording::ScreenRecorder;
        use encore_common::ipc::ScreenRecordingState;

        let window = crate::test_window::TestWindow::new();
        let root = std::env::temp_dir().join(format!("encore_screen_test_{}", std::process::id()));
        let cfg = Config {
            fps: 30,
            height: 720,
            buffer_secs: 1,
            clips_dir: root.clone(),
            audio_mode: AudioMode::Devices,
            audio_device: Some("off".into()),
            chat_device: Some("off".into()),
            mic_device: Some("off".into()),
            ..Config::default()
        };
        let status = test_status();
        let session = ScreenSession::new(status.clone(), Arc::new(|| {}), crate::notify::noop_notifier());
        let mut recorder = ScreenRecorder::new(session);
        let target = CaptureTarget::Window(window.hwnd);
        recorder.start_target(target, "Test game".into(), &cfg, false).unwrap();
        assert!(recorder.start_target(target, "Test game".into(), &cfg, false).is_err());

        let deadline = Instant::now() + Duration::from_secs(12);
        loop {
            let recording = status.lock().unwrap().screen_recording.clone();
            if recording.state == ScreenRecordingState::Recording { break; }
            assert!(recording.error.is_none() && Instant::now() < deadline, "{recording:?}");
            thread::sleep(Duration::from_millis(20));
        }
        thread::sleep(Duration::from_millis(2200));
        assert!(status.lock().unwrap().screen_recording.last_file.is_none());
        let staged = std::fs::read_dir(&root).unwrap().next().unwrap().unwrap();
        assert!(staged.file_name().to_string_lossy().starts_with(".tmp_screen_recording_"));

        recorder.shutdown();
        let recording = status.lock().unwrap().screen_recording.clone();
        assert_eq!(recording.state, ScreenRecordingState::Idle);
        assert!(recording.error.is_none(), "{recording:?}");
        let path = recording.last_file.unwrap();
        let result = Command::new(clip::ffmpeg_path()).args(["-i", &path])
            .args(["-vf", "showinfo", "-an", "-f", "null", "-"]).output().unwrap();
        let probe = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{probe}");
        assert!(probe.lines().filter(|line| line.contains("pts_time:")).count() >= 55, "expected about 66 frames");
        assert_eq!(probe.lines().filter(|line| line.contains("Audio: aac")).count(), 3);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    /// Encode 25 seconds continuously into RAM, save once while encoding continues, then
    /// save the latest 20 seconds. Decode motion, three audio tracks and flash/beep sync.
    #[test]
    fn av_sync_and_motion_survive_continuous_ram_replay_and_concurrent_save() {
        encoder::ensure_com_mta();
        let gpu = MfGpu::new().expect("MfGpu");
        let (w, h) = (640u32, 360u32);
        let fps = 60u32;

        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // Create a pool of textures large enough that async IMFSinkWriter never sees a reused slot
        // before it finishes reading it, even at >1000 fps unpaced test speed.
        let mut textures = Vec::new();
        let mut rtvs = Vec::new();
        for _ in 0..32 {
            let mut tex = None;
            unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap() };
            let tex = tex.unwrap();
            let mut rtv = None;
            unsafe { gpu.device.CreateRenderTargetView(&tex, None, Some(&mut rtv)).unwrap() };
            textures.push(tex);
            rtvs.push(rtv.unwrap());
        }

        let dir = std::env::temp_dir().join(format!("encore_av_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let total_frames = 1500u64; // 25.000 s
        let t0_100ns = 10_000_000i64;
        let mut tl = AudioTimeline::new(t0_100ns);

        // Pre-populate audio chunks at `t0 + sec*1.000s + 250ms` (30 ms burst) with real silence gaps.
        for sec in 0..25i64 {
            let mut pcm = Vec::with_capacity(1440 * 4);
            for k in 0..1440 {
                let v: i16 = if (k / 24) % 2 == 0 { 18_000 } else { -18_000 };
                pcm.extend_from_slice(&v.to_le_bytes());
                pcm.extend_from_slice(&v.to_le_bytes());
            }
            tl.push(AudioChunk { start_100ns: t0_100ns + sec * 10_000_000 + 2_500_000, pcm });
        }

        let replay = Arc::new(Mutex::new(RingBuffer::new(std::time::Duration::from_secs(20), 64 * 1024 * 1024)));
        let writer = ReplayEncoder::open(&gpu, replay.clone(), (w, h), (w, h), fps, 5_000_000, Arc::new(crate::perf::PerfShared::new())).unwrap();
        let mut first_save = None;

        for g in 0..total_frames {
            // Distinct color every frame, and bright white flash for 2 frames starting at `sec + 250 ms` (frame 15).
            let phase = g % fps as u64;
            let flash = phase == 15 || phase == 16;
            let color = if flash {
                [1.0f32, 1.0, 1.0, 1.0]
            } else {
                [((g % 10) as f32) / 10.0, 0.2, 0.4, 1.0]
            };
            let slot = (g as usize) % textures.len();
            unsafe {
                gpu.context.ClearRenderTargetView(&rtvs[slot], &color);
                gpu.context.Flush();
            }
            std::thread::sleep(std::time::Duration::from_millis(2));

            let v_pts = encoder::ticks_100ns(g, fps);
            let v_dur = encoder::ticks_100ns(g + 1, fps) - v_pts;
            writer.samples().write_video(&textures[slot], v_pts, v_dur).unwrap();

            let s0 = encoder::audio_samples_at_frame(g, fps);
            let s1 = encoder::audio_samples_at_frame(g + 1, fps);
            let pcm = tl.pop_samples((s1 - s0) as usize);
            let zero_pcm = vec![0u8; pcm.len()];
            let a_pts = encoder::ticks_100ns(s0, 48_000);
            let a_dur = encoder::ticks_100ns(s1, 48_000) - a_pts;
            writer.samples().write_audio(0, &pcm, a_pts, a_dur).unwrap();
            writer.samples().write_audio(1, &zero_pcm, a_pts, a_dur).unwrap();
            writer.samples().write_audio(2, &zero_pcm, a_pts, a_dur).unwrap();
            if g == 700 {
                let snapshot = writer.snapshot(std::time::Duration::from_secs(5)).unwrap();
                let output = dir.join("concurrent.mp4");
                let routing = planned_routing(&Config::default(), CaptureTarget::Window(1), None);
                first_save = Some(thread::spawn(move || clip::save_replay(snapshot, &output, Some("VALORANT"), &routing)));
            }
        }
        writer.finish().unwrap();
        first_save.unwrap().join().unwrap().unwrap();
        let out = dir.join("clip_20s.mp4");
        let snapshot = writer.snapshot(std::time::Duration::from_secs(20)).unwrap();
        assert!(replay.lock().unwrap().live_bytes() <= 64 * 1024 * 1024);
        let routing = planned_routing(&Config::default(), CaptureTarget::Window(1), None);
        clip::save_replay(snapshot, &out, Some("VALORANT"), &routing).expect("save RAM replay");

        // Use ffmpeg to inspect visual flash times (YAVG > 180) and audio non-silence times.
        let ff = clip::ffmpeg_path();
        let v_out = Command::new(&ff)
            .args([
                "-i", out.to_str().unwrap(),
                "-vf", "signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-",
                "-an", "-f", "null", "-",
            ])
            .output()
            .expect("ffmpeg video");
        let v_txt = String::from_utf8_lossy(&v_out.stdout).to_string() + &String::from_utf8_lossy(&v_out.stderr);
        let audio_streams = String::from_utf8_lossy(&v_out.stderr)
            .lines()
            .filter(|l| l.contains("Audio: aac"))
            .count();
        assert_eq!(audio_streams, 3, "expected 3 AAC audio tracks in saved clip");

        let mut flash_times = Vec::new();
        let mut cur_t: Option<f64> = None;
        for line in v_txt.lines() {
            if let Some(pos) = line.find("pts_time:") {
                cur_t = line[pos + 9..].split_whitespace().next().and_then(|s| s.parse::<f64>().ok());
            } else if let Some(val) = line.strip_prefix("lavfi.signalstats.YAVG=") {
                if val.trim().parse::<f64>().unwrap_or(0.0) > 180.0 {
                    if let Some(t) = cur_t {
                        if flash_times.last().is_none_or(|&prev| t - prev > 0.5) {
                            flash_times.push(t);
                        }
                    }
                }
            }
        }

        let a_out = Command::new(&ff)
            .args([
                "-i", out.to_str().unwrap(),
                "-af", "silencedetect=n=-30dB:d=0.1",
                "-vn", "-f", "null", "-",
            ])
            .output()
            .expect("ffmpeg audio");
        let a_txt = String::from_utf8_lossy(&a_out.stderr);
        let mut beep_times = Vec::new();
        for line in a_txt.lines() {
            if let Some(pos) = line.find("silence_end: ") {
                if let Some(t) = line[pos + 13..].split_whitespace().next().and_then(|s| s.parse::<f64>().ok()) {
                    beep_times.push(t);
                }
            }
        }

        let unique_check = Command::new(&ff)
            .args([
                "-i", out.to_str().unwrap(),
                "-vf", "tblend=all_mode=difference,signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-",
                "-an", "-f", "null", "-",
            ])
            .output()
            .expect("ffmpeg unique");
        let unique_moved = String::from_utf8_lossy(&unique_check.stdout)
            .lines()
            .filter_map(|l| l.strip_prefix("lavfi.signalstats.YAVG="))
            .filter_map(|v| v.trim().parse::<f64>().ok())
            .filter(|&v| v > 0.2)
            .count();

        let _ = std::fs::remove_dir_all(&dir);
        assert!(unique_moved >= 1150, "expected >=1150 distinct frames in 20s 60fps clip, got {unique_moved}");
        assert!(flash_times.len() >= 18, "expected >=18 flashes in 20s clip, got {:?}", flash_times);
        assert!(beep_times.len() >= 18, "expected >=18 beeps in 20s clip, got {:?}", beep_times);
        for (&vf, &ab) in flash_times.iter().zip(beep_times.iter()) {
            let diff_ms = (vf - ab).abs() * 1000.0;
            assert!(diff_ms < 25.0, "AV desync {diff_ms:.1} ms at flash={vf:.3}s beep={ab:.3}s (flashes={flash_times:?}, beeps={beep_times:?})");
        }
    }

    #[test]
    #[ignore = "explicit opt-in only: records the user's primary monitor without audio devices"]
    fn monitor_capture_records_60fps_and_saves_clip() {
        use windows_capture::monitor::Monitor;

        let mut cfg = Config::default();
        let tmp_clips = std::env::temp_dir().join(format!("encore_mon_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_clips);
        std::fs::create_dir_all(&tmp_clips).unwrap();
        cfg.clips_dir = tmp_clips.clone();
        cfg.buffer_secs = 2;
        cfg.fps = 60;
        cfg.audio_device = Some("off".into());
        cfg.chat_device = Some("off".into());
        cfg.mic_device = Some("off".into());

        let save = Arc::new(AtomicBool::new(false));
        let mon = Monitor::primary().expect("primary monitor");
        let status = test_status();
        let ctl = start(
            Arc::new(crate::perf::PerfShared::new()),
            CaptureTarget::Monitor(mon.as_raw_hmonitor() as usize),
            Some("Desktop".into()),
            &cfg,
            save.clone(),
            status.clone(),
            crate::notify::noop_notifier(),
        )
        .expect("start monitor capture");
        thread::sleep(std::time::Duration::from_secs(3));
        let saved_at = Instant::now();
        save.store(true, Ordering::Relaxed);
        while status.lock().unwrap().last_clip.is_none() {
            assert!(saved_at.elapsed() < std::time::Duration::from_secs(10), "screen save timed out: {:?}", status.lock().unwrap().error);
            thread::sleep(std::time::Duration::from_millis(20));
        }
        println!("Screen clip saved in {:?}", saved_at.elapsed());
        let _ = ctl.stop();

        let clip = std::fs::read_dir(&tmp_clips)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "mp4"))
            .expect("expected saved mp4 clip");

        let ff = clip::ffmpeg_path();
        let info = Command::new(&ff)
            .args(["-i", clip.to_str().unwrap(), "-vf", "showinfo", "-an", "-f", "null", "-"])
            .output()
            .unwrap();
        let txt = String::from_utf8_lossy(&info.stderr);
        let frames = txt.lines().filter(|l| l.contains("pts_time:")).count();
        let _ = std::fs::remove_dir_all(&tmp_clips);
        assert!(frames >= 110, "expected ~120 frames in 2s 60fps clip, got {frames}");
    }

    #[test]
    fn scales_1200p_to_720p_at_120fps() {
        encoder::ensure_com_mta();
        let gpu = MfGpu::new().expect("MfGpu");
        let in_dims = (1920u32, 1200u32);
        let out_dims = encore_common::scale_dimensions(in_dims.0, in_dims.1, 720);
        assert_eq!(out_dims, (1152, 720));
        let fps = 120u32;

        let desc = D3D11_TEXTURE2D_DESC {
            Width: in_dims.0,
            Height: in_dims.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut tex = None;
        unsafe { gpu.device.CreateTexture2D(&desc, None, Some(&mut tex)).unwrap() };
        let tex = tex.unwrap();

        let root = std::env::temp_dir().join(format!("encore_scale_test_{}", std::process::id()));
        let recording = RecordingFile::new(&root, CaptureTarget::Monitor(1), &encore_common::default_clip_filename_pattern()).unwrap();
        let w = recording.open(&gpu, in_dims, 720, fps, encore_common::RecordingQuality::Balanced).unwrap();
        let silence = vec![0u8; 48_000 * 4 / fps as usize];
        let tone: Vec<u8> = (0..silence.len() / 4).flat_map(|index| {
            let phase = std::f64::consts::TAU * index as f64 / 100.0;
            let sample = ((phase.sin() * 8_192.0) as i16).to_le_bytes();
            [sample[0], sample[1], sample[0], sample[1]]
        }).collect();
        for i in 0..240u64 {
            let v_pts = encoder::ticks_100ns(i, fps);
            let v_dur = encoder::ticks_100ns(i + 1, fps) - v_pts;
            w.write_video(&tex, v_pts, v_dur).unwrap();
            let s0 = encoder::audio_samples_at_frame(i, fps);
            let s1 = encoder::audio_samples_at_frame(i + 1, fps);
            let a_pts = encoder::ticks_100ns(s0, 48_000);
            let a_dur = encoder::ticks_100ns(s1, 48_000) - a_pts;
            for t in 0..3 {
                w.write_audio(t, if t == 0 { &tone } else { &silence }, a_pts, a_dur).unwrap();
            }
        }
        let mut staged = std::fs::read_dir(&root).unwrap();
        assert!(staged.next().unwrap().unwrap().file_name().to_string_lossy().starts_with(".tmp_screen_recording_"));
        assert!(staged.next().is_none());
        drop(staged);
        let routing = plan_audio_sources(&AudioPlanInputs::from_config(
            &Config::default(),
            RoutingTargetKind::Monitor,
            Some("Primary display".into()),
            SessionKind::ScreenRecording,
            false,
        ));
        let out = recording.finalize(w, None, &routing).unwrap().path;

        let ff = clip::ffmpeg_path();
        let probe = Command::new(&ff)
            .args(["-i", out.to_str().unwrap(), "-vf", "showinfo", "-an", "-f", "null", "-"])
            .output()
            .unwrap();
        let txt = String::from_utf8_lossy(&probe.stderr);
        let audio = Command::new(&ff).args(["-i"]).arg(&out)
            .args(["-map", "0:a:0", "-af", "volumedetect", "-vn", "-f", "null", "-"]).output().unwrap();
        let audio_log = String::from_utf8_lossy(&audio.stderr);
        let peak = audio_log.lines().find_map(|line| line.split_once("max_volume: ")
            .and_then(|(_, value)| value.split_whitespace().next()?.parse::<f32>().ok()));
        std::fs::remove_file(&out).unwrap();
        std::fs::remove_dir(&root).unwrap();
        assert!(probe.status.success(), "recording must decode: {txt}");
        assert!(audio.status.success() && peak.is_some_and(|db| db > -20.0), "recorded tone was missing: {audio_log}");
        assert_eq!(txt.lines().filter(|line| line.contains("Audio: aac")).count(), 3);
        assert!(txt.contains("1152x720"), "expected 1152x720 output, got:\n{txt}");
        assert!(txt.contains("120 fps"), "expected 120 fps stream, got:\n{txt}");
        let frames = txt.lines().filter(|l| l.contains("pts_time:")).count();
        assert_eq!(frames, 240);
    }
}
