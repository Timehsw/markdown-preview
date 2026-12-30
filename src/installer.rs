use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::core::{Interface, GUID, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, SHChangeNotify, SHGetKnownFolderPath,
    ShellLink, KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SLGP_RAWPATH,
};
use winreg::enums::*;
use winreg::RegKey;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const UNINSTALL_KEY_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MarkLite";
// These identifiers and the executable path must remain stable across in-place updates.
const APPLICATION: &str = r"Applications\MarkLite.exe";
const APP_NAME: &str = "DuoLeaf 双叶";
const MARKER: &str = ".duoleaf-shell-v1";
const TYPES: &[(&str, &str, &[&str])] = &[
    ("MarkLite.Document", "Markdown 文档", &[".md", ".markdown"]),
    ("DuoLeaf.PDF", "PDF 文档", &[".pdf"]),
];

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

struct Com;
impl Com {
    fn init() -> windows::core::Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

fn known_folder(folder: &GUID) -> Option<PathBuf> {
    unsafe {
        let path = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None).ok()?;
        let value = path.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(path.0.cast()));
        value
    }
}

fn owns_link(path: &Path, exe: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    // A user may have an unrelated shortcut with the same name. Never resolve
    // a broken target or browse a network share while checking ownership.
    let read = || -> windows::core::Result<bool> {
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let file: IPersistFile = link.cast()?;
            file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
            let mut buffer = vec![0u16; 32768];
            link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
            let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            let actual = String::from_utf16_lossy(&buffer[..end]);
            Ok(actual.eq_ignore_ascii_case(&exe.to_string_lossy()))
        }
    };
    read().unwrap_or(false)
}

