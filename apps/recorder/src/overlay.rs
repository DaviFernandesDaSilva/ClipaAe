//! On-screen save notice: a small topmost panel shown over the game when a
//! clip or recording finishes saving.
//!
//! The panel is an ordinary layered window kept in the topmost band and
//! re-asserted every fade tick, so it stays visible over borderless and
//! flip-model fullscreen games (the presentation mode Windows uses for
//! most fullscreen titles). It is excluded from capture, so it never
//! appears inside the saved clip, and clicks pass through it. True
//! exclusive-fullscreen games composite nothing above themselves; there
//! the sound and tray notification remain the signal. No injection into
//! the game process is used, so anti-cheat software sees nothing unusual.
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::{mpsc, Mutex};

use encore_common::OverlayPosition;
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    GetDC, GetDeviceCaps, GetMonitorInfoW, MonitorFromWindow, ReleaseDC, SelectObject,
    SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_END_ELLIPSIS,
    DT_LEFT, DT_SINGLELINE, DT_VCENTER, FF_DONTCARE, FW_BOLD, FW_NORMAL, LOGPIXELSX,
    MONITORINFO, MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, PROOF_QUALITY, RGBQUAD,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetForegroundWindow,
    GetMessageW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage, UpdateLayeredWindow,
    WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_DESTROY, WM_TIMER, WNDCLASSW, HWND_TOPMOST, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, ULW_ALPHA, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const WM_OVERLAY_SHOW: u32 = WM_APP + 11;
const TIMER_ID: usize = 1;
const TICK_MS: u32 = 16;

#[derive(Clone)]
pub struct OverlayRequest {
    pub title: String,
    pub body: String,
    pub success: bool,
    /// Save still running: accent colour with a pending mark instead
    /// of the success check or the failure cross.
    pub pending: bool,
    pub clip_path: Option<PathBuf>,
    pub position: OverlayPosition,
    pub duration_secs: u32,
    pub show_thumbnail: bool,
    /// The user's accent colour (`#rrggbb`); paints the notice's accent bar.
    pub accent_color: String,
}

/// Parse `#rrggbb` into RGB, falling back to the ClipaAe brand red.
fn parse_accent(value: &str) -> (u8, u8, u8) {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() == 6 {
        if let Ok(n) = u32::from_str_radix(hex, 16) {
            return ((n >> 16) as u8, (n >> 8) as u8, n as u8);
        }
    }
    (194, 1, 20)
}

static SENDER: Mutex<Option<mpsc::Sender<OverlayRequest>>> = Mutex::new(None);
static THREAD_HWND: AtomicIsize = AtomicIsize::new(0);
/// Overlay thread lifecycle: 0 = starting, 1 = window ready, 2 = dead.
static THREAD_STATE: AtomicU8 = AtomicU8::new(0);

fn ensure_sender() -> Option<mpsc::Sender<OverlayRequest>> {
    let mut guard = SENDER.lock().unwrap();
    if let Some(tx) = guard.as_ref() {
        return Some(tx.clone());
    }
    let (tx, rx) = mpsc::channel::<OverlayRequest>();
    match std::thread::Builder::new()
        .name("clipaae-overlay".into())
        .spawn(move || overlay_thread(rx))
    {
        Ok(_) => {
            *guard = Some(tx.clone());
            Some(tx)
        }
        Err(e) => {
            eprintln!("ClipaAe overlay: could not start overlay thread: {e}");
            None
        }
    }
}

fn reset_sender() {
    *SENDER.lock().unwrap() = None;
    THREAD_HWND.store(0, Ordering::SeqCst);
    THREAD_STATE.store(0, Ordering::SeqCst);
}

