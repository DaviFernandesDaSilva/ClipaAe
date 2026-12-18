//! Win32 system tray icon and context menu for `clipaae-recorder`.
use std::path::Path;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

use encore_common::ipc;
use encore_common::ipc::ScreenRecordingState;
use encore_common::tray_icon::{render_tray_bgra_premul, TrayBadge, ICON_DIM};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject, HBITMAP};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_RESPECT_QUIET_TIME, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW, Shell_NotifyIconW,
    ShellExecuteW, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    ICONINFO, MF_GRAYED, MF_SEPARATOR, MF_STRING, SW_SHOWNORMAL, SetForegroundWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TrackPopupMenu, WM_APP, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
    HICON, KillTimer, SetTimer,
};
use windows::core::{HSTRING, PCWSTR, w};

pub const WM_TRAY_CALLBACK: u32 = WM_APP + 1;
pub const RETRY_TIMER: usize = 1;
pub const BALLOON_RETRY_TIMER: usize = 2;
pub const CMD_STATUS: usize = 1001;
pub const CMD_SAVE_CLIP: usize = 1002;
pub const CMD_OPEN_UI: usize = 1003;
pub const CMD_OPEN_FOLDER: usize = 1004;
pub const CMD_QUIT: usize = 1005;
pub const CMD_TOGGLE_RECORDING: usize = 1006;
pub const CMD_ADD_GAME: usize = 1007;
pub const CMD_IGNORE_GAME: usize = 1008;
pub const CMD_RESTART_ADMIN: usize = 1009;
pub const CMD_IGNORE_ADMIN_GAME: usize = 1010;

fn encode_tip(text: &str) -> [u16; 128] {
    encode_fixed(text)
}

/// NUL-terminated UTF-16 in a fixed shell buffer, truncated to fit.
fn encode_fixed<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0u16; N];
    for (i, ch) in text.encode_utf16().take(N - 1).enumerate() {
        buf[i] = ch;
    }
    buf
}

fn create_clipaae_icon(badge: TrayBadge) -> Option<HICON> {
    const W: i32 = ICON_DIM as i32;
    let bgra = render_tray_bgra_premul(badge);
    let mask = vec![0u8; (W * W / 8) as usize];
    unsafe {
        let color_bmp: HBITMAP = CreateBitmap(W, W, 1, 32, Some(bgra.as_ptr().cast()));
        let mask_bmp: HBITMAP = CreateBitmap(W, W, 1, 1, Some(mask.as_ptr().cast()));
        let info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color_bmp.into());
        let _ = DeleteObject(mask_bmp.into());
        icon
    }
}

pub struct TrayIcon {
    hwnd: HWND,
    icon: Option<HICON>,
    badge: TrayBadge,
    visible: bool,
    added: bool,
    tooltip: String,
    pending_balloon: Option<(String, String, usize)>,
    /// Command a balloon click runs: save announcements open the
    /// clips folder; admin/publish notices open the UI banner.
    balloon_click_cmd: usize,
    #[cfg(test)]
    notify_override: Option<fn(NOTIFY_ICON_MESSAGE, &NOTIFYICONDATAW) -> bool>,
}

impl TrayIcon {
    pub fn new(hwnd: HWND, tooltip: &str, badge: TrayBadge, visible: bool) -> Self {
        let mut s = Self {
            hwnd,
            icon: None,
            badge,
            visible,
            added: false,
            tooltip: tooltip.to_string(),
            pending_balloon: None,
            balloon_click_cmd: CMD_OPEN_FOLDER,
            #[cfg(test)]
            notify_override: None,
        };
        if visible {
            s.add_icon(tooltip, badge);
        }
        s
    }

    fn notify(&self, message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        #[cfg(test)]
        if let Some(notify) = self.notify_override {
            return notify(message, data);
        }
        unsafe { Shell_NotifyIconW(message, data).as_bool() }
    }

