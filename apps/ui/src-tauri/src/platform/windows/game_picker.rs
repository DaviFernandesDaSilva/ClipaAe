//! On-demand window titles + Toolhelp filenames; no game process handles or polling.
//!
//! The picker shows "big" applications first: windows covering a good
//! share of their monitor or processes with a heavy working set. Each
//! entry carries the executable's real icon as a PNG data URL.
use std::collections::HashMap;

use encore_common::processes::{self, ProcessInfo};
use serde::Serialize;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW,
    MonitorFromWindow, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY, RGBQUAD,
};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, DrawIconEx, EnumWindows, GetClientRect, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowPlacement, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, IsZoomed, DI_NORMAL, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, HICON,
    WINDOWPLACEMENT,
};

#[derive(Debug, Serialize)]
pub struct CaptureApplication {
    exe: String,
    title: String,
    memory_mb: u64,
    fullscreen: bool,
    big: bool,
    /// The window is minimized; size/coverage use its restored rect.
    minimized: bool,
    /// A known game's process is running but no window passed the
    /// picker gates: the UI offers an explicit recovery row instead
    /// of pretending the game is not open.
    window_missing: bool,
    icon: Option<String>,
}

struct Candidate {
    pid: u32,
    title: String,
    area: u64,
    monitor_area: u64,
    owned: bool,
    minimized: bool,
}

/// A window counts as fullscreen when it covers this share of its monitor.
const FULLSCREEN_COVERAGE: f64 = 0.90;
/// A window counts as "big" at this share of its monitor, or by memory.
const BIG_COVERAGE: f64 = 0.35;
const BIG_MEMORY_MB: u64 = 200;

/// Shell surfaces and ClipaAe itself never appear in the picker.
const SHELL_DENYLIST: &[&str] = &[
    "encore-ui.exe",
    "clipaae-ui.exe",
    "clipaae-recorder.exe",
    "msedgewebview2.exe",
    "explorer.exe",
    "searchhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "textinputhost.exe",
];

/// Restored size of a minimized window from `GetWindowPlacement`'s
/// `rcNormalPosition` (`length` must carry the struct size).
fn restored_size(hwnd: HWND) -> Option<(i32, i32)> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
    let rect = placement.rcNormalPosition;
    Some((rect.right - rect.left, rect.bottom - rect.top))
}

unsafe extern "system" fn collect_window(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return true.into();
    }
    let mut pid = 0;
    GetWindowThreadProcessId(hwnd, Some(&mut pid));
    // Never send WM_GETTEXT to ClipaAe's own UI thread from the worker.
    if pid == 0 || pid == std::process::id() {
        return true.into();
    }
    // A minimized window (CS2 alt-tabbed out of exclusive
    // fullscreen) is judged by its restored size: its live client
    // rect is empty or a stub and would discard the game here.
    let minimized = IsIconic(hwnd).as_bool();
    let (width, height) = if minimized {
        let Some(size) = restored_size(hwnd) else {
            return true.into();
        };
        size
    } else {
        let mut rect = RECT::default();
        if GetClientRect(hwnd, &mut rect).is_err() {
            return true.into();
        }
        (rect.right - rect.left, rect.bottom - rect.top)
    };
    if width < 200 || height < 200 {
        return true.into();
    }
    // An empty title no longer discards the window here:
    // `select_applications` falls back to the executable's game name
    // for real main windows.
    let mut text = [0u16; 512];
    let len = GetWindowTextW(hwnd, &mut text);
    let title = if len > 0 {
        String::from_utf16_lossy(&text[..len as usize])
    } else {
        String::new()
    };
    let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor_area = if GetMonitorInfoW(monitor, &mut info).as_bool() {
        let mon = info.rcMonitor;
        (mon.right - mon.left).max(0) as u64 * (mon.bottom - mon.top).max(0) as u64
    } else {
        0
    };
    let candidates = &mut *(data.0 as *mut Vec<Candidate>);
    candidates.push(Candidate {
        pid,
        title,
        area: width.max(0) as u64 * height.max(0) as u64,
        monitor_area,
        owned: GetWindow(hwnd, GW_OWNER).is_ok(),
        minimized,
    });
    true.into()
}