/// Wake the overlay thread. While the thread is still creating its window
/// this waits briefly for it to publish the HWND (or die trying); a thread
/// that is merely slow drains the queue itself once the window exists, so
/// the notice is not lost. The old code posted only when the HWND was
/// already set, which silently dropped the very first notice after launch.
///
/// A failed post against a live window is retried a few times before the
/// caller considers restarting the thread: resetting the sender while the
/// old thread is still alive would leave two overlay windows racing, so
/// restart is reserved for a thread that is actually dead.
#[derive(Clone, Copy, PartialEq)]
enum Wake {
    Woken,
    ThreadDead,
    PostFailed,
}

fn wake() -> Wake {
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
    loop {
        match THREAD_STATE.load(Ordering::SeqCst) {
            1 => {
                let hwnd = THREAD_HWND.load(Ordering::SeqCst);
                if hwnd == 0 {
                    return Wake::ThreadDead;
                }
                for _ in 0..3 {
                    let posted = unsafe {
                        PostMessageW(Some(HWND(hwnd as *mut _)), WM_OVERLAY_SHOW, WPARAM(0), LPARAM(0))
                            .is_ok()
                    };
                    if posted {
                        return Wake::Woken;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(30));
                }
                return Wake::PostFailed;
            }
            2 => return Wake::ThreadDead,
            _ => {
                if std::time::Instant::now() >= deadline {
                    // Slow thread: it drains the queue itself once the
                    // window exists, so the queued notice is safe.
                    return Wake::Woken;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }
}

/// Queue a notice for the overlay thread, starting it on first use.
/// Returns false only when the notice could not be queued even after
/// restarting a dead overlay thread once.
pub fn show(request: OverlayRequest) -> bool {
    for attempt in 0..2 {
        let Some(tx) = ensure_sender() else { return false };
        match tx.send(request.clone()) {
            Ok(()) => match wake() {
                Wake::Woken => return true,
                Wake::PostFailed if attempt == 0 => {
                    // Live window, stubborn post: give the thread a
                    // moment and wake it once more before restarting.
                    eprintln!("ClipaAe overlay: wake post failed; retrying wake once");
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    if wake() == Wake::Woken {
                        return true;
                    }
                    eprintln!("ClipaAe overlay: wake still failing; restarting overlay thread");
                    reset_sender();
                }
                Wake::PostFailed | Wake::ThreadDead => {
                    eprintln!(
                        "ClipaAe overlay: thread unavailable (attempt {}); restarting overlay thread",
                        attempt + 1
                    );
                    reset_sender();
                }
            },
            Err(_) => {
                eprintln!(
                    "ClipaAe overlay: thread unavailable (attempt {}); restarting overlay thread",
                    attempt + 1
                );
                reset_sender();
            }
        }
    }
    eprintln!("ClipaAe overlay: notice could not be queued");
    false
}

/// Start the overlay thread and wait (bounded) for its hidden window, so
/// the first save notice after launch is never the cold-start one.
pub fn warm_up() {
    if ensure_sender().is_none() {
        return;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2_000);
    while THREAD_STATE.load(Ordering::SeqCst) == 0 {
        if std::time::Instant::now() >= deadline {
            eprintln!(
                "ClipaAe overlay: window not ready after warm-up; notices will queue until it is"
            );
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    if THREAD_STATE.load(Ordering::SeqCst) == 2 {
        eprintln!("ClipaAe overlay: thread failed during warm-up; it will restart on first use");
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Hidden,
    FadeIn,
    Hold,
    FadeOut,
}

struct OverlayState {
    phase: Phase,
    alpha: u8,
    hold_until_ms: u64,
    duration_ms: u64,
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

fn overlay_thread(rx: mpsc::Receiver<OverlayRequest>) {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(overlay_wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("ClipaAeOverlay"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = match CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("ClipaAeOverlay"),
            w!("ClipaAe"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            None,
            None,
            Some(instance.into()),
            None,
        ) {
            Ok(hwnd) => hwnd,
            Err(e) => {
                eprintln!("ClipaAe overlay: window creation failed: {e}");
                THREAD_STATE.store(2, Ordering::SeqCst);
                return;
            }
        };
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        let mut state = OverlayState {
            phase: Phase::Hidden,
            alpha: 0,
            hold_until_ms: 0,
            duration_ms: 3000,
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
        // No warm render here: pre-creating the window and draining the
        // queue below is what keeps the first notice from being the
        // cold-start one. A throwaway render exercised the GDI text path
        // with an empty body at boot for no benefit worth the risk.
        THREAD_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        THREAD_STATE.store(1, Ordering::SeqCst);
        eprintln!("ClipaAe boot: overlay window ready");
        // Present anything queued while the window was being created.
        // `show` sends before checking THREAD_HWND, so a request that
        // missed the wake post is guaranteed to be in the channel here.
        let mut latest = None;
        while let Ok(req) = rx.try_recv() {
            latest = Some(req);
        }
        if let Some(req) = latest {
            present(hwnd, &mut state, &req);
        }
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        loop {
            let got = GetMessageW(&mut msg, None, 0, 0);
            if got.0 == -1 {
                // Error: msg contents are undefined; never dispatch them.
                eprintln!("ClipaAe overlay: GetMessageW failed; overlay thread exiting");
                break;
            }
            if !got.as_bool() {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            match msg.message {
                WM_OVERLAY_SHOW => {
                    let mut latest = None;
                    while let Ok(req) = rx.try_recv() {
                        latest = Some(req);
                    }
                    if let Some(req) = latest {
                        present(hwnd, &mut state, &req);
                    }
                }
                WM_TIMER if msg.wParam.0 == TIMER_ID => tick(hwnd, &mut state),
                _ => {}
            }
        }
        // Only clear the published state if it is still ours (a restarted
        // thread may have replaced it).
        if THREAD_HWND
            .compare_exchange(hwnd.0 as isize, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            THREAD_STATE.store(2, Ordering::SeqCst);
        }
    }
}

unsafe extern "system" fn overlay_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Render the panel for `req`, place it, and start the fade-in.
unsafe fn present(hwnd: HWND, state: &mut OverlayState, req: &OverlayRequest) {
    unsafe {
        let scale = dpi_scale();
        let thumb = if req.show_thumbnail && req.success {
            req.clip_path.as_deref().and_then(load_thumbnail)
        } else {
            None
        };
        let (pixels, width, height) = render_panel(req, thumb.as_ref(), scale);
        if pixels.is_empty() || width <= 0 || height <= 0 {
            eprintln!("ClipaAe overlay: rendered panel is empty; notice skipped");
            return;
        }
        state.pixels = pixels;
        state.width = width;
        state.height = height;
        state.duration_ms = (req.duration_secs.clamp(1, 10) as u64) * 1000;
        state.phase = Phase::FadeIn;
        let (x, y) = corner_position(req.position, width, height, scale);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        push_frame(hwnd, state);
        SetTimer(Some(hwnd), TIMER_ID, TICK_MS, None);
    }
}

unsafe fn tick(hwnd: HWND, state: &mut OverlayState) {
    unsafe {
        // Games can take the topmost band back; re-assert it every tick.
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        match state.phase {
            Phase::FadeIn => {
                // +17 per 16 ms tick: full fade-in in ~240 ms.
                state.alpha = state.alpha.saturating_add(17);
                if state.alpha == 255 {
                    state.phase = Phase::Hold;
                    state.hold_until_ms = now_ms() + state.duration_ms;
                }
                push_frame(hwnd, state);
            }
            Phase::Hold => {
                if now_ms() >= state.hold_until_ms {
                    state.phase = Phase::FadeOut;
                }
            }
            Phase::FadeOut => {
                // −6 per 16 ms tick: full fade-out in ~680 ms, so the
                // notice lingers gently instead of snapping away.
                state.alpha = state.alpha.saturating_sub(6);
                if state.alpha == 0 {
                    state.phase = Phase::Hidden;
                    let _ = KillTimer(Some(hwnd), TIMER_ID);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    return;
                }
                push_frame(hwnd, state);
            }
            Phase::Hidden => {
                let _ = KillTimer(Some(hwnd), TIMER_ID);
            }
        }
    }
}

/// Push the rendered panel to the layered window at the current alpha.
unsafe fn push_frame(hwnd: HWND, state: &OverlayState) {
    unsafe {
        if state.width <= 0 || state.height <= 0 || state.pixels.is_empty() {
            return;
        }
        // The DIB is allocated for exactly width*height*4 bytes; never
        // copy a pixel buffer that does not match the frame geometry.
        let expected = (state.width as usize)
            .saturating_mul(state.height as usize)
            .saturating_mul(4);
        if state.pixels.len() != expected {
            eprintln!(
                "ClipaAe overlay: pixel buffer {} bytes does not match frame {}x{}; frame skipped",
                state.pixels.len(),
                state.width,
                state.height
            );
            return;
        }
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            return;
        }
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: state.width,
                biHeight: -state.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            bmiColors: [RGBQUAD::default()],
        };
        let bitmap = CreateDIBSection(Some(mem_dc), &info, windows::Win32::Graphics::Gdi::DIB_RGB_COLORS, &mut bits, None, 0);
        if let Ok(bitmap) = bitmap {
            if bits.is_null() {
                // A DIB without bit storage must never be written to.
                eprintln!("ClipaAe overlay: DIB section has no bits; frame skipped");
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                return;
            }
            std::ptr::copy_nonoverlapping(state.pixels.as_ptr(), bits as *mut u8, state.pixels.len());
            let old = SelectObject(mem_dc, bitmap.into());
            let size = SIZE { cx: state.width, cy: state.height };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: state.alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                Some(screen_dc),
                None,
                Some(&size),
                Some(mem_dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem_dc, old);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
    }
}

fn dpi_scale() -> f32 {
    unsafe {
        // Per-monitor DPI of the foreground window's display, so the
        // panel keeps its size on mixed-DPI multi-monitor setups.
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        if windows::Win32::UI::HiDpi::GetDpiForMonitor(
            monitor,
            windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI,
            &mut dpi_x,
            &mut dpi_y,
        )
        .is_ok()
            && dpi_x > 0
        {
            return dpi_x as f32 / 96.0;
        }
        let dc = GetDC(None);
        let dpi = GetDeviceCaps(Some(dc), LOGPIXELSX);
        ReleaseDC(None, dc);
        if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 }
    }
}

unsafe fn corner_position(position: OverlayPosition, width: i32, height: i32, scale: f32) -> (i32, i32) {
    unsafe {
        let foreground = GetForegroundWindow();
        let monitor = MonitorFromWindow(foreground, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
        };
        let margin = (16.0 * scale) as i32;
        let x = match position {
            OverlayPosition::TopLeft | OverlayPosition::BottomLeft => work.left + margin,
            OverlayPosition::TopRight | OverlayPosition::BottomRight => work.right - margin - width,
        };
        let y = match position {
            OverlayPosition::TopLeft | OverlayPosition::TopRight => work.top + margin,
            OverlayPosition::BottomLeft | OverlayPosition::BottomRight => work.bottom - margin - height,
        };
        (x, y)
    }
}

// --- Thumbnail -----------------------------------------------------------

struct ThumbImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// Extract a frame near the end of the saved clip with ffmpeg and decode it.
fn load_thumbnail(clip: &std::path::Path) -> Option<ThumbImage> {
    let out = std::env::temp_dir().join("clipaae-overlay-thumb.jpg");
    let ffmpeg = crate::clip::ffmpeg_path();
    let run = |seek_args: &[&str]| -> bool {
        let mut cmd = std::process::Command::new(&ffmpeg);
        // The recorder runs without a console, so a console child
        // without CREATE_NO_WINDOW pops a CMD window over the game on
        // every clip (reported by a tester playing CS).
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        cmd.args(["-y"]).args(seek_args).arg("-i").arg(clip)
            .args(["-vframes", "1", "-vf", "scale=256:-2", "-q:v", "4"])
            .arg(&out)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        // Never let a hung ffmpeg freeze the overlay thread: cap the
        // thumbnail extraction at 2.5 s and kill the child past that.
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(_) => return false,
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2500);
        loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.success() && out.exists(),
                Ok(None) => {
                    if std::time::Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break false;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(_) => break false,
            }
        }
    };
    if !run(&["-sseof", "-1.2"]) && !run(&["-ss", "0.3"]) {
        return None;
    }
    let img = image::open(&out).ok()?.to_rgba8();
    let _ = std::fs::remove_file(&out);
    let (width, height) = img.dimensions();
    Some(ThumbImage { width, height, rgba: img.into_raw() })
}

// --- Rendering -----------------------------------------------------------

// Compact panel geometry, in base pixels at 100% DPI. Everything below
// is multiplied by the monitor scale, so these are the only numbers to
// touch when the notice should grow or shrink.
const PANEL_W: f32 = 332.0;
const PANEL_H: f32 = 88.0;
const PANEL_RADIUS: f32 = 10.0;
const PANEL_PAD: f32 = 11.0;
const ACCENT_BAR_W: f32 = 4.0;
const ICON_RADIUS: f32 = 15.0;
const ICON_GAP: f32 = 10.0;
const THUMB_W: f32 = 104.0;
const THUMB_H: f32 = 58.0;
const THUMB_RADIUS: f32 = 6.0;
const TITLE_FONT_PX: f32 = 15.0;
const BODY_FONT_PX: f32 = 11.5;

/// Software-render the panel as premultiplied BGRA.
fn render_panel(req: &OverlayRequest, thumb: Option<&ThumbImage>, scale: f32) -> (Vec<u8>, i32, i32) {
    // A bogus DPI reading must never produce a degenerate or absurd panel.
    let scale = if scale.is_finite() { scale.clamp(0.5, 4.0) } else { 1.0 };
    let w = ((PANEL_W * scale) as i32).max(1);
    let h = ((PANEL_H * scale) as i32).max(1);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let radius = PANEL_RADIUS * scale;
    let accent = if req.success || req.pending { parse_accent(&req.accent_color) } else { (255u8, 90u8, 90u8) };

    // Panel body + accent bar + border.
    for y in 0..h {
        for x in 0..w {
            let cov = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, w as f32, h as f32, radius);
            if cov <= 0.0 {
                continue;
            }
            let edge = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, w as f32 - 2.0, h as f32 - 2.0, radius - 1.0);
            let (mut r, mut g, mut b) = (17u8, 17u8, 21u8);
            let mut a = 244.0f32;
            if (x as f32) < ACCENT_BAR_W * scale {
                (r, g, b) = accent;
                a = 255.0;
            } else if edge < 1.0 {
                // 1px border ring.
                (r, g, b) = (70, 70, 80);
                a = 255.0;
            }
            blend_px(&mut buf, w, x, y, r, g, b, (a * cov) as u8);
        }
    }

    let pad = PANEL_PAD * scale;
    let text_x;
    if let Some(thumb) = thumb {
        let tw = THUMB_W * scale;
        let th = THUMB_H * scale;
        let tx = pad + 3.0 * scale;
        let ty = (h as f32 - th) / 2.0;
        draw_thumb(&mut buf, w, thumb, tx, ty, tw, th, THUMB_RADIUS * scale);
        text_x = tx + tw + ICON_GAP * scale;
    } else {
        let cx = pad + 5.0 * scale + ICON_RADIUS * scale;
        let cy = h as f32 / 2.0;
        draw_status_icon(&mut buf, w, cx, cy, ICON_RADIUS * scale, accent, req.success, req.pending);
        text_x = pad + 5.0 * scale + 2.0 * ICON_RADIUS * scale + ICON_GAP * scale;
    }

    let text_w = w as f32 - text_x - pad;
    let title_y = h as f32 / 2.0 - 22.0 * scale;
    let body_y = h as f32 / 2.0 + 1.0 * scale;
    // Single line with end ellipsis: a long game name truncates instead
    // of overflowing the narrower panel.
    draw_text(&mut buf, w, h, &req.title, text_x, title_y, text_w, 26.0 * scale, TITLE_FONT_PX * scale, true, (245, 245, 248));
    draw_text(&mut buf, w, h, &req.body, text_x, body_y, text_w, 22.0 * scale, BODY_FONT_PX * scale, false, (168, 170, 180));

    (buf, w, h)
}

/// Coverage (0..1) of a rounded rect spanning [0,w]x[0,h] at point (x,y).
fn rounded_coverage(x: f32, y: f32, w: f32, h: f32, radius: f32) -> f32 {
    let cx = (x - w / 2.0).abs() - (w / 2.0 - radius);
    let cy = (y - h / 2.0).abs() - (h / 2.0 - radius);
    let dist = (cx.max(0.0).powi(2) + cy.max(0.0).powi(2)).sqrt() + cx.max(cy).min(0.0) - radius;
    (0.5 - dist).clamp(0.0, 1.0)
}

fn blend_px(buf: &mut [u8], w: i32, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if a == 0 {
        return;
    }
    let i = ((y * w + x) * 4) as usize;
    let af = a as f32 / 255.0;
    let inv = 1.0 - af;
    // Premultiplied BGRA over existing premultiplied pixel.
    buf[i] = (b as f32 * af + buf[i] as f32 * inv) as u8;
    buf[i + 1] = (g as f32 * af + buf[i + 1] as f32 * inv) as u8;
    buf[i + 2] = (r as f32 * af + buf[i + 2] as f32 * inv) as u8;
    buf[i + 3] = (a as f32 + buf[i + 3] as f32 * inv) as u8;
}

fn draw_thumb(buf: &mut [u8], w: i32, thumb: &ThumbImage, tx: f32, ty: f32, tw: f32, th: f32, radius: f32) {
    // Cover-fit: scale source so it fills the box, center-crop.
    let scale = (tw / thumb.width as f32).max(th / thumb.height as f32);
    let sw = tw / scale;
    let sh = th / scale;
    let sx0 = (thumb.width as f32 - sw) / 2.0;
    let sy0 = (thumb.height as f32 - sh) / 2.0;
    for y in 0..th as i32 {
        for x in 0..tw as i32 {
            let cov = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, tw, th, radius);
            if cov <= 0.0 {
                continue;
            }
            let sx = (sx0 + x as f32 / scale) as u32;
            let sy = (sy0 + y as f32 / scale) as u32;
            let si = ((sy.min(thumb.height - 1) * thumb.width + sx.min(thumb.width - 1)) * 4) as usize;
            let (r, g, b) = (thumb.rgba[si], thumb.rgba[si + 1], thumb.rgba[si + 2]);
            blend_px(buf, w, tx as i32 + x, ty as i32 + y, r, g, b, (255.0 * cov) as u8);
        }
    }
}

fn draw_status_icon(buf: &mut [u8], w: i32, cx: f32, cy: f32, r: f32, accent: (u8, u8, u8), success: bool, pending: bool) {
    let x0 = (cx - r - 2.0) as i32;
    let x1 = (cx + r + 2.0) as i32;
    let y0 = (cy - r - 2.0) as i32;
    let y1 = (cy + r + 2.0) as i32;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
            if cov > 0.0 {
                blend_px(buf, w, x, y, accent.0, accent.1, accent.2, (255.0 * cov) as u8);
            }
            // Check (or cross) in white, ~3px strokes.
            let t = 0.085 * r;
            let on_mark = if pending {
                // Three dots: work in progress, neither check nor cross.
                [-0.38 * r, 0.0, 0.38 * r].iter().any(|&dot_x| {
                    ((dx - dot_x).powi(2) + dy.powi(2)).sqrt() < 0.13 * r
                })
            } else if success {
                seg_dist(dx, dy, -0.42 * r, 0.02 * r, -0.12 * r, 0.34 * r) < t
                    || seg_dist(dx, dy, -0.12 * r, 0.34 * r, 0.44 * r, -0.3 * r) < t
            } else {
                seg_dist(dx, dy, -0.3 * r, -0.3 * r, 0.3 * r, 0.3 * r) < t
                    || seg_dist(dx, dy, 0.3 * r, -0.3 * r, -0.3 * r, 0.3 * r) < t
            };
            if on_mark && dist < r {
                blend_px(buf, w, x, y, 255, 255, 255, 255);
            }
        }
    }
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    let t = if len2 == 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / len2).clamp(0.0, 1.0) };
    let (qx, qy) = (ax + t * dx, ay + t * dy);
    ((px - qx).powi(2) + (py - qy).powi(2)).sqrt()
}

