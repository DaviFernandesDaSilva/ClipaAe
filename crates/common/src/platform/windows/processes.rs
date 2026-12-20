//! Toolhelp metadata only: no process handles, memory access or window-title matching.
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

#[derive(Debug, Clone)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent: u32,
    pub exe: String,
}

pub fn snapshot() -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    unsafe {
        let Ok(handle) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        if Process32FirstW(handle, &mut entry).is_ok() {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                out.push(ProcessInfo {
                    pid: entry.th32ProcessID, parent: entry.th32ParentProcessID,
                    exe: String::from_utf16_lossy(&entry.szExeFile[..len]),
                });
                if Process32NextW(handle, &mut entry).is_err() { break; }
            }
        }
        let _ = CloseHandle(handle);
    }
    out
}

/// Resolve one pid's executable file name through its image path.
/// Snapshot-race fallback for top-level window owners the Toolhelp
/// snapshot missed: `PROCESS_QUERY_LIMITED_INFORMATION` only, never
/// `PROCESS_VM_READ`, and the result is validated as a bare `.exe`
/// file name before it can name a game.
pub fn exe_name_for_pid(pid: u32) -> Option<String> {
    use windows::core::PWSTR;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let queried = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        queried.ok()?;
        if len == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
        let exe = path.rsplit(['\\', '/']).next()?.to_string();
        valid_executable(&exe).then_some(exe)
    }
}

pub fn valid_executable(exe: &str) -> bool {
    exe.len() > 4 && exe.to_ascii_lowercase().ends_with(".exe")
        && !exe.chars().any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        && exe.trim() == exe
}

/// Select a same-executable root, not its launcher (which may own unrelated apps).
/// Keep a live root stable if several independent instances use the same filename.
pub fn application_root(processes: &[ProcessInfo], exe: &str, preferred: Option<u32>) -> Option<u32> {
    let roots: Vec<_> = processes.iter().filter(|p| {
        p.pid != 0 && p.exe.eq_ignore_ascii_case(exe)
            && !processes.iter().any(|parent| parent.pid == p.parent && parent.exe.eq_ignore_ascii_case(exe))
    }).map(|p| p.pid).collect();
    preferred.filter(|pid| roots.contains(pid)).or_else(|| roots.into_iter().min())
}

/// Root of the same-executable tree containing `pid`: walk up while the
/// parent runs the same executable. A window owner is normally already
/// this root, but a renderer/utility pid (browsers spawn many) is not,
/// and process loopback rooted there captures silence.
pub fn tree_root(processes: &[ProcessInfo], pid: u32) -> Option<u32> {
    let mut current = processes.iter().find(|p| p.pid == pid)?;
    loop {
        let Some(parent) = processes.iter().find(|p| p.pid == current.parent && p.exe.eq_ignore_ascii_case(&current.exe)) else {
            return Some(current.pid);
        };
        current = parent;
    }
}

pub fn application_loopback_supported() -> bool {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    static SUPPORTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
        unsafe { RtlGetVersion(&mut version).is_ok() && version.dwMajorVersion >= 10 && version.dwBuildNumber >= 20348 }
    })
}

/// Versao do Windows como "major.minor.build" (ex.: "10.0.26100"),
/// via RtlGetVersion - a mesma leitura real de build usada acima,
/// sem o teto de compatibilidade do GetVersionEx. So numeros de
/// versao: nenhum dado da maquina ou do usuario. Usada pela
/// telemetria anonima do recorder.
pub fn os_version_string() -> String {
    use windows::Wdk::System::SystemServices::RtlGetVersion;
    use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
    static VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    VERSION
        .get_or_init(|| {
            let mut version = OSVERSIONINFOW { dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32, ..Default::default() };
            if unsafe { RtlGetVersion(&mut version).is_ok() } {
                format!("{}.{}.{}", version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber)
            } else {
                "unknown".into()
            }
        })
        .clone()
}

#[derive(serde::Serialize)]
pub struct ApplicationAudioOptions {
    pub supported: bool,
    pub executables: Vec<String>,
}

pub fn application_audio_options() -> ApplicationAudioOptions {
    let mut executables: Vec<_> = snapshot().into_iter().map(|p| p.exe).filter(|e| valid_executable(e)).collect();
    executables.sort_by_key(|s| s.to_ascii_lowercase());
    executables.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    ApplicationAudioOptions { supported: application_loopback_supported(), executables }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn p(pid: u32, parent: u32, exe: &str) -> ProcessInfo { ProcessInfo { pid, parent, exe: exe.into() } }

    #[test]
    fn selects_root_stays_stable_and_reconnects_after_restart() {
        let first = vec![p(1, 0, "launcher.exe"), p(20, 1, "Chat.exe"), p(10, 20, "chat.EXE"), p(30, 1, "chat.exe")];
        assert_eq!(application_root(&first, "CHAT.exe", None), Some(20));
        assert_eq!(application_root(&first, "chat.exe", Some(30)), Some(30));
        let restarted = vec![p(1, 0, "launcher.exe"), p(60, 1, "Chat.exe"), p(61, 60, "Chat.exe")];
        assert_eq!(application_root(&restarted, "chat.exe", Some(20)), Some(60));
        assert_eq!(application_root(&[], "chat.exe", Some(60)), None);
    }

    #[test]
    fn accepts_filenames_not_window_titles_or_paths() {
        assert!(valid_executable("Some Chat App.exe"));
        for name in ["", "Discord - channel", "C:\\Chat.exe", "../Chat.exe", "chat.exe\n", "*.exe"] {
            assert!(!valid_executable(name), "{name:?}");
        }
    }
}