/// Working-set size in MB, summed per executable name (lowercase key).
fn memory_by_exe(processes: &[ProcessInfo]) -> HashMap<String, u64> {
    let mut totals: HashMap<String, u64> = HashMap::new();
    for process in processes {
        let bytes = process_working_set(process.pid);
        if bytes > 0 {
            *totals.entry(process.exe.to_ascii_lowercase()).or_default() += bytes;
        }
    }
    totals
        .into_iter()
        .map(|(exe, bytes)| (exe, bytes / (1024 * 1024)))
        .collect()
}

fn process_working_set(pid: u32) -> u64 {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return 0;
        };
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let ok = K32GetProcessMemoryInfo(handle, &mut counters, counters.cb).as_bool();
        let _ = CloseHandle(handle);
        if ok {
            counters.WorkingSetSize as u64
        } else {
            0
        }
    }
}

/// Pure selection: dedupe by executable (preferring the main window),
/// drop shells and ClipaAe itself, classify fullscreen/big, and sort
/// fullscreen first, then by memory, then by title.
fn select_applications(
    candidates: Vec<Candidate>,
    processes: &[ProcessInfo],
    memory_mb: &HashMap<String, u64>,
) -> Vec<(CaptureApplication, u32)> {
    let filenames: HashMap<_, _> = processes.iter().map(|p| (p.pid, &p.exe)).collect();
    let default_games: std::collections::HashSet<String> = encore_common::default_games()
        .iter()
        .map(|g| g.to_ascii_lowercase())
        .collect();
    let mut selected: HashMap<String, (String, Candidate)> = HashMap::new();
    for candidate in candidates {
        let Some(exe) = filenames.get(&candidate.pid) else {
            continue;
        };
        let key = exe.to_ascii_lowercase();
        if !processes::valid_executable(exe) || SHELL_DENYLIST.contains(&key.as_str()) {
            continue;
        }
        // Empty title: accepted for a real main window (unowned
        // top-level) with the executable's game name as the title;
        // owned dialogs still need a title of their own.
        if candidate.title.trim().is_empty() && candidate.owned {
            continue;
        }
        let rank = |w: &Candidate| (!w.owned, w.area, std::cmp::Reverse(w.title.clone()));
        if selected
            .get(&key)
            .is_none_or(|(_, previous)| rank(&candidate) > rank(previous))
        {
            selected.insert(key, ((*exe).clone(), candidate));
        }
    }
    let mut result: Vec<(CaptureApplication, u32)> = selected
        .into_values()
        .map(|(exe, window)| {
            let coverage = if window.monitor_area > 0 {
                window.area as f64 / window.monitor_area as f64
            } else {
                0.0
            };
            let fullscreen = coverage >= FULLSCREEN_COVERAGE;
            let memory = memory_mb
                .get(&exe.to_ascii_lowercase())
                .copied()
                .unwrap_or(0);
            // A known/default game is always a main entry, minimized
            // or 4:3 with unreadable memory included: the initial
            // list must never hide the game the user opened this for.
            let known_game = default_games.contains(&exe.to_ascii_lowercase());
            let big = fullscreen || coverage >= BIG_COVERAGE || memory >= BIG_MEMORY_MB || known_game;
            let title = if window.title.trim().is_empty() {
                encore_common::pretty_game_name(&exe)
            } else {
                window.title
            };
            (
                CaptureApplication {
                    exe,
                    title,
                    memory_mb: memory,
                    fullscreen,
                    big,
                    minimized: window.minimized,
                    window_missing: false,
                    icon: None,
                },
                window.pid,
            )
        })
        .collect();
    result.sort_by(|(a, _), (b, _)| {
        let known = |app: &CaptureApplication| default_games.contains(&app.exe.to_ascii_lowercase());
        known(b)
            .cmp(&known(a))
            .then(b.fullscreen.cmp(&a.fullscreen))
            .then(b.memory_mb.cmp(&a.memory_mb))
            .then(a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    result
}

/// Known/default games whose process is running but whose window
/// never became a picker entry: `(exe, pid)` for the UI's recovery
/// row. Pure over the process list so the selection is testable.
fn missing_default_games(
    processes: &[ProcessInfo],
    selected_exes: &std::collections::HashSet<String>,
) -> Vec<(String, u32)> {
    let default_games: std::collections::HashSet<String> = encore_common::default_games()
        .iter()
        .map(|g| g.to_ascii_lowercase())
        .collect();
    let mut by_exe: HashMap<String, (String, u32)> = HashMap::new();
    for process in processes {
        let key = process.exe.to_ascii_lowercase();
        if !default_games.contains(&key)
            || selected_exes.contains(&key)
            || !processes::valid_executable(&process.exe)
            || SHELL_DENYLIST.contains(&key.as_str())
        {
            continue;
        }
        by_exe
            .entry(key)
            .and_modify(|(_, pid)| *pid = (*pid).min(process.pid))
            .or_insert_with(|| (process.exe.clone(), process.pid));
    }
    let mut missing: Vec<(String, u32)> = by_exe.into_values().collect();
    missing.sort_by_key(|(exe, _)| exe.to_ascii_lowercase());
    missing
}

// --- Detection diagnostic ---------------------------------------------------

unsafe extern "system" fn collect_hwnd(hwnd: HWND, data: LPARAM) -> windows::core::BOOL {
    let hwnds = &mut *(data.0 as *mut Vec<usize>);
    hwnds.push(hwnd.0 as usize);
    true.into()
}

/// Raw facts for one top-level window, including windows the picker
/// would discard. The title is never read for ClipaAe's own windows:
/// `GetWindowTextW` would send WM_GETTEXT to the UI thread.
fn window_facts(
    hwnd_raw: usize,
    by_pid_first: &HashMap<u32, String>,
    by_pid_second: &HashMap<u32, String>,
    memory_mb: &HashMap<String, u64>,
    own_pid: u32,
) -> encore_common::diagnostics::WindowFacts {
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let title = if pid == own_pid || pid == 0 {
            String::new()
        } else {
            let mut buf = [0u16; 512];
            let len = GetWindowTextW(hwnd, &mut buf);
            if len > 0 {
                String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())])
            } else {
                String::new()
            }
        };
        let mut client = RECT::default();
        let client_rect = GetClientRect(hwnd, &mut client)
            .ok()
            .map(|()| (client.right - client.left, client.bottom - client.top));
        let mut window = RECT::default();
        let window_rect = GetWindowRect(hwnd, &mut window)
            .ok()
            .map(|()| (window.left, window.top, window.right, window.bottom));
        let mut placement = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let (placement_show_cmd, normal_rect) = match GetWindowPlacement(hwnd, &mut placement) {
            Ok(()) => {
                let r = placement.rcNormalPosition;
                (Some(placement.showCmd), Some((r.left, r.top, r.right, r.bottom)))
            }
            Err(_) => (None, None),
        };
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor_area = if GetMonitorInfoW(monitor, &mut info).as_bool() {
            let mon = info.rcMonitor;
            (mon.right - mon.left).max(0) as u64 * (mon.bottom - mon.top).max(0) as u64
        } else {
            0
        };
        // Same resolution order as the live picker: first snapshot,
        // second snapshot, then the image-name fallback.
        let exe = by_pid_first
            .get(&pid)
            .or_else(|| by_pid_second.get(&pid))
            .cloned()
            .or_else(|| {
                (pid != 0 && pid != own_pid)
                    .then(|| processes::exe_name_for_pid(pid))
                    .flatten()
            });
        let memory = exe
            .as_ref()
            .and_then(|exe| memory_mb.get(&exe.to_ascii_lowercase()).copied());
        encore_common::diagnostics::WindowFacts {
            hwnd: hwnd_raw,
            pid,
            exe,
            pid_in_first_snapshot: by_pid_first.contains_key(&pid),
            pid_in_second_snapshot: by_pid_second.contains_key(&pid),
            visible: IsWindowVisible(hwnd).as_bool(),
            minimized: IsIconic(hwnd).as_bool(),
            zoomed: IsZoomed(hwnd).as_bool(),
            client_rect,
            window_rect,
            placement_show_cmd,
            normal_rect,
            style: GetWindowLongW(hwnd, GWL_STYLE) as u32,
            ex_style: GetWindowLongW(hwnd, GWL_EXSTYLE) as u32,
            owned: GetWindow(hwnd, GW_OWNER).is_ok(),
            title,
            enumerated: true,
            monitor_area,
            memory_mb: memory,
        }
    }
}

