//! Native maintenance commands. Only the UI thread may decide to close documents.
use marklite::{installer, render::UpdateModalState as Modal, updater};
use rfd::{MessageDialog, MessageLevel};
use std::ffi::OsStr;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    IsWindow, PostMessageW, SendMessageW, WM_APP, WM_CLOSE,
};

static WINDOW: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
pub const UPDATE_EVENT: u32 = WM_APP + 12;

#[derive(Default)]
struct Session {
    // Keep at most one event waiting in the UI queue. Intermediate percentages may coalesce.
    pending: Option<Modal>,
    work: Option<Modal>,
    active: bool,
    automatic: bool,
    started: bool,
    installed: bool,
}
static SESSION: Mutex<Session> = Mutex::new(Session {
    pending: None,
    work: None,
    active: false,
    automatic: false,
    started: false,
    installed: false,
});
static RESTART: AtomicBool = AtomicBool::new(false);
// Don't exit between the two renames in perform_self_update (progress 98..100).
static REPLACING: Mutex<()> = Mutex::new(());

fn notice(text: &str, level: MessageLevel) {
    MessageDialog::new()
        .set_title("DuoLeaf 双叶")
        .set_level(level)
        .set_description(text)
        .show();
}

impl Session {
    fn notify(&mut self, modal: Modal) {
        if self.pending.replace(modal).is_none() {
            let hwnd = HWND(WINDOW.load(Ordering::Acquire));
            if hwnd.0.is_null()
                || unsafe { PostMessageW(Some(hwnd), UPDATE_EVENT, WPARAM(0), LPARAM(0)) }.is_err()
            {
                self.pending = None;
            }
        }
    }
    fn begin(&mut self, manual: bool) -> bool {
        if !manual && self.started {
            return false;
        }
        if manual {
            self.active = true;
            self.automatic = false;
            if self.installed {
                self.notify(Modal::Finished(Ok(())));
                return false;
            }
            if let Some(work) = self.work.clone() {
                self.notify(work);
                return false;
            }
            self.notify(Modal::Checking);
        }
        self.automatic = !manual;
        self.started = true;
        self.work = Some(Modal::Checking);
        true
    }
    fn finish_check(&mut self, result: Result<updater::UpdateInfo, String>) {
        self.work = None;
        if self.active || (self.automatic && result.as_ref().is_ok_and(|i| i.has_update)) {
            self.notify(Modal::Result(result));
        }
        self.automatic = false;
    }
}

pub fn take_event() -> Option<Modal> {
    SESSION.lock().unwrap().pending.take()
}

pub fn dismiss(state: &mut Option<Modal>) {
    let mut session = SESSION.lock().unwrap();
    session.active = false;
    session.pending = None;
    *state = None;
}

pub fn startup() -> bool {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        if let Some(pair) = args.windows(2).find(|a| a[0] == "--version-file") {
            if let Err(e) = std::fs::write(&pair[1], updater::CURRENT_VERSION) {
                eprintln!("写入版本号失败：{e}");
            }
        }
        println!("{}", updater::CURRENT_VERSION);
        return false;
    }
    if args.iter().any(|a| a == "--uninstall") {
        let silent = args
            .iter()
            .any(|a| a == "--silent" || a == "-s" || a == "/S");
        if let Err(e) = installer::uninstall_app(silent) {
            if !silent {
                notice(&e, MessageLevel::Error);
            }
            std::process::exit(1);
        }
        return false;
    }
    updater::cleanup_old_binary();
    true
}

pub fn set_window(hwnd: HWND) {
    WINDOW.store(hwnd.0, Ordering::Release);
}

pub fn check(manual: bool) {
    if manual && !SESSION.lock().unwrap().begin(true) {
        return;
    }
    std::thread::spawn(move || {
        if !manual {
            std::thread::sleep(Duration::from_secs(3));
            if !SESSION.lock().unwrap().begin(false) {
                return;
            }
        }
        let result = updater::check_for_update().and_then(|info| {
            if info.has_update && !info.download_url.as_deref().is_some_and(trusted_asset) {
                Err(format!(
                    "v{} 的 Windows 更新包尚未就绪，请稍后重试。",
                    info.latest_version
                ))
            } else {
                Ok(info)
            }
        });
        SESSION.lock().unwrap().finish_check(result);
    });
}

