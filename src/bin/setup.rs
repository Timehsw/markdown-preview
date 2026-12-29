#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use flate2::read::GzDecoder;
use marklite::installer::{install_app, install_dir};
use std::io::Read;

const EMBEDDED_APP_GZ: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/target/MarkLite.exe.gz"));

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let silent = args.iter().any(|a| a == "--silent" || a == "-s" || a == "/S");

    if !silent {
        let dir = install_dir();
        let desc = format!(
            "欢迎安装 MarkLite Markdown 编辑器 (v{})。\n\n\
             • 安装路径：{}\n\
             • 无需管理员权限\n\
             • 创建桌面与开始菜单快捷方式\n\
             • 添加 .md / .markdown 右键“打开方式”\n\
             • 支持安装后在线检查与一键更新\n\n\
             是否立即安装？",
            env!("CARGO_PKG_VERSION"),
            dir.display()
        );
        let choice = rfd::MessageDialog::new()
            .set_title("MarkLite 安装向导")
            .set_description(&desc)
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if choice != rfd::MessageDialogResult::Yes {
            return;
        }
    }

    let mut decoder = GzDecoder::new(EMBEDDED_APP_GZ);
    let mut exe_bytes = Vec::with_capacity(6 * 1024 * 1024);
    if let Err(e) = decoder.read_to_end(&mut exe_bytes) {
        if !silent {
            let _ = rfd::MessageDialog::new()
                .set_title("MarkLite 安装失败")
                .set_description(&format!("解压安装包数据失败：{e}"))
                .set_buttons(rfd::MessageButtons::Ok)
                .show();
        }
        std::process::exit(1);
    }

    match install_app(&exe_bytes, !silent) {
        Ok(exe_path) => {
            if !silent {
                let _ = rfd::MessageDialog::new()
                    .set_title("MarkLite 安装成功")
                    .set_description(&format!(
                        "MarkLite 已成功安装至：\n{}\n\n正在为您启动...",
                        exe_path.display()
                    ))
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
            }
        }
        Err(e) => {
            if !silent {
                let _ = rfd::MessageDialog::new()
                    .set_title("MarkLite 安装失败")
                    .set_description(&e)
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
            }
            std::process::exit(1);
        }
    }
}