/// Copyable picker diagnostic: every top-level window with the exact
/// gate that kept it out of the picker, plus the accepted entries.
/// Separate from `running_applications`, which keeps its behaviour.
pub fn detection_diagnostic(games: &[String]) -> Result<String, String> {
    use encore_common::diagnostics::{exe_in_games, format_window_line, picker_decisions, PickerDecision};

    let processes_first = processes::snapshot();
    let by_pid_first: HashMap<u32, String> =
        processes_first.iter().map(|p| (p.pid, p.exe.clone())).collect();
    let mut hwnds: Vec<usize> = Vec::new();
    unsafe {
        EnumWindows(Some(collect_hwnd), LPARAM(&mut hwnds as *mut _ as isize))
    }
    .map_err(|e| format!("Could not enumerate windows for the picker diagnostic: {e}"))?;
    let processes_second = processes::snapshot();
    let by_pid_second: HashMap<u32, String> =
        processes_second.iter().map(|p| (p.pid, p.exe.clone())).collect();
    let memory = memory_by_exe(&processes_second);
    let own_pid = std::process::id();
    let foreground = unsafe { GetForegroundWindow() }.0 as usize;
    let facts: Vec<_> = hwnds
        .iter()
        .map(|&hwnd| window_facts(hwnd, &by_pid_first, &by_pid_second, &memory, own_pid))
        .collect();
    let decisions = picker_decisions(&facts, own_pid, SHELL_DENYLIST);

    let mut out = String::new();
    out.push_str("[game picker]\n");
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for decision in &decisions {
        *counts.entry(decision.code()).or_default() += 1;
    }
    let mut count_pairs: Vec<(&str, usize)> = counts.into_iter().collect();
    count_pairs.sort();
    out.push_str(&format!(
        "counts: {}\n",
        count_pairs
            .iter()
            .map(|(code, n)| format!("{code}={n}"))
            .collect::<Vec<_>>()
            .join(" ")
    ));
    out.push_str("accepted:\n");
    let mut accepted = 0usize;
    for (window, decision) in facts.iter().zip(&decisions) {
        let (fullscreen, big) = match decision {
            PickerDecision::Listed { fullscreen } => (*fullscreen, true),
            PickerDecision::HiddenNotBig { fullscreen } => (*fullscreen, false),
            PickerDecision::Discarded(_) => continue,
        };
        accepted += 1;
        out.push_str(&format!(
            "- exe={} title=\"{}\" fullscreen={} big={} minimized={} coverage={:.3} memory_mb={}\n",
            window.exe.as_deref().unwrap_or("-"),
            window.title.chars().take(80).collect::<String>(),
            fullscreen,
            big,
            window.minimized,
            window.coverage(),
            window.memory_mb.map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
        ));
    }
    if accepted == 0 {
        out.push_str("none\n");
    }
    out.push_str("windows:\n");
    let default_games = encore_common::default_games();
    let priority = |window: &encore_common::diagnostics::WindowFacts, decision: &PickerDecision| -> u8 {
        let exe = window.exe.as_deref().unwrap_or_default();
        if exe_in_games(exe, games) {
            0
        } else if exe_in_games(exe, &default_games) {
            1
        } else if !matches!(decision, PickerDecision::Discarded(_)) {
            2
        } else if window.hwnd == foreground {
            3
        } else {
            4
        }
    };
    let mut order: Vec<usize> = (0..facts.len()).collect();
    order.sort_by_key(|&i| (priority(&facts[i], &decisions[i]), std::cmp::Reverse(facts[i].client_area())));
    const MAX_DETAIL_LINES: usize = 100;
    for &i in order.iter().take(MAX_DETAIL_LINES) {
        out.push_str(&format!(
            "- decision={} {}\n",
            decisions[i].code(),
            format_window_line(&facts[i])
        ));
    }
    if order.len() > MAX_DETAIL_LINES {
        out.push_str(&format!(
            "({} more windows omitted; counts above cover all {})\n",
            order.len() - MAX_DETAIL_LINES,
            order.len()
        ));
    }
    Ok(out)
}

