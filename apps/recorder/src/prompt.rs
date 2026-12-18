//! Undetected-game prompt: a clickable topmost panel shown when a
//! fullscreen app that is not in the games list stays in focus.
//!
//! Like the save notice in `overlay.rs`, the panel is a layered window in
//! the topmost band, excluded from capture, and re-asserted every tick so
//! it stays visible over borderless/fullscreen games. Unlike the save
//! notice it receives clicks (no `WS_EX_TRANSPARENT`) while
//! `WS_EX_NOACTIVATE` keeps keyboard focus with the game. No injection
//! into the game process is used, so anti-cheat software sees nothing
//! unusual.
use std::sync::mpsc;
use std::sync::OnceLock;

use encore_common::Language;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GetDC,
    GetDeviceCaps, GetMonitorInfoW, GetTextExtentPoint32W, MonitorFromWindow, ReleaseDC,
    SelectObject, SetBkMode, SetTextColor, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DT_CENTER, DT_END_ELLIPSIS,
    DT_LEFT, DT_SINGLELINE, DT_TOP, DT_VCENTER, DT_WORDBREAK, FF_DONTCARE, FW_BOLD, FW_NORMAL,
    LOGPIXELSX, MONITORINFO, MONITOR_DEFAULTTOPRIMARY, OUT_DEFAULT_PRECIS, PROOF_QUALITY, RGBQUAD,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DispatchMessageW, DrawIconEx,
    GetForegroundWindow, GetMessageW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    SetTimer, SetWindowDisplayAffinity, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, DI_NORMAL, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOWNOACTIVATE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE, WM_APP, WM_DESTROY, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const WM_PROMPT_SHOW: u32 = WM_APP + 21;
const WM_PROMPT_HIDE: u32 = WM_APP + 22;
const TIMER_ID: usize = 1;
const TICK_MS: u32 = 16;
const AUTO_DISMISS_MS: u64 = 30_000;

/// What the user (or another surface) decided about a prompted game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameAction {
    AddGame(String),
    UseScreenCapture,
    IgnoreGame(String),
    /// The prompt timed out without a choice; do not ask again this session.
    Dismissed(String),
    /// Restart ClipaAe as administrator (admin-game prompt).
    RestartAsAdmin,
    /// Never offer this elevated game again (payload: ignore key).
    IgnoreAdminGame(String),
    /// The admin prompt timed out; do not ask again this session
    /// (payload: ignore key).
    AdminDismissed(String),
}

/// Which prompt the panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// Fullscreen app missing from the games list (3 buttons).
    Undetected,
    /// Game running elevated while ClipaAe is not (2 buttons).
    /// `likely` when elevation is inferred from an access-denied
    /// token check instead of confirmed.
    Admin { likely: bool },
}

pub struct PromptRequest {
    pub kind: PromptKind,
    /// Executable file name; empty when it could not be identified
    /// (admin prompt for a title-only candidate).
    pub exe: String,
    /// Display name shown in the panel body.
    pub name: String,
    /// Admin ignore key (lowercase exe or `title:<normalized>`);
    /// unused by the undetected prompt.
    pub ignore_key: String,
    pub pid: u32,
    pub language: Language,
    /// The user's accent colour (`#rrggbb`); paints the accent bar and
    /// the primary button.
    pub accent_color: String,
}

static ACTION_TX: OnceLock<mpsc::Sender<GameAction>> = OnceLock::new();
static REQUEST_TX: OnceLock<mpsc::Sender<PromptRequest>> = OnceLock::new();
static THREAD_HWND: OnceLock<isize> = OnceLock::new();

/// Wire the channel prompt choices are reported on. Call once at startup.
pub fn init(actions: mpsc::Sender<GameAction>) {
    let _ = ACTION_TX.set(actions);
}

fn send_action(action: GameAction) {
    if let Some(tx) = ACTION_TX.get() {
        let _ = tx.send(action);
    }
}

/// Queue a prompt for the prompt thread, starting it on first use.
pub fn show(request: PromptRequest) {
    let sender = REQUEST_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<PromptRequest>();
        std::thread::Builder::new()
            .name("clipaae-prompt".into())
            .spawn(move || prompt_thread(rx))
            .expect("prompt thread");
        tx
    });
    let _ = sender.send(request);
    if let Some(hwnd) = THREAD_HWND.get() {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(*hwnd as *mut _)),
                WM_PROMPT_SHOW,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// Hide the prompt without reporting a choice (the game left focus or was