    fn update_retry_timer(&self) {
        unsafe {
            if self.visible && !self.added {
                // Login can start the recorder before Explorer has a notification area.
                // Retry only while missing; normal recording does not poll the shell.
                SetTimer(Some(self.hwnd), RETRY_TIMER, 2_000, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), RETRY_TIMER);
            }
        }
    }

    fn add_icon(&mut self, tooltip: &str, badge: TrayBadge) {
        self.tooltip = tooltip.to_string();
        if self.added || !self.visible {
            return;
        }
        let Some(icon) = create_clipaae_icon(badge) else {
            self.update_retry_timer();
            return;
        };
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_MESSAGE | NIF_TIP | NIF_ICON,
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: icon,
            szTip: encode_tip(tooltip),
            ..Default::default()
        };
        let added = self.notify(NIM_ADD, &nid);
        if let Some(old) = self.icon.replace(icon) {
            unsafe { let _ = DestroyIcon(old); }
        }
        self.badge = badge;
        self.added = added;
        self.update_retry_timer();
    }

    pub fn set_visible(&mut self, visible: bool, tooltip: &str, badge: TrayBadge) {
        self.visible = visible;
        if visible {
            self.set_state(tooltip, badge);
        } else {
            if self.added {
                let nid = NOTIFYICONDATAW {
                    cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                    hWnd: self.hwnd,
                    uID: 1,
                    ..Default::default()
                };
                self.notify(NIM_DELETE, &nid);
            }
            self.added = false;
            self.pending_balloon = None;
            unsafe { let _ = KillTimer(Some(self.hwnd), BALLOON_RETRY_TIMER); }
            if let Some(ic) = self.icon.take() {
                unsafe { let _ = DestroyIcon(ic); }
            }
            self.update_retry_timer();
        }
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn retry(&mut self, tooltip: &str, badge: TrayBadge) {
        if !self.added {
            self.add_icon(tooltip, badge);
        }
    }

    pub fn taskbar_created(&mut self, tooltip: &str, badge: TrayBadge) {
        // Explorer discarded every registered icon, even if NIM_ADD succeeded before.
        self.added = false;
        self.add_icon(tooltip, badge);
    }

    pub fn set_state(&mut self, tooltip: &str, badge: TrayBadge) {
        self.tooltip = tooltip.to_string();
        if !self.visible {
            return;
        }
        if !self.added {
            self.add_icon(tooltip, badge);
            return;
        }
        let mut flags = NIF_TIP;
        let mut new_icon = None;
        if badge != self.badge || self.icon.is_none() {
            new_icon = create_clipaae_icon(badge);
            if new_icon.is_some() {
                flags |= NIF_ICON;
            }
        }
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: flags,
            hIcon: new_icon.or(self.icon).unwrap_or_default(),
            szTip: encode_tip(tooltip),
            ..Default::default()
        };
        let modified = self.notify(NIM_MODIFY, &nid);
        if let Some(ic) = new_icon {
            if let Some(old) = self.icon.replace(ic) {
                unsafe { let _ = DestroyIcon(old); }
            }
            self.badge = badge;
        }
        if !modified {
            self.added = false;
            self.add_icon(tooltip, badge);
        }
    }

    fn send_balloon(&mut self, title: &str, body: &str) -> bool {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            uFlags: NIF_INFO,
            szInfoTitle: encode_fixed(title),
            szInfo: encode_fixed(body),
            dwInfoFlags: NIIF_INFO | NIIF_RESPECT_QUIET_TIME,
            ..Default::default()
        };
        if self.notify(NIM_MODIFY, &nid) {
            return true;
        }
        self.added = false;
        self.update_retry_timer();
        false
    }

    /// Announce a finished save through the tray icon. Windows renders the
    /// balloon as a toast and keeps it in the notification center; quiet-time
    /// rules still apply. Returns false when the balloon was not shown now:
    /// a hidden tray announces nothing by design, while a visible tray
    /// whose icon is not registered yet (or whose balloon the shell just
    /// rejected) gets one retry ~300 ms later instead of dropping the
    /// notice silently — the old behaviour lost the first balloon after
    /// launch whenever the icon had not settled yet.
    pub fn show_notification(&mut self, title: &str, body: &str) -> bool {
        self.show_notification_with_click(title, body, CMD_OPEN_FOLDER)
    }

    /// Like [`Self::show_notification`], but clicking the balloon
    /// opens the ClipaAe UI (where the admin/publish banner lives)
    /// instead of the clips folder.
    pub fn show_notification_open_ui(&mut self, title: &str, body: &str) -> bool {
        self.show_notification_with_click(title, body, CMD_OPEN_UI)
    }

    fn show_notification_with_click(&mut self, title: &str, body: &str, click_cmd: usize) -> bool {
        self.balloon_click_cmd = click_cmd;
        if !self.visible {
            return false;
        }
        if !self.added {
            let tip = self.tooltip.clone();
            self.add_icon(&tip, self.badge);
        }
        if self.added && self.send_balloon(title, body) {
            self.pending_balloon = None;
            return true;
        }
        eprintln!(
            "ClipaAe tray: balloon not shown (icon registered: {}); retrying once in 300 ms",
            self.added
        );
        self.pending_balloon = Some((title.to_string(), body.to_string(), click_cmd));
        unsafe { SetTimer(Some(self.hwnd), BALLOON_RETRY_TIMER, 300, None); }
        false
    }

    /// Fire the single balloon retry scheduled by `show_notification`.
    pub fn retry_notification(&mut self) {
        unsafe { let _ = KillTimer(Some(self.hwnd), BALLOON_RETRY_TIMER); }
        let Some((title, body, click_cmd)) = self.pending_balloon.take() else { return };
        self.balloon_click_cmd = click_cmd;
        if !self.visible {
            return;
        }
        if !self.added {
            let tip = self.tooltip.clone();
            self.add_icon(&tip, self.badge);
        }
        if !(self.added && self.send_balloon(&title, &body)) {
            eprintln!(
                "ClipaAe tray: balloon retry failed; tray notice dropped (sound/overlay unaffected)"
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_callback(&self, lparam: LPARAM, status_line: &str, hotkey: &str, screen: ScreenRecordingState, clipper_enabled: bool, recording_key: &str, language: encore_common::Language, undetected_game: Option<&str>, admin_game: Option<&encore_common::ipc::AdminGameStatus>) -> Option<usize> {
        let msg = (lparam.0 as u32) & 0xffff;
        if msg == WM_LBUTTONDBLCLK {
            return Some(CMD_OPEN_UI);
        }
        if msg == NIN_BALLOONUSERCLICK {
            // Save announcements point at the file just written;
            // admin/publish notices point at the UI banner.
            return Some(self.balloon_click_cmd);
        }
        if msg != WM_RBUTTONUP {
            return None;
        }
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return None };
            let status_h = HSTRING::from(status_line);
            let pt = language.is_pt_br();
            let save_h = HSTRING::from(format!("{} ({hotkey})", if pt { "Salvar clip" } else { "Save Clip" }));
            let _ = AppendMenuW(menu, MF_STRING | MF_GRAYED, CMD_STATUS, PCWSTR(status_h.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            if clipper_enabled {
                let _ = AppendMenuW(menu, MF_STRING, CMD_SAVE_CLIP, PCWSTR(save_h.as_ptr()));
            }
            if let Some(admin) = admin_game {
                // The elevated game is unreachable until ClipaAe
                // restarts as administrator; offer that (and ignoring
                // the game) right from the tray.
                let restart_h = HSTRING::from(if pt {
                    "Reiniciar como administrador"
                } else {
                    "Restart as administrator"
                });
                let _ = AppendMenuW(menu, MF_STRING, CMD_RESTART_ADMIN, PCWSTR(restart_h.as_ptr()));
                let ignore_h = HSTRING::from(if pt {
                    format!("Ignorar {}", admin.name)
                } else {
                    format!("Ignore {}", admin.name)
                });
                let _ = AppendMenuW(menu, MF_STRING, CMD_IGNORE_ADMIN_GAME, PCWSTR(ignore_h.as_ptr()));
            } else if let Some(exe) = undetected_game {
                // Backup path for the undetected-game prompt (e.g. it was
                // missed over an exclusive-fullscreen game).
                let pretty = encore_common::pretty_game_name(exe);
                let add_h = HSTRING::from(if pt {
                    format!("Adicionar {pretty} aos jogos")
                } else {
                    format!("Add {pretty} to games")
                });
                let _ = AppendMenuW(menu, MF_STRING, CMD_ADD_GAME, PCWSTR(add_h.as_ptr()));
                let ignore_h = HSTRING::from(if pt {
                    format!("Ignorar {pretty}")
                } else {
                    format!("Ignore {pretty}")
                });
                let _ = AppendMenuW(menu, MF_STRING, CMD_IGNORE_GAME, PCWSTR(ignore_h.as_ptr()));
            }
            let recording = if screen == ScreenRecordingState::Idle {
                if pt { "Iniciar gravação" } else { "Start Recording" }
            } else if pt { "Parar gravação" } else { "Stop Recording" };
            let shortcut = HSTRING::from(format!("{recording} ({recording_key})"));
            let flags = if screen == ScreenRecordingState::Saving { MF_STRING | MF_GRAYED } else { MF_STRING };
            let _ = AppendMenuW(menu, flags, CMD_TOGGLE_RECORDING, PCWSTR(shortcut.as_ptr()));
            let open_h = HSTRING::from(if pt { "Abrir o ClipaAe" } else { "Open ClipaAe" });
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_UI, PCWSTR(open_h.as_ptr()));
            let folder_h = HSTRING::from(if pt { "Abrir pasta de clips" } else { "Open Clips Folder" });
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_FOLDER, PCWSTR(folder_h.as_ptr()));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let quit_h = HSTRING::from(if pt { "Sair do ClipaAe" } else { "Quit ClipaAe" });
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, PCWSTR(quit_h.as_ptr()));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, None, self.hwnd, None);
            let _ = DestroyMenu(menu);
        }
        None
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), RETRY_TIMER);
            let _ = KillTimer(Some(self.hwnd), BALLOON_RETRY_TIMER);
        }
        if self.added {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: 1,
                ..Default::default()
            };
            self.notify(NIM_DELETE, &nid);
        }
        if let Some(ic) = self.icon.take() {
            unsafe {
                let _ = DestroyIcon(ic);
            }
        }
    }
}