pub fn running_applications() -> Result<Vec<CaptureApplication>, String> {
    let mut processes = processes::snapshot();
    let mut candidates = Vec::<Candidate>::new();
    unsafe {
        EnumWindows(
            Some(collect_window),
            LPARAM(&mut candidates as *mut _ as isize),
        )
    }
    .map_err(|e| format!("Could not list running applications: {e}"))?;
    // Snapshot race: a window whose pid the first snapshot missed
    // gets a second snapshot, then the image-name fallback, instead
    // of vanishing from the list.
    let known_pids: std::collections::HashSet<u32> = processes.iter().map(|p| p.pid).collect();
    let missing_pids: Vec<u32> = candidates
        .iter()
        .map(|c| c.pid)
        .filter(|pid| !known_pids.contains(pid))
        .collect();
    if !missing_pids.is_empty() {
        let second = processes::snapshot();
        let second_by_pid: HashMap<u32, &ProcessInfo> =
            second.iter().map(|p| (p.pid, p)).collect();
        for pid in missing_pids {
            if let Some(process) = second_by_pid.get(&pid) {
                processes.push(ProcessInfo {
                    pid: process.pid,
                    parent: process.parent,
                    exe: process.exe.clone(),
                });
            } else if let Some(exe) = processes::exe_name_for_pid(pid) {
                processes.push(ProcessInfo { pid, parent: 0, exe });
            }
        }
    }
    let memory = memory_by_exe(&processes);
    let mut icons: HashMap<String, Option<String>> = HashMap::new();
    let mut applications: Vec<CaptureApplication> =
        select_applications(candidates, &processes, &memory)
            .into_iter()
            .map(|(mut app, pid)| {
                app.icon = icons
                    .entry(app.exe.to_ascii_lowercase())
                    .or_insert_with(|| icon_data_url(pid))
                    .clone();
                app
            })
            .collect();
    // Recovery entries: a known game's process is running but no
    // window passed the gates. The UI names it and offers to add
    // the exe anyway, browse for it, or copy the diagnostic.
    let selected_exes: std::collections::HashSet<String> =
        applications.iter().map(|a| a.exe.to_ascii_lowercase()).collect();
    for (exe, pid) in missing_default_games(&processes, &selected_exes) {
        let icon = icons
            .entry(exe.to_ascii_lowercase())
            .or_insert_with(|| icon_data_url(pid))
            .clone();
        applications.push(CaptureApplication {
            title: encore_common::pretty_game_name(&exe),
            memory_mb: memory.get(&exe.to_ascii_lowercase()).copied().unwrap_or(0),
            exe,
            fullscreen: false,
            big: true,
            minimized: false,
            window_missing: true,
            icon,
        });
    }
    Ok(applications)
}

