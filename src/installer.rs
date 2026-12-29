use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use winreg::enums::*;
use winreg::RegKey;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const UNINSTALL_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MarkLite";
const PROGID: &str = "MarkLite.Document";

pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    base.join("Programs").join("MarkLite")
}

pub fn installed_exe_path() -> PathBuf {
    install_dir().join("MarkLite.exe")
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|p| {
        PathBuf::from(p)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("MarkLite.lnk")
    })
}

fn desktop_shortcut_path() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop").join("MarkLite.lnk"))
}

fn create_shortcut(lnk_path: &Path, target_exe: &Path, work_dir: &Path) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let esc = |p: &Path| p.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; \
         $s = $ws.CreateShortcut('{}'); \
         $s.TargetPath = '{}'; \
         $s.WorkingDirectory = '{}'; \
         $s.IconLocation = '{},0'; \
         $s.Description = 'MarkLite - 极速原生 Windows Markdown 编辑器'; \
         $s.Save()",
        esc(lnk_path),
        esc(target_exe),
        esc(work_dir),
        esc(target_exe),
    );
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &script,
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let status = cmd
        .status()
        .map_err(|e| format!("创建快捷方式进程失败：{e}"))?;
    if !status.success() {
        return Err(format!("创建快捷方式失败：{}", lnk_path.display()));
    }
    Ok(())
}

fn register_file_associations(exe: &Path) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let classes = hkcu
        .create_subkey(r"Software\Classes")
        .map_err(|e| format!("打开 HKCU\\Software\\Classes 失败：{e}"))?
        .0;

    let (prog_key, _) = classes
        .create_subkey(PROGID)
        .map_err(|e| format!("创建 ProgID 失败：{e}"))?;
    prog_key
        .set_value("", &"Markdown 文档")
        .map_err(|e| format!("写入文档描述失败：{e}"))?;

    let exe_str = exe.to_string_lossy().to_string();
    let (icon_key, _) = prog_key
        .create_subkey("DefaultIcon")
        .map_err(|e| format!("创建 DefaultIcon 失败：{e}"))?;
    icon_key
        .set_value("", &format!("{exe_str},0"))
        .map_err(|e| format!("写入图标路径失败：{e}"))?;

    let (cmd_key, _) = prog_key
        .create_subkey(r"shell\open\command")
        .map_err(|e| format!("创建打开命令失败：{e}"))?;
    cmd_key
        .set_value("", &format!("\"{exe_str}\" \"%1\""))
        .map_err(|e| format!("写入打开命令失败：{e}"))?;

    for ext in [".md", ".markdown"] {
        let (open_with, _) = classes
            .create_subkey(format!(r"{ext}\OpenWithProgids"))
            .map_err(|e| format!("注册 {ext} 打开方式失败：{e}"))?;
        let _ = open_with.set_value(PROGID, &"");
    }

    Ok(())
}

fn register_uninstall_entry(exe: &Path, dir: &Path, size_bytes: usize) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu
        .create_subkey(UNINSTALL_KEY_PATH)
        .map_err(|e| format!("写入卸载注册表失败：{e}"))?;

    let exe_str = exe.to_string_lossy().to_string();
    let dir_str = dir.to_string_lossy().to_string();
    let est_kb = ((size_bytes / 1024) as u32).max(1);

    key.set_value("DisplayName", &"MarkLite Markdown 编辑器")
        .map_err(|e| e.to_string())?;
    key.set_value("DisplayVersion", &env!("CARGO_PKG_VERSION"))
        .map_err(|e| e.to_string())?;
    key.set_value("Publisher", &"Timehsw")
        .map_err(|e| e.to_string())?;
    key.set_value("InstallLocation", &dir_str)
        .map_err(|e| e.to_string())?;
    key.set_value("DisplayIcon", &format!("{exe_str},0"))
        .map_err(|e| e.to_string())?;
    key.set_value("UninstallString", &format!("\"{exe_str}\" --uninstall"))
        .map_err(|e| e.to_string())?;
    key.set_value("EstimatedSize", &est_kb)
        .map_err(|e| e.to_string())?;
    key.set_value("NoModify", &1u32)
        .map_err(|e| e.to_string())?;
    key.set_value("NoRepair", &1u32)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn install_app(exe_bytes: &[u8], launch_after: bool) -> Result<PathBuf, String> {
    crate::config::cleanup_legacy_webview_cache();
    let dir = install_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("创建安装目录失败：{e}"))?;
    let exe_path = dir.join("MarkLite.exe");

    // If an older installed MarkLite.exe is running, rename it aside first
    if exe_path.exists() {
        let backup = dir.join("MarkLite.exe.old");
        let _ = fs::remove_file(&backup);
        if fs::write(&exe_path, exe_bytes).is_err() {
            fs::rename(&exe_path, &backup)
                .map_err(|e| format!("无法替换正在运行的 MarkLite.exe，请先关闭程序后重试：{e}"))?;
            fs::write(&exe_path, exe_bytes).map_err(|e| format!("写入 MarkLite.exe 失败：{e}"))?;
        }
    } else {
        fs::write(&exe_path, exe_bytes).map_err(|e| format!("写入 MarkLite.exe 失败：{e}"))?;
    }

    if let Some(sm) = start_menu_shortcut_path() {
        let _ = create_shortcut(&sm, &exe_path, &dir);
    }
    if let Some(dk) = desktop_shortcut_path() {
        let _ = create_shortcut(&dk, &exe_path, &dir);
    }

    register_file_associations(&exe_path)?;
    register_uninstall_entry(&exe_path, &dir, exe_bytes.len())?;

    if launch_after {
        let _ = Command::new(&exe_path).spawn();
    }

    Ok(exe_path)
}

pub fn uninstall_app(silent: bool) -> Result<(), String> {
    if !silent {
        let confirm = rfd::MessageDialog::new()
            .set_title("卸载 MarkLite")
            .set_description("确定要卸载 MarkLite Markdown 编辑器吗？\n\n这会移除程序文件、快捷方式及 .md 右键打开方式关联。")
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if confirm != rfd::MessageDialogResult::Yes {
            return Ok(());
        }
    }

    if let Some(sm) = start_menu_shortcut_path() {
        let _ = fs::remove_file(sm);
    }
    if let Some(dk) = desktop_shortcut_path() {
        let _ = fs::remove_file(dk);
    }

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(UNINSTALL_KEY_PATH);
    let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{PROGID}"));
    for ext in [".md", ".markdown"] {
        if let Ok(key) = hkcu.open_subkey_with_flags(
            format!(r"Software\Classes\{ext}\OpenWithProgids"),
            KEY_SET_VALUE,
        ) {
            let _ = key.delete_value(PROGID);
        }
    }

    if !silent {
        let _ = rfd::MessageDialog::new()
            .set_title("MarkLite 已卸载")
            .set_description("MarkLite 已从您的电脑中卸载。")
            .set_buttons(rfd::MessageButtons::Ok)
            .show();
    }

    // Leave user-created files intact. Only remove the directory when empty.
    let dir = install_dir();
    if dir.is_dir() {
        Command::new("cmd.exe")
            .env("MARKLITE_DIR", dir)
            .args(["/D", "/V:OFF", "/C"])
            .raw_arg(r#"ping 127.0.0.1 -n 2 > NUL & del /q "%MARKLITE_DIR%\MarkLite.exe" "%MARKLITE_DIR%\MarkLite.exe.old" & rmdir "%MARKLITE_DIR%""#)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn().map_err(|e| format!("无法清理程序文件：{e}"))?;
    }

    Ok(())
}