/// Locate the ClipaAe UI executable next to this binary (the
/// recorder and the UI ship side by side, one level apart in dev).
pub fn find_ui_exe() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    for base in exe.ancestors().skip(1).take(2) {
        for name in ["ClipaAe.exe", "clipaae-ui.exe"] {
            let cand = base.join(name);
            if cand.exists() {
                return Some(cand);
            }
        }
    }
    None
}

/// Ask ClipaAe to restart as administrator. A running UI accepts the
/// wake command and performs the elevated relaunch itself; with no UI
/// running, the recorder launches the UI elevated directly. The new
/// elevated instance replaces this recorder, so nothing here needs to
/// shut the recorder down. A declined UAC prompt changes nothing.
pub fn request_admin_restart() {
    if ipc::send_ui_command("restart-admin").unwrap_or(false) {
        return;
    }
    let Some(ui_exe) = find_ui_exe() else {
        eprintln!("ClipaAe: admin restart requested but the UI executable was not found");
        return;
    };
    match encore_common::processes::relaunch_as_administrator(
        &ui_exe,
        &[encore_common::processes::ADMIN_RELAUNCH_ARG.to_string()],
    ) {
        Ok(()) => eprintln!("ClipaAe: elevated UI launched; it will replace this recorder"),
        Err(encore_common::processes::AdminRelaunchError::Cancelled) => {
            eprintln!("ClipaAe: administrator restart declined at the UAC prompt");
        }
        Err(encore_common::processes::AdminRelaunchError::Failed(error)) => {
            eprintln!("ClipaAe: administrator restart failed: {error}");
        }
    }
}