// --- Executable icons ------------------------------------------------------

const ICON_SIZE: i32 = 32;

/// The executable's icon as a PNG data URL, or `None` when it cannot be
/// read (protected process, missing icon).
fn icon_data_url(pid: u32) -> Option<String> {
    let icon = load_icon(pid)?;
    let rgba = render_icon_rgba(icon, ICON_SIZE);
    unsafe {
        let _ = DestroyIcon(icon);
    }
    let rgba = rgba?;
    let png = encode_png_rgba(ICON_SIZE as u32, ICON_SIZE as u32, &rgba);
    Some(format!("data:image/png;base64,{}", base64_encode(&png)))
}

fn load_icon(pid: u32) -> Option<HICON> {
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
            None
        } else {
            Some(info.hIcon)
        }
    }
}

/// Render the icon over black and over white, then recover straight
/// (unpremultiplied) RGBA: alpha = 255 - (white - black), colour =
/// black / alpha. Works for both alpha icons and legacy mask icons.
fn render_icon_rgba(icon: HICON, size: i32) -> Option<Vec<u8>> {
    let on_black = render_icon_over(icon, size, 0)?;
    let on_white = render_icon_over(icon, size, 255)?;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for i in (0..rgba.len()).step_by(4) {
        // DIB pixels are BGRA; alpha from the strongest channel difference.
        let diff = (0..3)
            .map(|c| on_white[i + c].saturating_sub(on_black[i + c]))
            .max()
            .unwrap_or(0);
        let alpha = 255 - diff;
        rgba[i + 3] = alpha;
        if alpha > 0 {
            for c in 0..3 {
                // Unpremultiply: black render holds colour * alpha.
                rgba[i + (2 - c)] = ((on_black[i + c] as u32 * 255) / alpha as u32).min(255) as u8;
            }
        }
    }
    Some(rgba)
}

fn render_icon_over(icon: HICON, size: i32, background: u8) -> Option<Vec<u8>> {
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
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        for px in pixels.chunks_exact_mut(4) {
            px[0] = background;
            px[1] = background;
            px[2] = background;
            px[3] = 255;
        }
        let drawn = DrawIconEx(dc, 0, 0, icon, size, size, 0, None, DI_NORMAL);
        let bgra = pixels.to_vec();
        SelectObject(dc, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen_dc);
        drawn.ok()?;
        Some(bgra)
    }
}