/// resolved through another surface).
pub fn hide() {
    if let Some(hwnd) = THREAD_HWND.get() {
        unsafe {
            let _ = PostMessageW(
                Some(HWND(*hwnd as *mut _)),
                WM_PROMPT_HIDE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// Title, body and button labels for the prompt, in the user's
/// language. The undetected prompt has 3 buttons; the admin prompt 2.
fn prompt_texts(language: Language, kind: PromptKind, name: &str) -> (String, String, Vec<String>) {
    let pt = language.is_pt_br();
    match kind {
        PromptKind::Undetected => {
            if pt {
                (
                    "Jogo não detectado".into(),
                    format!("{name} não está na lista de jogos do ClipaAe. Adicionar e começar a gravar?"),
                    vec!["Adicionar e gravar".into(), "Gravar tela toda".into(), "Ignorar".into()],
                )
            } else {
                (
                    "Game not detected".into(),
                    format!("{name} is not in ClipaAe's games list. Add it and start recording?"),
                    vec!["Add & record".into(), "Record full screen".into(), "Ignore".into()],
                )
            }
        }
        PromptKind::Admin { likely } => {
            if pt {
                (
                    "Jogo como administrador".into(),
                    if likely {
                        format!("{name} parece rodar como administrador. Com o ClipaAe comum, o atalho e a captura podem não funcionar nesse jogo.")
                    } else {
                        format!("{name} roda como administrador. Com o ClipaAe comum, o atalho e a captura não funcionam nesse jogo.")
                    },
                    vec!["Reiniciar como administrador".into(), "Ignorar".into()],
                )
            } else {
                (
                    "Game running as administrator".into(),
                    if likely {
                        format!("{name} seems to be running as administrator. With ClipaAe running normally, the hotkey and capture may not work in this game.")
                    } else {
                        format!("{name} is running as administrator. With ClipaAe running normally, the hotkey and capture won't work in this game.")
                    },
                    vec!["Restart as administrator".into(), "Ignore".into()],
                )
            }
        }
    }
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

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Hidden,
    FadeIn,
    Hold,
    FadeOut,
}

#[derive(Clone, Copy, Default)]
struct BtnRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl BtnRect {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

struct IconImage {
    size: i32,
    /// Premultiplied BGRA, already composited over the panel background.
    bgra: Vec<u8>,
}

struct PromptState {
    phase: Phase,
    alpha: u8,
    deadline_ms: u64,
    width: i32,
    height: i32,
    pixels: Vec<u8>,
    buttons: [BtnRect; 3],
    hover: Option<usize>,
    kind: PromptKind,
    exe: String,
    ignore_key: String,
    request: Option<PromptRequest>,
    icon: Option<IconImage>,
    scale: f32,
    tracking_mouse: bool,
}

impl PromptState {
    fn new() -> Self {
        Self {
            phase: Phase::Hidden,
            alpha: 0,
            deadline_ms: 0,
            width: 0,
            height: 0,
            pixels: Vec::new(),
            buttons: [BtnRect::default(); 3],
            hover: None,
            kind: PromptKind::Undetected,
            exe: String::new(),
            ignore_key: String::new(),
            request: None,
            icon: None,
            scale: 1.0,
            tracking_mouse: false,
        }
    }

    fn rerender(&mut self) {
        let Some(req) = &self.request else { return };
        let (pixels, w, h, buttons) =
            render_prompt(req, self.icon.as_ref(), self.hover, self.scale);
        self.pixels = pixels;
        self.width = w;
        self.height = h;
        self.buttons = buttons;
    }
}

fn prompt_thread(rx: mpsc::Receiver<PromptRequest>) {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSW {
            lpfnWndProc: Some(prompt_wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("ClipaAePrompt"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = match CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("ClipaAePrompt"),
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
            Err(_) => return,
        };
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        let _ = THREAD_HWND.set(hwnd.0 as isize);
        // The window procedure needs the state; park it in a thread-local
        // reached through a raw pointer stored in GWLP_USERDATA.
        let state = Box::new(PromptState::new());
        let state_ptr = Box::into_raw(state);
        windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
            hwnd,
            windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
            state_ptr as isize,
        );

        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            match msg.message {
                WM_PROMPT_SHOW => {
                    let mut latest = None;
                    while let Ok(req) = rx.try_recv() {
                        latest = Some(req);
                    }
                    if let Some(req) = latest {
                        present(hwnd, &mut *state_ptr, req);
                    }
                }
                WM_PROMPT_HIDE => {
                    let state = &mut *state_ptr;
                    if state.phase == Phase::FadeIn || state.phase == Phase::Hold {
                        state.phase = Phase::FadeOut;
                    }
                }
                WM_TIMER if msg.wParam.0 == TIMER_ID => tick(hwnd, &mut *state_ptr),
                _ => {}
            }
        }
        drop(Box::from_raw(state_ptr));
    }
}

unsafe fn state_of<'a>(hwnd: HWND) -> Option<&'a mut PromptState> {
    let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
        hwnd,
        windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
    );
    if ptr == 0 {
        None
    } else {
        Some(&mut *(ptr as *mut PromptState))
    }
}

unsafe extern "system" fn prompt_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if let Some(state) = state_of(hwnd) {
                    if !state.tracking_mouse {
                        let mut track = TRACKMOUSEEVENT {
                            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        if TrackMouseEvent(&mut track).is_ok() {
                            state.tracking_mouse = true;
                        }
                    }
                    let x = (lparam.0 & 0xffff) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                    let hover = state.buttons.iter().position(|b| b.contains(x, y));
                    if hover != state.hover
                        && (state.phase == Phase::Hold || state.phase == Phase::FadeIn)
                    {
                        state.hover = hover;
                        state.rerender();
                        push_frame(hwnd, state);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                if let Some(state) = state_of(hwnd) {
                    state.tracking_mouse = false;
                    if state.hover.is_some() {
                        state.hover = None;
                        state.rerender();
                        push_frame(hwnd, state);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if let Some(state) = state_of(hwnd) {
                    if state.phase == Phase::Hold || state.phase == Phase::FadeIn {
                        let x = (lparam.0 & 0xffff) as i16 as i32;
                        let y = ((lparam.0 >> 16) & 0xffff) as i16 as i32;
                        if let Some(index) = state.buttons.iter().position(|b| b.contains(x, y)) {
                            let action = match state.kind {
                                PromptKind::Undetected => match index {
                                    0 => GameAction::AddGame(state.exe.clone()),
                                    1 => GameAction::UseScreenCapture,
                                    _ => GameAction::IgnoreGame(state.exe.clone()),
                                },
                                PromptKind::Admin { .. } => match index {
                                    0 => GameAction::RestartAsAdmin,
                                    _ => GameAction::IgnoreAdminGame(state.ignore_key.clone()),
                                },
                            };
                            send_action(action);
                            state.phase = Phase::FadeOut;
                        }
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Render the prompt for `req`, place it bottom-right, and start the fade-in.
unsafe fn present(hwnd: HWND, state: &mut PromptState, req: PromptRequest) {
    unsafe {
        state.scale = dpi_scale();
        let icon_size = (48.0 * state.scale) as i32;
        state.icon = load_icon(req.pid, icon_size.max(16));
        state.kind = req.kind;
        state.exe = req.exe.clone();
        state.ignore_key = req.ignore_key.clone();
        state.request = Some(req);
        state.hover = None;
        state.rerender();
        state.phase = Phase::FadeIn;
        state.deadline_ms = now_ms() + AUTO_DISMISS_MS;
        let (x, y) = bottom_right_position(state.width, state.height, state.scale);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            state.width,
            state.height,
            SWP_NOACTIVATE,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        push_frame(hwnd, state);
        SetTimer(Some(hwnd), TIMER_ID, TICK_MS, None);
    }
}

unsafe fn tick(hwnd: HWND, state: &mut PromptState) {
    unsafe {
        // Games can take the topmost band back; re-assert it every tick.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        match state.phase {
            Phase::FadeIn => {
                state.alpha = state.alpha.saturating_add(34);
                if state.alpha >= 255 {
                    state.alpha = 255;
                    state.phase = Phase::Hold;
                }
                push_frame(hwnd, state);
            }
            Phase::Hold => {
                if now_ms() >= state.deadline_ms {
                    send_action(match state.kind {
                        PromptKind::Undetected => GameAction::Dismissed(state.exe.clone()),
                        PromptKind::Admin { .. } => {
                            GameAction::AdminDismissed(state.ignore_key.clone())
                        }
                    });
                    state.phase = Phase::FadeOut;
                }
            }
            Phase::FadeOut => {
                state.alpha = state.alpha.saturating_sub(25);
                if state.alpha == 0 {
                    state.phase = Phase::Hidden;
                    state.request = None;
                    state.icon = None;
                    state.hover = None;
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
unsafe fn push_frame(hwnd: HWND, state: &PromptState) {
    unsafe {
        if state.width <= 0 || state.height <= 0 || state.pixels.is_empty() {
            return;
        }
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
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
        let bitmap = CreateDIBSection(
            Some(mem_dc),
            &info,
            windows::Win32::Graphics::Gdi::DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        );
        if let Ok(bitmap) = bitmap {
            std::ptr::copy_nonoverlapping(
                state.pixels.as_ptr(),
                bits as *mut u8,
                state.pixels.len(),
            );
            let old = SelectObject(mem_dc, bitmap.into());
            let size = SIZE {
                cx: state.width,
                cy: state.height,
            };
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
        if dpi > 0 {
            dpi as f32 / 96.0
        } else {
            1.0
        }
    }
}

/// Bottom-right of the foreground monitor's work area (above the tray).
unsafe fn bottom_right_position(width: i32, height: i32, scale: f32) -> (i32, i32) {
    unsafe {
        let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let work = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            info.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        };
        let margin = (16.0 * scale) as i32;
        (work.right - margin - width, work.bottom - margin - height)
    }
}

// --- Game icon ------------------------------------------------------------

/// Extract the executable's icon for `pid`, composited over the panel
/// background so legacy mask-based icons blend in too.
fn load_icon(pid: u32, size: i32) -> Option<IconImage> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path_buf = [0u16; 1024];
        let mut len = path_buf.len() as u32;
        let queried = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path_buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        queried.ok()?;
        if len == 0 {
            return None;
        }
        let mut info = SHFILEINFOW::default();
        let result = SHGetFileInfoW(
            PCWSTR(path_buf.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if result == 0 || info.hIcon.is_invalid() {
            return None;
        }
        let icon = info.hIcon;
        let image = render_icon(icon, size);
        let _ = DestroyIcon(icon);
        image
    }
}

unsafe fn render_icon(
    icon: windows::Win32::UI::WindowsAndMessaging::HICON,
    size: i32,
) -> Option<IconImage> {
    unsafe {
        let screen_dc = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen_dc));
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                ..Default::default()
            },
            bmiColors: [RGBQUAD::default()],
        };
        let bitmap = CreateDIBSection(
            Some(dc),
            &info,
            windows::Win32::Graphics::Gdi::DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )
        .ok()?;
        let old = SelectObject(dc, bitmap.into());
        // Panel background (17,17,21) so mask-based icons composite cleanly.
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        for px in pixels.chunks_exact_mut(4) {
            px[0] = 21;
            px[1] = 17;
            px[2] = 17;
            px[3] = 255;
        }
        let drawn = DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_NORMAL);
        let bgra = pixels.to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen_dc);
        drawn.ok()?;
        Some(IconImage { size, bgra })
    }
}

// --- Rendering ------------------------------------------------------------

const PANEL_BG: (u8, u8, u8) = (17, 17, 21);
const BTN_H: f32 = 36.0;
const PAD: f32 = 16.0;
const ICON_BOX: f32 = 48.0;

/// Software-render the prompt as premultiplied BGRA; also returns the
/// button rectangles for hit-testing.
fn render_prompt(
    req: &PromptRequest,
    icon: Option<&IconImage>,
    hover: Option<usize>,
    scale: f32,
) -> (Vec<u8>, i32, i32, [BtnRect; 3]) {
    let (title, body, labels) = prompt_texts(req.language, req.kind, &req.name);
    let accent = parse_accent(&req.accent_color);

    // Measure buttons first; the panel grows to fit them.
    let btn_pad = 14.0 * scale;
    let gap = 8.0 * scale;
    let btn_widths: Vec<f32> = labels
        .iter()
        .map(|label| measure_text_width(label, 13.0 * scale, true) + btn_pad * 2.0)
        .collect();
    let row_w: f32 = btn_widths.iter().sum::<f32>() + gap * labels.len().saturating_sub(1) as f32;
    let w = ((row_w + PAD * scale * 2.0).max(480.0 * scale)) as i32;
    let h = (PAD * scale + ICON_BOX * scale + 14.0 * scale + BTN_H * scale + PAD * scale) as i32;

    let mut buf = vec![0u8; (w * h * 4) as usize];
    let radius = 12.0 * scale;
    for y in 0..h {
        for x in 0..w {
            let cov = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, w as f32, h as f32, radius);
            if cov <= 0.0 {
                continue;
            }
            let edge = rounded_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                w as f32 - 2.0,
                h as f32 - 2.0,
                radius - 1.0,
            );
            let (mut r, mut g, mut b) = PANEL_BG;
            let mut a = 244.0f32;
            if (x as f32) < 5.0 * scale {
                (r, g, b) = accent;
                a = 255.0;
            } else if edge < 1.0 {
                (r, g, b) = (70, 70, 80);
                a = 255.0;
            }
            blend_px(&mut buf, w, x, y, r, g, b, (a * cov) as u8);
        }
    }

    let pad = PAD * scale;
    let icon_box = ICON_BOX * scale;
    let icon_x = pad + 4.0 * scale;
    let icon_y = pad;
    match icon {
        Some(icon) => draw_icon(&mut buf, w, icon, icon_x, icon_y, icon_box, 10.0 * scale),
        None => {
            let letter = req
                .name
                .chars()
                .find(|c| c.is_alphanumeric())
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            draw_letter_tile(
                &mut buf,
                w,
                &letter,
                icon_x,
                icon_y,
                icon_box,
                10.0 * scale,
                accent,
            );
        }
    }

    let text_x = icon_x + icon_box + 12.0 * scale;
    let text_w = w as f32 - text_x - pad;
    draw_text(
        &mut buf,
        w,
        h,
        &title,
        text_x,
        pad,
        text_w,
        24.0 * scale,
        16.0 * scale,
        true,
        (245, 245, 248),
        false,
    );
    draw_text_wrap(
        &mut buf,
        w,
        h,
        &body,
        text_x,
        pad + 26.0 * scale,
        text_w,
        40.0 * scale,
        12.5 * scale,
        false,
        (168, 170, 180),
    );

    // Buttons, right-aligned.
    let btn_y = h as f32 - pad - BTN_H * scale;
    let mut btn_x = w as f32 - pad - row_w;
    let mut buttons = [BtnRect::default(); 3];
    for (index, (label, bw)) in labels.iter().zip(btn_widths.iter()).enumerate() {
        let rect = BtnRect {
            x: btn_x as i32,
            y: btn_y as i32,
            w: *bw as i32,
            h: (BTN_H * scale) as i32,
        };
        buttons[index] = rect;
        draw_button(
            &mut buf,
            w,
            h,
            rect,
            label,
            index == 0,
            hover == Some(index),
            accent,
            scale,
        );
        btn_x += bw + gap;
    }

    (buf, w, h, buttons)
}

fn draw_button(
    buf: &mut [u8],
    w: i32,
    h: i32,
    rect: BtnRect,
    label: &str,
    primary: bool,
    hovered: bool,
    accent: (u8, u8, u8),
    scale: f32,
) {
    let radius = 8.0 * scale;
    let (fill, text_color) = if primary {
        let lift = if hovered { 24 } else { 0 };
        (
            (
                accent.0.saturating_add(lift),
                accent.1.saturating_add(lift),
                accent.2.saturating_add(lift),
            ),
            (255, 255, 255),
        )
    } else if hovered {
        ((52, 52, 62), (240, 240, 245))
    } else {
        ((38, 38, 46), (220, 220, 228))
    };
    for y in 0..rect.h {
        for x in 0..rect.w {
            let cov = rounded_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                rect.w as f32,
                rect.h as f32,
                radius,
            );
            if cov <= 0.0 {
                continue;
            }
            let edge = rounded_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                rect.w as f32 - 2.0,
                rect.h as f32 - 2.0,
                radius - 1.0,
            );
            let (r, g, b) = if !primary && edge < 1.0 {
                (70, 70, 80)
            } else {
                fill
            };
            blend_px(buf, w, rect.x + x, rect.y + y, r, g, b, (255.0 * cov) as u8);
        }
    }
    draw_text(
        buf,
        w,
        h,
        label,
        rect.x as f32,
        rect.y as f32,
        rect.w as f32,
        rect.h as f32,
        13.0 * scale,
        true,
        text_color,
        true,
    );
}

fn draw_icon(
    buf: &mut [u8],
    w: i32,
    icon: &IconImage,
    tx: f32,
    ty: f32,
    box_size: f32,
    radius: f32,
) {
    let box_px = box_size as i32;
    for y in 0..box_px {
        for x in 0..box_px {
            let cov = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, box_size, box_size, radius);
            if cov <= 0.0 {
                continue;
            }
            let sx = ((x as f32 / box_size) * icon.size as f32) as i32;
            let sy = ((y as f32 / box_size) * icon.size as f32) as i32;
            let si = ((sy.clamp(0, icon.size - 1) * icon.size + sx.clamp(0, icon.size - 1)) * 4)
                as usize;
            let (b, g, r) = (icon.bgra[si], icon.bgra[si + 1], icon.bgra[si + 2]);
            blend_px(
                buf,
                w,
                tx as i32 + x,
                ty as i32 + y,
                r,
                g,
                b,
                (255.0 * cov) as u8,
            );
        }
    }
}

fn draw_letter_tile(
    buf: &mut [u8],
    w: i32,
    letter: &str,
    tx: f32,
    ty: f32,
    box_size: f32,
    radius: f32,
    accent: (u8, u8, u8),
) {
    let box_px = box_size as i32;
    for y in 0..box_px {
        for x in 0..box_px {
            let cov = rounded_coverage(x as f32 + 0.5, y as f32 + 0.5, box_size, box_size, radius);
            if cov > 0.0 {
                blend_px(
                    buf,
                    w,
                    tx as i32 + x,
                    ty as i32 + y,
                    accent.0,
                    accent.1,
                    accent.2,
                    (255.0 * cov) as u8,
                );
            }
        }
    }
    let h = (buf.len() / 4 / w as usize) as i32;
    draw_text(
        buf,
        w,
        h,
        letter,
        tx,
        ty,
        box_size,
        box_size,
        22.0,
        true,
        (255, 255, 255),
        true,
    );
}

/// Coverage (0..1) of a rounded rect spanning [0,w]x[0,h] at point (x,y).
fn rounded_coverage(x: f32, y: f32, w: f32, h: f32, radius: f32) -> f32 {
    let cx = (x - w / 2.0).abs() - (w / 2.0 - radius);
    let cy = (y - h / 2.0).abs() - (h / 2.0 - radius);
    let dist = (cx.max(0.0).powi(2) + cy.max(0.0).powi(2)).sqrt() + cx.max(cy).min(0.0) - radius;
    (0.5 - dist).clamp(0.0, 1.0)
}

fn blend_px(buf: &mut [u8], w: i32, x: i32, y: i32, r: u8, g: u8, b: u8, a: u8) {
    if a == 0 || x < 0 || y < 0 || x >= w {
        return;
    }
    let i = ((y * w + x) * 4) as usize;
    if i + 3 >= buf.len() {
        return;
    }
    let af = a as f32 / 255.0;
    let inv = 1.0 - af;
    buf[i] = (b as f32 * af + buf[i] as f32 * inv) as u8;
    buf[i + 1] = (g as f32 * af + buf[i + 1] as f32 * inv) as u8;
    buf[i + 2] = (r as f32 * af + buf[i + 2] as f32 * inv) as u8;
    buf[i + 3] = (a as f32 + buf[i + 3] as f32 * inv) as u8;
}

fn make_font(px: f32, bold: bool) -> windows::Win32::Graphics::Gdi::HFONT {
    unsafe {
        CreateFontW(
            -(px as i32),
            0,
            0,
            0,
            if bold {
                FW_BOLD.0 as i32
            } else {
                FW_NORMAL.0 as i32
            },
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            PROOF_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            w!("Segoe UI"),
        )
    }
}

fn measure_text_width(text: &str, px: f32, bold: bool) -> f32 {
    unsafe {
        let dc = GetDC(None);
        let font = make_font(px, bold);
        let old = SelectObject(dc, font.into());
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &wide, &mut size);
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        ReleaseDC(None, dc);
        size.cx as f32
    }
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
    center: bool,
) {
    let flags = if center {
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS
    } else {
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS
    };
    draw_text_mask(buf, w, h, text, x, y, width, height, px, bold, color, flags);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_wrap(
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
    draw_text_mask(
        buf,
        w,
        h,
        text,
        x,
        y,
        width,
        height,
        px,
        bold,
        color,
        DT_LEFT | DT_TOP | DT_WORDBREAK,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_text_mask(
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
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    unsafe {
        let tw = width.ceil() as i32;
        let th = height.ceil() as i32;
        if tw <= 0 || th <= 0 {
            return;
        }
        let screen_dc = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen_dc));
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
        let Ok(bitmap) = CreateDIBSection(
            Some(dc),
            &info,
            windows::Win32::Graphics::Gdi::DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        ) else {
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen_dc);
            return;
        };
        let old_bmp = SelectObject(dc, bitmap.into());
        let font = make_font(px, bold);
        let old_font = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FFFFFF));
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: tw,
            bottom: th,
        };
        DrawTextW(dc, &mut wide, &mut rect, flags);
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
    fn prompt_texts_are_localized_with_the_game_name() {
        let (title, body, buttons) =
            prompt_texts(Language::PtBr, PromptKind::Undetected, "Hollow Knight: Silksong");
        assert_eq!(title, "Jogo não detectado");
        assert!(body.contains("Hollow Knight: Silksong"));
        assert_eq!(buttons.len(), 3);
        assert_eq!(buttons[0], "Adicionar e gravar");
        let (title, body, buttons) = prompt_texts(Language::En, PromptKind::Undetected, "Elden Ring");
        assert_eq!(title, "Game not detected");
        assert!(body.contains("Elden Ring"));
        assert_eq!(buttons[2], "Ignore");
    }

    #[test]
    fn admin_prompt_texts_are_localized_with_two_buttons() {
        let (title, body, buttons) =
            prompt_texts(Language::PtBr, PromptKind::Admin { likely: false }, "Fortnite");
        assert_eq!(title, "Jogo como administrador");
        assert!(body.contains("Fortnite roda como administrador"), "{body}");
        assert_eq!(buttons, vec!["Reiniciar como administrador", "Ignorar"]);
        let (_, body, _) = prompt_texts(Language::PtBr, PromptKind::Admin { likely: true }, "Fortnite");
        assert!(body.contains("parece rodar como administrador"), "{body}");
        let (title, body, buttons) =
            prompt_texts(Language::En, PromptKind::Admin { likely: false }, "Fortnite");
        assert_eq!(title, "Game running as administrator");
        assert!(body.contains("Fortnite is running as administrator"), "{body}");
        assert_eq!(buttons, vec!["Restart as administrator", "Ignore"]);
        let (_, body, _) = prompt_texts(Language::En, PromptKind::Admin { likely: true }, "Fortnite");
        assert!(body.contains("seems to be running as administrator"), "{body}");
    }

    #[test]
    fn prompt_renders_opaque_panel_with_three_buttons() {
        let req = PromptRequest {
            kind: PromptKind::Undetected,
            exe: "Hollow Knight Silksong.exe".into(),
            name: "Hollow Knight: Silksong".into(),
            ignore_key: "hollow knight silksong.exe".into(),
            pid: 0,
            language: Language::PtBr,
            accent_color: "#c20114".into(),
        };
        let (buf, w, h, buttons) = render_prompt(&req, None, None, 1.0);
        assert_eq!(buf.len(), (w * h * 4) as usize);
        let center = ((h / 2 * w + w / 2) * 4) as usize;
        assert!(buf[center + 3] > 200, "panel center should be opaque");
        for button in buttons {
            assert!(button.w > 40 && button.h > 20);
            assert!(button.contains(button.x + 2, button.y + 2));
        }
        // Buttons do not overlap.
        assert!(buttons[0].x + buttons[0].w <= buttons[1].x);
        assert!(buttons[1].x + buttons[1].w <= buttons[2].x);
    }

    #[test]
    fn admin_prompt_renders_two_buttons_and_an_empty_third_slot() {
        let req = PromptRequest {
            kind: PromptKind::Admin { likely: false },
            exe: "FortniteClient-Win64-Shipping.exe".into(),
            name: "Fortnite".into(),
            ignore_key: "fortniteclient-win64-shipping.exe".into(),
            pid: 0,
            language: Language::PtBr,
            accent_color: "#c20114".into(),
        };
        let (buf, w, h, buttons) = render_prompt(&req, None, None, 1.0);
        assert_eq!(buf.len(), (w * h * 4) as usize);
        assert!(buttons[0].w > 40 && buttons[0].h > 20);
        assert!(buttons[1].w > 40 && buttons[1].h > 20);
        assert!(buttons[0].x + buttons[0].w <= buttons[1].x);
        // The unused third slot hit-tests nothing.
        assert_eq!((buttons[2].w, buttons[2].h), (0, 0));
        assert!(!buttons[2].contains(buttons[2].x, buttons[2].y));
    }
}
