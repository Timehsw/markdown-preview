//! Native maintenance commands. Only the UI thread may decide to close documents.
use marklite::{installer, updater};
use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use std::ffi::OsStr;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{IsWindow, SendMessageW, WM_CLOSE};

static WINDOW: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
static CHECKING: AtomicBool = AtomicBool::new(false);
static RESTART: AtomicBool = AtomicBool::new(false);
// Don't exit between the two renames in perform_self_update (progress 98..100).
static REPLACING: Mutex<()> = Mutex::new(());

fn notice(text: &str, level: MessageLevel) {
    MessageDialog::new()
        .set_title("MarkLite")
        .set_level(level)
        .set_description(text)
        .show();
}

fn confirm(text: &str) -> bool {
    MessageDialog::new()
        .set_title("MarkLite · 软件更新")
        .set_description(text)
        .set_buttons(MessageButtons::YesNo)
        .show()
        == MessageDialogResult::Yes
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
    std::thread::spawn(move || {
        if !manual {
            std::thread::sleep(Duration::from_secs(3));
        }
        if CHECKING.swap(true, Ordering::AcqRel) {
            if manual {
                notice("正在检查或下载更新，请稍候。", MessageLevel::Info);
            }
            return;
        }
        run_check(manual);
        CHECKING.store(false, Ordering::Release);
    });
}

fn run_check(manual: bool) {
    let info = match updater::check_for_update() {
        Ok(info) => info,
        Err(e) => {
            if manual {
                notice(&format!("检查更新失败：{e}"), MessageLevel::Error);
            }
            return;
        }
    };
    if !info.has_update {
        if manual {
            notice(
                &format!("当前已是最新版本：v{}", info.current_version),
                MessageLevel::Info,
            );
        }
        return;
    }
    let Some(url) = info
        .download_url
        .as_deref()
        .filter(|url| trusted_asset(url))
    else {
        if manual {
            notice(
                &format!(
                    "未找到可用的 MarkLite.exe，请查看发布页：\n{}",
                    info.release_url
                ),
                MessageLevel::Warning,
            );
        }
        return;
    };
    let notes: String = info.release_notes.chars().take(500).collect();
    if !confirm(&format!(
        "发现新版本 v{}（当前 v{}）\n\n{}\n\n现在下载并安装吗？下载期间可继续编辑。",
        info.latest_version,
        info.current_version,
        notes.trim()
    )) {
        return;
    }
    let mut replacing = None;
    let result = updater::perform_self_update(url, &info.latest_version, |progress| {
        if progress == 98 {
            replacing = Some(REPLACING.lock().unwrap());
        }
    });
    drop(replacing);
    if let Err(e) = result {
        notice(&format!("更新失败：{e}"), MessageLevel::Error);
        return;
    }
    if !confirm("更新已安装。现在重启 MarkLite 吗？\n\n未保存的文档会照常提示保存。选择“否”将在下次启动时使用新版。") {
        return;
    }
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
                &format!("更新已安装，请手动重新启动 MarkLite：{e}"),
                MessageLevel::Error,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