// --- Minimal PNG + base64 (no new dependencies) ---------------------------

fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((width * height * 4 + height) as usize);
    for y in 0..height as usize {
        raw.push(0); // filter: none
        let row = y * width as usize * 4;
        raw.extend_from_slice(&rgba[row..row + width as usize * 4]);
    }
    let mut png = Vec::new();
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    write_chunk(&mut png, b"IHDR", &ihdr);
    write_chunk(&mut png, b"IDAT", &zlib_store(&raw));
    write_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(kind);
    crc_data.extend_from_slice(data);
    png.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

/// zlib stream of stored (uncompressed) deflate blocks.
fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut chunks = data.chunks(65535).peekable();
    if data.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        out.push(if last { 1 } else { 0 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(ALPHABET[(b[0] >> 2) as usize] as char);
        out.push(ALPHABET[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(b[2] & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn executable_filename(path: &std::path::Path) -> Result<String, String> {
    let exe = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Choose a Windows game executable (.exe).")?;
    if !processes::valid_executable(exe) {
        return Err("Choose a Windows game executable (.exe).".into());
    }
    Ok(exe.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(pid: u32, title: &str, area: u64, monitor_area: u64, owned: bool) -> Candidate {
        Candidate {
            pid,
            title: title.into(),
            area,
            monitor_area,
            owned,
            minimized: false,
        }
    }

    #[test]
    fn picker_uses_real_filenames_deduplicates_and_prefers_the_main_window() {
        let processes = vec![
            ProcessInfo {
                pid: 1,
                parent: 0,
                exe: "NewGame-Win64-Shipping.exe".into(),
            },
            ProcessInfo {
                pid: 2,
                parent: 0,
                exe: "NEWGAME-WIN64-SHIPPING.EXE".into(),
            },
            ProcessInfo {
                pid: 3,
                parent: 0,
                exe: "explorer.exe".into(),
            },
        ];
        let monitor = 1920 * 1080;
        let apps = select_applications(
            vec![
                window(1, "Crash dialog", 100000, monitor, true),
                window(1, "New Game", 50000, monitor, false),
                window(2, "Splash", 10000, monitor, false),
                window(3, "Downloads", 100000, monitor, false),
                window(99, "Departed process", 100000, monitor, false),
            ],
            &processes,
            &HashMap::new(),
        );
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].0.exe, "NewGame-Win64-Shipping.exe");
        assert_eq!(apps[0].0.title, "New Game");
    }

    #[test]
    fn picker_classifies_fullscreen_and_big_and_sorts_them_first() {
        let processes = vec![
            ProcessInfo {
                pid: 1,
                parent: 0,
                exe: "game.exe".into(),
            },
            ProcessInfo {
                pid: 2,
                parent: 0,
                exe: "brave.exe".into(),
            },
            ProcessInfo {
                pid: 3,
                parent: 0,
                exe: "notepad.exe".into(),
            },
            ProcessInfo {
                pid: 4,
                parent: 0,
                exe: "heavy.exe".into(),
            },
        ];
        let monitor = 1920 * 1080;
        let memory = HashMap::from([
            ("game.exe".to_string(), 1200),
            ("brave.exe".to_string(), 800),
            ("notepad.exe".to_string(), 12),
            ("heavy.exe".to_string(), 450),
        ]);
        let apps = select_applications(
            vec![
                window(3, "Notes", 400 * 300, monitor, false),
                window(2, "YouTube - Brave", 1280 * 720, monitor, false),
                window(1, "Game", monitor, monitor, false),
                window(4, "Heavy Tool", 500 * 400, monitor, false),
            ],
            &processes,
            &memory,
        );
        let exes: Vec<&str> = apps.iter().map(|(a, _)| a.exe.as_str()).collect();
        assert_eq!(exes, ["game.exe", "brave.exe", "heavy.exe", "notepad.exe"]);
        assert!(apps[0].0.fullscreen && apps[0].0.big);
        assert!(
            !apps[1].0.fullscreen && apps[1].0.big,
            "large window counts as big"
        );
        assert!(apps[2].0.big, "memory alone counts as big");
        assert!(!apps[3].0.big, "small light app is not big");
    }

    #[test]
    fn picker_lists_minimized_known_game_with_empty_title_as_main() {
        // CS2 alt-tabbed out of exclusive fullscreen: restored area
        // 1280x960 on a 2560x1440 monitor, unreadable memory, empty
        // title. It must appear in the initial list, named by exe.
        let processes = vec![
            ProcessInfo { pid: 1, parent: 0, exe: "cs2.exe".into() },
            ProcessInfo { pid: 2, parent: 0, exe: "notepad.exe".into() },
        ];
        let monitor = 2560 * 1440;
        let mut cs2 = window(1, "", 1280 * 960, monitor, false);
        cs2.minimized = true;
        let apps = select_applications(
            vec![window(2, "Notes", 400 * 300, monitor, false), cs2],
            &processes,
            &HashMap::new(),
        );
        assert_eq!(apps.len(), 2);
        let (cs2_app, _) = &apps[0];
        assert_eq!(cs2_app.exe, "cs2.exe");
        assert_eq!(cs2_app.title, "Counter-Strike 2");
        assert!(cs2_app.minimized);
        assert!(cs2_app.big, "known game is a main entry even minimized at 4:3");
        assert!(!cs2_app.window_missing);
        assert!(!apps[1].0.big);
    }

    #[test]
    fn picker_empty_title_owned_dialog_still_discards() {
        let processes = vec![ProcessInfo { pid: 1, parent: 0, exe: "cs2.exe".into() }];
        let monitor = 1920 * 1080;
        let apps = select_applications(
            vec![window(1, "", 800 * 600, monitor, true)],
            &processes,
            &HashMap::new(),
        );
        assert!(apps.is_empty(), "an untitled owned dialog is not the game");
    }

    #[test]
    fn missing_default_games_names_running_games_without_windows() {
        let processes = vec![
            ProcessInfo { pid: 5, parent: 0, exe: "cs2.exe".into() },
            ProcessInfo { pid: 3, parent: 5, exe: "cs2.exe".into() },
            ProcessInfo { pid: 7, parent: 0, exe: "RocketLeague.exe".into() },
            ProcessInfo { pid: 9, parent: 0, exe: "notepad.exe".into() },
        ];
        let selected: std::collections::HashSet<String> =
            ["rocketleague.exe".to_string()].into_iter().collect();
        let missing = missing_default_games(&processes, &selected);
        assert_eq!(missing, [("cs2.exe".to_string(), 3)]);
    }

    #[test]
    fn png_encoder_writes_a_valid_stored_stream() {
        // 2x1: opaque red, transparent black.
        let rgba = [255, 0, 0, 255, 0, 0, 0, 0];
        let png = encode_png_rgba(2, 1, &rgba);
        assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        // Walk chunks, verify CRCs, and inflate the stored IDAT by hand.
        let mut pos = 8;
        let mut idat = Vec::new();
        let mut saw_iend = false;
        while pos < png.len() {
            let len = u32::from_be_bytes(png[pos..pos + 4].try_into().unwrap()) as usize;
            let kind = &png[pos + 4..pos + 8];
            let data = &png[pos + 8..pos + 8 + len];
            let crc = u32::from_be_bytes(png[pos + 8 + len..pos + 12 + len].try_into().unwrap());
            let mut crc_data = kind.to_vec();
            crc_data.extend_from_slice(data);
            assert_eq!(crc, crc32(&crc_data), "chunk CRC");
            if kind == b"IDAT" {
                idat.extend_from_slice(data);
            }
            if kind == b"IEND" {
                saw_iend = true;
            }
            pos += 12 + len;
        }
        assert!(saw_iend);
        assert_eq!(&idat[..2], &[0x78, 0x01]);
        assert_eq!(idat[2], 1, "single final stored block");
        let stored_len = u16::from_le_bytes(idat[3..5].try_into().unwrap()) as usize;
        let raw = &idat[7..7 + stored_len];
        assert_eq!(raw, &[0, 255, 0, 0, 255, 0, 0, 0, 0]);
        let adler = u32::from_be_bytes(idat[7 + stored_len..11 + stored_len].try_into().unwrap());
        assert_eq!(adler, adler32(raw));
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn browsing_remembers_the_filename_instead_of_a_machine_specific_path() {
        assert_eq!(
            executable_filename(std::path::Path::new(r"C:\Games\My Game\Game.exe")).unwrap(),
            "Game.exe"
        );
        assert!(executable_filename(std::path::Path::new(r"C:\Games\Game.lnk")).is_err());
    }
}