/// Draw text through a GDI alpha mask composited over the panel.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    buf: &mut [u8],
    w: i32,
    h: i32,
    text: &str,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    px: f32,
    bold: bool,
    color: (u8, u8, u8),
) {
    unsafe {
        if text.is_empty() {
            return;
        }
        let tw = width.ceil() as i32;
        let th = height.ceil() as i32;
        if tw <= 0 || th <= 0 {
            return;
        }
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return;
        }
        let dc = CreateCompatibleDC(Some(screen_dc));
        if dc.is_invalid() {
            ReleaseDC(None, screen_dc);
            return;
        }
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw,
                biHeight: -th,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            bmiColors: [RGBQUAD::default()],
        };
        let Ok(bitmap) = CreateDIBSection(Some(dc), &info, windows::Win32::Graphics::Gdi::DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen_dc);
            return;
        };
        if bits.is_null() {
            // No bit storage: the mask must never be read from it.
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen_dc);
            return;
        }
        let old_bmp = SelectObject(dc, bitmap.into());
        let font = CreateFontW(
            -(px as i32),
            0,
            0,
            0,
            if bold { FW_BOLD.0 as i32 } else { FW_NORMAL.0 as i32 },
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            PROOF_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI"),
        );
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FFFFFF));
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT { left: 0, top: 0, right: tw, bottom: th };
        DrawTextW(dc, &mut wide.clone(), &mut rect, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let mask = std::slice::from_raw_parts(bits as *const u8, (tw * th * 4) as usize);
        for yy in 0..th {
            for xx in 0..tw {
                let m = mask[((yy * tw + xx) * 4) as usize + 2]; // red channel = coverage
                if m == 0 {
                    continue;
                }
                let px_x = x as i32 + xx;
                let px_y = y as i32 + yy;
                if px_x < 0 || px_y < 0 || px_x >= w || px_y >= h {
                    continue;
                }
                blend_px(buf, w, px_x, px_y, color.0, color.1, color.2, m);
            }
        }
        SelectObject(dc, old_font);
        SelectObject(dc, old_bmp);
        let _ = DeleteObject(font.into());
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen_dc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_renders_with_opaque_body() {
        let req = OverlayRequest {
            title: "Clip salvo".into(),
            body: "ClipaAe_2026.mp4".into(),
            success: true,
            pending: false,
            clip_path: None,
            position: OverlayPosition::TopRight,
            duration_secs: 3,
            show_thumbnail: false,
            accent_color: "#c20114".into(),
        };
        let (buf, w, h) = render_panel(&req, None, 1.0);
        assert_eq!((w, h), (PANEL_W as i32, PANEL_H as i32));
        assert_eq!(buf.len(), (w * h * 4) as usize);
        let center = ((h / 2 * w + w / 2) * 4) as usize;
        assert!(buf[center + 3] > 200, "panel center should be opaque");
        let corner = 3usize;
        assert_eq!(buf[corner], 0, "rounded corner should stay transparent");
    }
}
