//! Single-instance handoff. The named object covers the gap before CreateWindowExW.
use std::ffi::{c_void, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::System::{DataExchange::COPYDATASTRUCT, Threading::CreateMutexW};
use windows::Win32::UI::WindowsAndMessaging::*;

const TAG: usize = u32::from_le_bytes(*b"ML01") as usize;
const MAX_BYTES: usize = 1024 * 1024;
static INSTANCE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

/// Release before spawning an updated executable. Otherwise Windows closes it on exit.
pub fn release() {
    let handle = INSTANCE.swap(null_mut(), Ordering::AcqRel);
    if !handle.is_null() {
        unsafe {
            let _ = CloseHandle(HANDLE(handle));
        }
    }
}

// Absolute UTF-16 paths separated by NUL, preserving Windows file names losslessly.
fn encode(paths: &[PathBuf]) -> Option<Vec<u16>> {
    let mut data = Vec::new();
    for path in paths {
        let absolute = std::path::absolute(path).ok()?;
        data.extend(absolute.as_os_str().encode_wide());
        data.push(0);
        if data.len() >= MAX_BYTES / 2 {
            return None;
        }
    }
    data.push(0);
    Some(data)
}

/// True only when the existing window has acknowledged the request.
pub fn forward(paths: &[PathBuf]) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    let hwnd = loop {
        unsafe {
            let Ok(handle) = CreateMutexW(None, false, w!("Local\\MarkLiteNative.Instance")) else {
                return false;
            };
            if GetLastError() != ERROR_ALREADY_EXISTS {
                INSTANCE.store(handle.0, Ordering::Release);
                return false;
            }
            let _ = CloseHandle(handle);
            if let Ok(hwnd) = FindWindowW(w!("MarkLiteNative"), PCWSTR::null()) {
                break hwnd;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let Some(mut data) = encode(paths) else {
        return false;
    };
    let packet = COPYDATASTRUCT {
        dwData: TAG,
        cbData: (data.len() * 2) as u32,
        lpData: data.as_mut_ptr().cast(),
    };
    let mut ack = 0;
    unsafe {
        let sent = SendMessageTimeoutW(
            hwnd,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(std::ptr::addr_of!(packet) as isize),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            2500,
            Some(&mut ack),
        );
        if sent.0 == 0 || ack == 0 {
            return false;
        }
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
    true
}

/// # Safety
/// `lparam` must be the live LPARAM of WM_COPYDATA; the payload is copied before return.
pub unsafe fn receive(lparam: LPARAM) -> Vec<PathBuf> {
    let Some(packet) = (lparam.0 as *const COPYDATASTRUCT).as_ref() else {
        return vec![];
    };
    let size = packet.cbData as usize;
    if packet.dwData != TAG
        || !(2..=MAX_BYTES).contains(&size)
        || size % 2 != 0
        || packet.lpData.is_null()
        || !packet.lpData.cast::<u16>().is_aligned()
    {
        return vec![];
    }
    let data = std::slice::from_raw_parts(packet.lpData.cast::<u16>(), size / 2);
    if data.last() != Some(&0) {
        return vec![];
    }
    data.split(|&c| c == 0)
        .filter(|part| !part.is_empty())
        .map(|part| PathBuf::from(OsString::from_wide(part)))
        .filter(|path| path.is_absolute())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_multi_file_handoff_and_invalid_packets() {
        let paths = [
            PathBuf::from("中文 测试.md"),
            PathBuf::from(r"C:\Docs\📝.md"),
        ];
        let mut data = encode(&paths).unwrap();
        let mut packet = COPYDATASTRUCT {
            dwData: TAG,
            cbData: (2 * data.len()) as u32,
            lpData: data.as_mut_ptr().cast(),
        };
        let decode =
            |packet: &COPYDATASTRUCT| unsafe { receive(LPARAM(packet as *const _ as isize)) };
        assert_eq!(
            decode(&packet),
            paths.map(|p| std::path::absolute(p).unwrap())
        );
        packet.dwData = 0;
        assert!(decode(&packet).is_empty());
        packet.dwData = TAG;
        packet.cbData -= 1;
        assert!(decode(&packet).is_empty());
        packet.cbData = MAX_BYTES as u32 + 2;
        assert!(decode(&packet).is_empty());
    }
}
