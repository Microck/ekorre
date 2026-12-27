//! A click identifies a program. Only a separate, explicit Open can run it.
use std::{
    io,
    path::PathBuf,
    sync::Weak,
    time::{Duration, Instant},
};

pub fn supported() -> bool {
    #[cfg(target_os = "linux")]
    return std::env::var_os("DISPLAY").is_some()
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
        && xdotool().is_some();
    #[cfg(not(target_os = "linux"))]
    cfg!(windows)
}

pub fn pick(owner: Weak<()>) -> io::Result<Option<PathBuf>> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let active = || owner.strong_count() != 0 && Instant::now() < deadline;
    #[cfg(target_os = "linux")]
    return pick_x11(active);
    #[cfg(windows)]
    return windows::pick(active);
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = active;
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(target_os = "linux")]
fn xdotool() -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("xdotool"))
        .find(|path| crate::launch::is_executable_file(path))
}

#[cfg(target_os = "linux")]
fn resolve_proc_exe(path: PathBuf) -> PathBuf {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    const DELETED: &[u8] = b" (deleted)";
    if let Some(stripped) = path.as_os_str().as_bytes().strip_suffix(DELETED) {
        let candidate = PathBuf::from(OsStr::from_bytes(stripped));
        if crate::launch::is_executable_file(&candidate) {
            return candidate;
        }
    }
    path
}

#[cfg(target_os = "linux")]
fn pick_x11(active: impl Fn() -> bool) -> io::Result<Option<PathBuf>> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(xdotool().ok_or(io::ErrorKind::NotFound)?)
        .args(["selectwindow", "getwindowpid"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    while active() {
        if let Some(status) = child.try_wait()? {
            let output = child.wait_with_output()?;
            if !status.success() {
                return Ok(None);
            }
            let pid = String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse::<u32>()
                .map_err(|_| io::Error::other("This window does not report a local app."))?;
            if pid == std::process::id() {
                return Ok(None);
            }
            return std::fs::read_link(format!("/proc/{pid}/exe"))
                .map(resolve_proc_exe)
                .map(Some);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    let _ = child.kill();
    child.wait()?;
    Ok(None)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows {
    use super::*;
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStringExt,
        ptr::{null, null_mut},
    };
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
        UI::WindowsAndMessaging::*,
    };

    pub fn pick(active: impl Fn() -> bool) -> io::Result<Option<PathBuf>> {
        // A temporary top-level window receives the click instead of the program
        // underneath. No global hooks. Destroy it before looking up the target.
        // SAFETY: this worker owns the window and its queue for their entire lifetime.
        // The class string is static and all output pointers refer to local storage.
        unsafe {
            let overlay = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TOPMOST,
                windows_sys::w!("BUTTON"),
                null(),
                WS_POPUP,
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if overlay.is_null() {
                return Err(io::Error::last_os_error());
            }
            if SetLayeredWindowAttributes(overlay, 0, 32, LWA_ALPHA) == 0 {
                let error = io::Error::last_os_error();
                DestroyWindow(overlay);
                return Err(error);
            }
            ShowWindow(overlay, SW_SHOW);
            SetForegroundWindow(overlay);
            let cursor = LoadCursorW(null_mut(), IDC_CROSS);
            let mut msg = MSG::default();
            let point = loop {
                if !active() || GetForegroundWindow() != overlay {
                    break None;
                }
                if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                    std::thread::sleep(Duration::from_millis(12));
                    continue;
                }
                match msg.message {
                    WM_LBUTTONUP => break Some(msg.pt),
                    WM_RBUTTONUP | WM_CLOSE | WM_QUIT => break None,
                    WM_KEYDOWN if msg.wParam == 27 => break None,
                    WM_MOUSEMOVE => {
                        SetCursor(cursor);
                    }
                    WM_LBUTTONDOWN => {}
                    _ => {
                        DispatchMessageW(&msg);
                    }
                }
            };
            DestroyWindow(overlay);
            let Some(point) = point else { return Ok(None) };
            let mut pid = 0;
            let root = GetAncestor(WindowFromPoint(point), GA_ROOT);
            GetWindowThreadProcessId(root, &mut pid);
            if pid == 0 || pid == std::process::id() {
                return Ok(None);
            }
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return Err(io::Error::last_os_error());
            }
            let mut path = vec![0u16; 32768];
            let mut len = path.len() as u32;
            let read = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
            let error = io::Error::last_os_error();
            CloseHandle(process);
            if read == 0 {
                return Err(error);
            }
            Ok(Some(OsString::from_wide(&path[..len as usize]).into()))
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn resolve_proc_exe_strips_deleted_suffix_when_replacement_exists() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("my-app");
        std::fs::write(&bin, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let deleted = PathBuf::from(format!("{} (deleted)", bin.display()));
        assert_eq!(resolve_proc_exe(deleted), bin);
    }
}