// --- Elevation -------------------------------------------------------------

/// Argument appended when ClipaAe relaunches itself elevated, so the new
/// instance knows to wait for the previous one to release the singleton.
pub const ADMIN_RELAUNCH_ARG: &str = "--clipaae-admin-relaunch";
/// Set by the UI when the user declines the UAC prompt at startup; the
/// recorder must not try to elevate itself again in that case.
pub const ADMIN_RELAUNCH_DECLINED_ENV: &str = "CLIPAAE_ADMIN_RELAUNCH_DECLINED";

/// Whether a process token is elevated, as far as a non-elevated caller
/// can tell. `AccessDenied` is the UIPI wall: the target is almost
/// certainly elevated (or protected), but its token could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessElevation {
    Elevated,
    NotElevated,
    AccessDenied,
    Unknown,
}

fn token_elevation(token: windows::Win32::Foundation::HANDLE) -> ProcessElevation {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION};
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut TOKEN_ELEVATION as *mut std::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    match result {
        Ok(()) => {
            if elevation.TokenIsElevated != 0 {
                ProcessElevation::Elevated
            } else {
                ProcessElevation::NotElevated
            }
        }
        Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => ProcessElevation::AccessDenied,
        Err(_) => ProcessElevation::Unknown,
    }
}

/// Whether the current process runs elevated (administrator). Cached:
/// a process token never changes elevation during its lifetime.
pub fn current_process_elevated() -> bool {
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Threading::OpenProcessToken;
    use windows::Win32::System::Threading::GetCurrentProcess;
    static ELEVATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ELEVATED.get_or_init(|| unsafe {
        // GetCurrentProcess returns a pseudo-handle that must not be closed.
        let mut token = windows::Win32::Foundation::HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let elevated = token_elevation(token) == ProcessElevation::Elevated;
        let _ = CloseHandle(token);
        elevated
    })
}

/// Elevation of another process. Any `ERROR_ACCESS_DENIED` along the
/// way (opening the process or its token) maps to `AccessDenied`; a
/// process that vanished or any other failure maps to `Unknown`.
pub fn process_elevation(pid: u32) -> ProcessElevation {
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::Security::TOKEN_QUERY;
    use windows::Win32::System::Threading::OpenProcessToken;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return ProcessElevation::Unknown;
    }
    if pid == std::process::id() {
        return if current_process_elevated() {
            ProcessElevation::Elevated
        } else {
            ProcessElevation::NotElevated
        };
    }
    unsafe {
        let process = match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(handle) => handle,
            Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => {
                return ProcessElevation::AccessDenied;
            }
            Err(_) => return ProcessElevation::Unknown,
        };
        let mut token = windows::Win32::Foundation::HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        match opened {
            Ok(()) => {
                let elevation = token_elevation(token);
                let _ = CloseHandle(token);
                elevation
            }
            Err(e) if e.code() == ERROR_ACCESS_DENIED.to_hresult() => ProcessElevation::AccessDenied,
            Err(_) => ProcessElevation::Unknown,
        }
    }
}

/// Why an elevated relaunch did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminRelaunchError {
    /// The user declined the UAC prompt (ERROR_CANCELLED).
    Cancelled,
    Failed(String),
}

/// Quote one argument for a Windows command line (CommandLineToArgvW
/// rules): backslashes are literal except before a quote, where they
/// double; a quote itself is backslash-escaped.
fn quote_argument(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| c == ' ' || c == '\t' || c == '"') {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat('\\').take(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat('\\').take(backslashes));
                backslashes = 0;
                out.push(c);
            }
        }
    }
    out.extend(std::iter::repeat('\\').take(backslashes * 2));
    out.push('"');
    out
}

/// Relaunch `exe` elevated through the UAC prompt (`runas` verb).
/// `Cancelled` means the user said no; nothing was started.
pub fn relaunch_as_administrator(
    exe: &std::path::Path,
    args: &[String],
) -> Result<(), AdminRelaunchError> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{ERROR_CANCELLED, GetLastError};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file = HSTRING::from(exe.as_os_str());
    let verb = HSTRING::from("runas");
    let params = HSTRING::from(
        args.iter().map(|a| quote_argument(a)).collect::<Vec<_>>().join(" "),
    );
    let dir = exe.parent().map(|p| HSTRING::from(p.as_os_str()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(params.as_ptr()) },
        lpDirectory: dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let result = unsafe { ShellExecuteExW(&mut info) };
    if !info.hProcess.is_invalid() {
        let _ = unsafe { CloseHandle(info.hProcess) };
    }
    match result {
        Ok(()) => Ok(()),
        Err(e) => {
            let last = unsafe { GetLastError() };
            if e.code() == ERROR_CANCELLED.to_hresult() || last == ERROR_CANCELLED {
                Err(AdminRelaunchError::Cancelled)
            } else {
                Err(AdminRelaunchError::Failed(e.to_string()))
            }
        }
    }
}