/// Wake an already-running library, otherwise launch the ClipaAe UI executable
/// next to this binary, falling back to opening `clips_dir`.
pub fn launch_ui_or_folder(clips_dir: &Path) {
    if ipc::send_ui_command("show").unwrap_or(false) { return; }
    if let Some(cand) = find_ui_exe() {
        if Command::new(cand).creation_flags(0x0800_0000).stdin(Stdio::null())
                .stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok() {
            return;
        }
    }
    open_folder(clips_dir);
}

/// A library close never stops recording. An explicit native Quit requests both exits.
pub fn close_ui() { let _ = ipc::send_ui_command("quit"); }

pub fn open_folder(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    let h = HSTRING::from(path.as_os_str());
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), PCWSTR(h.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

#[allow(dead_code)]
fn _unused_wparam(_: WPARAM) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

    #[derive(Default)]
    struct Shell {
        fail_add: bool,
        fail_modify: bool,
        calls: Vec<NOTIFY_ICON_MESSAGE>,
        tooltip: String,
        info_title: String,
        info_body: String,
        info_flags: u32,
    }

    thread_local! { static SHELL: RefCell<Shell> = RefCell::default(); }

    fn decode<const N: usize>(buf: &[u16; N]) -> String {
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
        SHELL.with_borrow_mut(|shell| {
            shell.calls.push(message);
            shell.tooltip = decode(&data.szTip);
            if data.uFlags.0 & NIF_INFO.0 != 0 {
                shell.info_title = decode(&data.szInfoTitle);
                shell.info_body = decode(&data.szInfo);
                shell.info_flags = data.dwInfoFlags.0;
            }
            !(message == NIM_ADD && shell.fail_add || message == NIM_MODIFY && shell.fail_modify)
        })
    }

    #[test]
    fn tray_recovers_from_login_failure_and_explorer_restart_without_unhiding() {
        // Use a real hidden window/timer, but simulate the shell being unavailable
        // without restarting the user's Explorer or changing their notification area.
        let hwnd = crate::windows_runtime::create_message_window();
        let mut tray = TrayIcon::new(hwnd, "Ready", TrayBadge::Ready, false);
        tray.notify_override = Some(notify);
        SHELL.with_borrow_mut(|shell| *shell = Shell { fail_add: true, ..Default::default() });

        tray.set_visible(true, "Ready", TrayBadge::Ready);
        assert!(tray.visible && !tray.added);
        tray.retry("Recording", TrayBadge::Recording);
        assert!(!tray.added);
        SHELL.with_borrow_mut(|shell| shell.fail_add = false);
        tray.retry("Recording", TrayBadge::Recording);
        assert!(tray.added);
        assert_eq!(tray.badge, TrayBadge::Recording);
        SHELL.with_borrow(|shell| assert_eq!(shell.tooltip, "Recording"));
        let count = SHELL.with_borrow(|shell| shell.calls.len());
        tray.retry("Recording", TrayBadge::Recording);
        SHELL.with_borrow(|shell| assert_eq!(shell.calls.len(), count));

        tray.taskbar_created("Ready again", TrayBadge::Ready);
        assert!(tray.added);
        SHELL.with_borrow(|shell| {
            assert_eq!(shell.calls.last(), Some(&NIM_ADD));
            assert_eq!(shell.tooltip, "Ready again");
        });
        SHELL.with_borrow_mut(|shell| shell.fail_modify = true);
        tray.set_state("Changed", TrayBadge::Recording);
        assert!(tray.added);
        SHELL.with_borrow(|shell| assert!(shell.calls.ends_with(&[NIM_MODIFY, NIM_ADD])));

        // Hiding while a retry is pending must cancel recovery, including later broadcasts.
        SHELL.with_borrow_mut(|shell| shell.fail_add = true);
        tray.taskbar_created("Ready", TrayBadge::Ready);
        assert!(!tray.added);
        tray.set_visible(false, "Ready", TrayBadge::Ready);
        let count = SHELL.with_borrow(|shell| shell.calls.len());
        tray.taskbar_created("Ready", TrayBadge::Ready);
        tray.retry("Ready", TrayBadge::Ready);
        tray.set_state("Recording", TrayBadge::Recording);
        SHELL.with_borrow(|shell| assert_eq!(shell.calls.len(), count));
        assert!(!tray.added);
        drop(tray);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    #[test]
    fn save_notification_uses_the_tray_balloon_and_opens_the_folder_on_click() {
        let hwnd = crate::windows_runtime::create_message_window();
        let mut tray = TrayIcon::new(hwnd, "Ready", TrayBadge::Ready, true);
        tray.notify_override = Some(notify);
        SHELL.with_borrow_mut(|shell| *shell = Shell::default());
        tray.retry("Ready", TrayBadge::Ready);
        assert!(tray.added);

        tray.show_notification("Clip saved", "ClipaAe_VALORANT_123.mp4");
        SHELL.with_borrow(|shell| {
            assert_eq!(shell.calls.last(), Some(&NIM_MODIFY));
            assert_eq!(shell.info_title, "Clip saved");
            assert_eq!(shell.info_body, "ClipaAe_VALORANT_123.mp4");
            assert_eq!(
                shell.info_flags,
                (NIIF_INFO | NIIF_RESPECT_QUIET_TIME).0,
                "quiet-time rules must apply to save announcements"
            );
        });

        // A hidden tray announces nothing.
        tray.set_visible(false, "Ready", TrayBadge::Ready);
        let count = SHELL.with_borrow(|shell| shell.calls.len());
        tray.show_notification("Clip saved", "ignored.mp4");
        SHELL.with_borrow(|shell| assert_eq!(shell.calls.len(), count));

        // Clicking the announcement opens the clips folder.
        let click = tray.handle_callback(
            LPARAM(NIN_BALLOONUSERCLICK as isize),
            "Ready",
            "Alt+S",
            ScreenRecordingState::Idle,
            true,
            "Ctrl+Alt+R",
            encore_common::Language::PtBr,
            None,
            None,
        );
        assert_eq!(click, Some(CMD_OPEN_FOLDER));

        // Admin/publish notices open the UI banner on click instead.
        tray.set_visible(true, "Ready", TrayBadge::Ready);
        tray.show_notification_open_ui("Jogo como administrador", "Fortnite roda como administrador");
        let click = tray.handle_callback(
            LPARAM(NIN_BALLOONUSERCLICK as isize),
            "Ready",
            "Alt+S",
            ScreenRecordingState::Idle,
            true,
            "Ctrl+Alt+R",
            encore_common::Language::PtBr,
            None,
            None,
        );
        assert_eq!(click, Some(CMD_OPEN_UI));
        drop(tray);
        unsafe { DestroyWindow(hwnd).unwrap(); }
    }

    #[test]
    fn procedural_tray_icon_builds_cleanly() {
        for badge in [TrayBadge::Offline, TrayBadge::Ready, TrayBadge::Recording] {
            let ic = create_clipaae_icon(badge).expect("icon");
            unsafe {
                let _ = DestroyIcon(ic);
            }
        }
    }
}