fn save_link(path: &Path, exe: &Path) -> windows::core::Result<()> {
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let target = HSTRING::from(exe.as_os_str());
        link.SetPath(&target)?;
        link.SetIconLocation(&target, 0)?;
        if let Some(dir) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        link.SetDescription(&HSTRING::from(
            "DuoLeaf 双叶 · 轻量 Markdown 编辑与 PDF 阅读",
        ))?;
        let file: IPersistFile = link.cast()?;
        file.Save(&HSTRING::from(path.as_os_str()), true)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shortcuts {
    Install,
    Migrate,
    Remove,
}

fn sync_links(
    folder: &Path,
    old_folder: Option<&Path>,
    exe: &Path,
    action: Shortcuts,
) -> Result<(), String> {
    let current = folder.join("DuoLeaf 双叶.lnk");
    let mut old = vec![folder.join("MarkLite.lnk")];
    if let Some(previous) = old_folder.filter(|p| *p != folder) {
        old.push(previous.join("MarkLite.lnk"));
    }
    old.retain(|path| owns_link(path, exe));
    let owned = owns_link(&current, exe);
    if action == Shortcuts::Remove {
        if owned {
            old.push(current);
        }
    } else {
        // In-place upgrades respect users who removed their desktop shortcut.
        if action == Shortcuts::Migrate && old.is_empty() {
            return Ok(());
        }
        if current.exists() && !owned {
            return Ok(());
        }
        fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        save_link(&current, exe).map_err(|e| format!("创建快捷方式失败：{e}"))?;
    }
    for path in old {
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn shortcuts(exe: &Path, action: Shortcuts) -> Result<(), String> {
    let _com = Com::init().map_err(|e| e.to_string())?;
    let old_menu = std::env::var_os("APPDATA")
        .map(|p| PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs"));
    let old_desktop = std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join("Desktop"));
    let mut result = Ok(());
    for (id, old) in [
        (FOLDERID_Programs, old_menu),
        (FOLDERID_Desktop, old_desktop),
    ] {
        if let Some(folder) = known_folder(&id).as_deref().or(old.as_deref()) {
            result = result.and(sync_links(folder, old.as_deref(), exe, action));
        }
    }
    result
}

fn register_handler(classes: &RegKey, id: &str, exe: &Path) -> std::io::Result<RegKey> {
    let key = classes.create_subkey(id)?.0;
    key.set_value("FriendlyAppName", &APP_NAME)?;
    key.create_subkey("DefaultIcon")?
        .0
        .set_value("", &format!("\"{}\",0", exe.display()))?;
    key.create_subkey(r"shell\open\command")?
        .0
        .set_value("", &format!("\"{}\" \"%1\"", exe.display()))?;
    Ok(key)
}

fn register_file_associations(exe: &Path) -> std::io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let classes = hkcu.create_subkey(r"Software\Classes")?.0;
    let supported = register_handler(&classes, APPLICATION, exe)?
        .create_subkey("SupportedTypes")?
        .0;
    for &(id, description, extensions) in TYPES {
        register_handler(&classes, id, exe)?.set_value("", &description)?;
        for ext in extensions {
            // Advertise a choice only. Never write UserChoice or the .pdf default.
            let open_with = classes.create_subkey(format!(r"{ext}\OpenWithProgids"))?.0;
            open_with.set_value(id, &"")?;
            supported.set_value(ext, &"")?;
        }
    }
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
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

    key.set_value("DisplayName", &"DuoLeaf 双叶 · Markdown 编辑与 PDF 阅读")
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

fn register_shell(dir: &Path, exe: &Path, size: usize, action: Shortcuts) -> Result<(), String> {
    register_uninstall_entry(exe, dir, size)?;
    register_file_associations(exe).map_err(|e| format!("注册打开方式失败：{e}"))?;
    if shortcuts(exe, action).is_ok() {
        let _ = fs::File::create_new(dir.join(MARKER));
    }
    Ok(())
}

/// Called on a worker only for installed builds. The single file probe is the
/// entire steady-state cost. No registry writes or COM calls in portable builds.
pub fn migrate_if_installed() {
    let dir = install_dir();
    if dir.join(MARKER).is_file() {
        return;
    }
    let exe = installed_exe_path();
    if !std::env::current_exe().is_ok_and(|p| {
        p.as_os_str().eq_ignore_ascii_case(exe.as_os_str())
            || matches!((p.canonicalize(),exe.canonicalize()),(Ok(a),Ok(b)) if a==b)
    }) {
        return;
    }
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let location = hkcu
        .open_subkey(UNINSTALL_KEY_PATH)
        .and_then(|key| key.get_value::<String, _>("InstallLocation"));
    if !location.is_ok_and(|v| v.eq_ignore_ascii_case(&dir.to_string_lossy())) {
        return;
    }
    if let Ok(meta) = exe.metadata() {
        let _ = register_shell(&dir, &exe, meta.len() as usize, Shortcuts::Migrate);
    }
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
                .map_err(|e| format!("请先关闭 DuoLeaf 双叶或旧版 MarkLite 后重试：{e}"))?;
            fs::write(&exe_path, exe_bytes).map_err(|e| format!("写入 MarkLite.exe 失败：{e}"))?;
        }
    } else {
        fs::write(&exe_path, exe_bytes).map_err(|e| format!("写入 MarkLite.exe 失败：{e}"))?;
    }

    register_shell(&dir, &exe_path, exe_bytes.len(), Shortcuts::Install)?;

    if launch_after {
        let _ = Command::new(&exe_path).spawn();
    }

    Ok(exe_path)
}

pub fn uninstall_app(silent: bool) -> Result<(), String> {
    if !silent {
        let confirm = rfd::MessageDialog::new()
            .set_title("卸载 DuoLeaf 双叶")
            .set_description("确定卸载 DuoLeaf 双叶吗？\n\n这会移除程序、快捷方式以及 Markdown、PDF 的打开方式。已有文档不受影响。")
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if confirm != rfd::MessageDialogResult::Yes {
            return Ok(());
        }
    }

    let _ = shortcuts(&installed_exe_path(), Shortcuts::Remove);
    let _ = fs::remove_file(install_dir().join(MARKER));

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(UNINSTALL_KEY_PATH);
    let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{APPLICATION}"));
    for &(id, _, extensions) in TYPES {
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{id}"));
        for ext in extensions {
            if let Ok(key) = hkcu.open_subkey_with_flags(
                format!(r"Software\Classes\{ext}\OpenWithProgids"),
                KEY_SET_VALUE,
            ) {
                let _ = key.delete_value(id);
            }
        }
    }
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }

    if !silent {
        let _ = rfd::MessageDialog::new()
            .set_title("DuoLeaf 双叶已卸载")
            .set_description("DuoLeaf 双叶已从您的电脑中卸载。")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn associations_keep_original_markdown_identity() {
        assert_eq!(installed_exe_path().file_name().unwrap(), "MarkLite.exe");
        assert!(TYPES.contains(&(
            "MarkLite.Document",
            "Markdown 文档",
            &[".md", ".markdown"][..]
        )));
        assert!(TYPES.contains(&("DuoLeaf.PDF", "PDF 文档", &[".pdf"][..])));
    }

    #[test]
    fn shortcut_migration_only_touches_our_links() {
        // No real installation, user folders or registry writes in this test.
        let _com = Com::init().unwrap();
        let exe = std::env::current_exe().unwrap();
        let dir = std::env::temp_dir().join(format!("duoleaf-快捷方式-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let legacy = dir.join("MarkLite.lnk");
        let renamed = dir.join("DuoLeaf 双叶.lnk");
        sync_links(&dir, None, &exe, Shortcuts::Migrate).unwrap();
        assert!(!renamed.exists());
        save_link(&legacy, &exe).unwrap();
        assert!(owns_link(&legacy, &exe));
        sync_links(&dir, None, &exe, Shortcuts::Migrate).unwrap();
        assert!(owns_link(&renamed, &exe));
        assert!(!legacy.exists());
        sync_links(&dir, None, &exe, Shortcuts::Migrate).unwrap();
        let other = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap()
            .join("explorer.exe");
        save_link(&legacy, &other).unwrap();
        sync_links(&dir, None, &exe, Shortcuts::Remove).unwrap();
        assert!(!renamed.exists());
        assert!(owns_link(&legacy, &other));
        fs::remove_file(legacy).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