pub fn primary(state: &mut Option<Modal>) {
    match state.as_ref() {
        Some(Modal::Result(Ok(info))) if info.has_update => {
            let info = info.clone();
            if !info.download_url.as_deref().is_some_and(trusted_asset) {
                *state = Some(Modal::Finished(Err(
                    "未找到可信的 Windows 更新包，请稍后重试。".into(),
                )));
                return;
            }
            let mut session = SESSION.lock().unwrap();
            if session.work.is_some() || session.installed {
                return;
            }
            *state = Some(Modal::Downloading {
                info: info.clone(),
                percent: 0,
            });
            session.work = state.clone();
            session.active = true;
            std::thread::spawn(move || download(info));
        }
        Some(Modal::Result(Err(_)) | Modal::Finished(Err(_))) => {
            *state = Some(Modal::Checking);
            check(true);
        }
        Some(Modal::Finished(Ok(()))) => {
            dismiss(state);
            std::thread::spawn(request_restart);
        }
        Some(Modal::Result(Ok(_))) => dismiss(state),
        _ => {}
    }
}

fn download(info: updater::UpdateInfo) {
    let url = info
        .download_url
        .as_deref()
        .expect("validated download URL");
    let mut replacing = None;
    let result = updater::perform_self_update(url, &info.latest_version, |progress| {
        if progress == 98 {
            replacing = Some(REPLACING.lock().unwrap());
        }
        let mut session = SESSION.lock().unwrap();
        if let Some(Modal::Downloading { percent, .. }) = &mut session.work {
            *percent = progress;
        }
        if session.active {
            session.notify(Modal::Downloading {
                info: info.clone(),
                percent: progress,
            });
        }
    });
    drop(replacing);
    let mut session = SESSION.lock().unwrap();
    session.work = None;
    session.installed = result.is_ok();
    session.notify(Modal::Finished(result));
}

fn request_restart() {
    let hwnd = HWND(WINDOW.load(Ordering::Acquire));
    if hwnd.0.is_null() {
        return;
    }
    // Synchronous WM_CLOSE lets the normal save / cancel flow run on the UI thread.
    // If the user cancels, the window survives and a later ordinary exit must stay closed.
    RESTART.store(true, Ordering::Release);
    unsafe {
        SendMessageW(hwnd, WM_CLOSE, Some(WPARAM(0)), Some(LPARAM(0)));
        if IsWindow(Some(hwnd)).as_bool() {
            RESTART.store(false, Ordering::Release);
        }
    }
}

fn trusted_asset(url: &str) -> bool {
    let prefix = format!(
        "https://github.com/{}/releases/download/",
        updater::GITHUB_REPO
    );
    url.strip_prefix(&prefix)
        .and_then(|tail| tail.split_once('/'))
        .is_some_and(|(tag, name)| !matches!(tag, "" | "." | "..") && name == "MarkLite.exe")
}

pub fn restart_if_requested(paths: impl IntoIterator<Item = impl AsRef<OsStr>>) {
    let _guard = REPLACING.lock().unwrap();
    if RESTART.swap(false, Ordering::AcqRel) {
        if let Err(e) =
            std::env::current_exe().and_then(|exe| Command::new(exe).args(paths).spawn())
        {
            notice(
                &format!("更新已安装，请手动重新启动 DuoLeaf 双叶：{e}"),
                MessageLevel::Error,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_check_silent_and_manual_joins_work() {
        let mut s = Session::default();
        assert!(s.begin(false));
        assert!(!s.begin(false));
        assert!(s.automatic && !s.active);
        // Use an existing pending event as a sentinel to avoid HWND dependencies.
        s.pending = Some(Modal::Checking);
        s.finish_check(Err("offline".into()));
        assert!(matches!(s.pending, Some(Modal::Checking)));
        assert!(s.begin(true));
        assert!(!s.begin(true));
        assert!(!s.automatic && s.active);
        s.finish_check(Err("offline".into()));
        assert!(matches!(s.pending, Some(Modal::Result(Err(_)))));
        assert!(s.work.is_none());
        s.installed = true;
        assert!(!s.begin(true));
        assert!(matches!(s.pending, Some(Modal::Finished(Ok(())))));
    }

    #[test]
    fn only_the_main_release_asset_can_replace_the_app() {
        let release = format!(
            "https://github.com/{}/releases/download/v1.2.3",
            updater::GITHUB_REPO
        );
        assert!(trusted_asset(&format!("{release}/MarkLite.exe")));
        assert!(!trusted_asset(&format!("{release}/MarkLite-Setup.exe")));
        assert!(!trusted_asset(&format!("{release}/other/MarkLite.exe")));
        assert!(!trusted_asset(
            "https://example.com/releases/download/v1/MarkLite.exe"
        ));
    }
}
