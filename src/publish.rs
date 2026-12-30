use super::*;
use marklite::export;
use std::thread::{self, JoinHandle};

pub(super) struct Job {
    worker: JoinHandle<Result<Vec<String>, String>>,
    destination: PathBuf,
}

impl App {
    pub(super) fn export_dialog(&mut self, pdf_only: bool) {
        if self.tab().pdf.is_some() {
            self.notice("PDF 仅供阅读，请在 Markdown 标签中导出", false);
            return;
        }
        if self.exporting.is_some() {
            self.notice("正在导出上一份文档，请稍候", false);
            return;
        }
        let choice =
            self.renderer
                .export_menu(ThemeKind::from_name(&self.cfg.theme), self.dpi, pdf_only);
        self.hover = None;
        let (format, template) = match choice {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(e) => {
                self.notice(e, true);
                return;
            }
        };
        let tab = self.tab();
        let base = tab
            .path
            .as_deref()
            .and_then(|p| p.parent())
            .map(PathBuf::from);
        let stem = tab
            .path
            .as_deref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| tab.name());
        let ext = format.extension();
        let mut dialog = rfd::FileDialog::new()
            .set_title(format!("导出为 {} · {}", format.name(), template.name()))
            .set_file_name(format!("{stem}.{ext}"))
            .add_filter(format.name(), &[ext]);
        if let Some(dir) = &base {
            dialog = dialog.set_directory(dir);
        }
        let Some(destination) = dialog.save_file() else {
            return;
        };
        if !destination
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            error(self.hwnd, &format!("请使用 .{ext} 扩展名。"));
            return;
        }
        if self.tabs.iter().any(|t| {
            t.path
                .as_deref()
                .is_some_and(|p| same_file(p, &destination))
        }) {
            error(self.hwnd, "不能覆盖当前打开的源文档。请另选导出位置。");
            return;
        }
        let text = tab.edit.text().into_owned();
        if text.trim().is_empty() {
            self.notice("当前文档为空，请先添加内容", true);
            return;
        }
        let output = destination.clone();
        let worker = thread::Builder::new()
            .name("document-export".into())
            .spawn(move || export::write(&text, base.as_deref(), &output, format, template));
        match worker {
            Ok(worker) => {
                self.exporting = Some(Job {
                    worker,
                    destination,
                });
                unsafe {
                    SetTimer(Some(self.hwnd), EXPORT_POLL, 150, None);
                }
                self.notice(
                    format!("正在导出 {} · {}", format.name(), template.name()),
                    false,
                );
            }
            Err(e) => error(self.hwnd, &format!("无法开始导出：{e}")),
        }
    }
    pub(super) fn poll_export(&mut self) {
        if self
            .exporting
            .as_ref()
            .is_some_and(|j| !j.worker.is_finished())
        {
            return;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), EXPORT_POLL);
        }
        let Some(job) = self.exporting.take() else {
            return;
        };
        let name = job
            .destination
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        match job
            .worker
            .join()
            .unwrap_or_else(|_| Err("导出线程异常退出".into()))
        {
            Ok(warnings) if warnings.is_empty() => self.notice(format!("已导出 {name}"), false),
            Ok(warnings) => {
                let details = warnings
                    .iter()
                    .take(5)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n");
                let msg = format!(
                    "已导出 {name}，但有 {} 处图片或图表未能呈现。请检查后再传阅。\n\n{details}",
                    warnings.len()
                );
                unsafe {
                    MessageBoxW(
                        Some(self.hwnd),
                        &HSTRING::from(msg),
                        w!("DuoLeaf 双叶 · 导出提醒"),
                        MB_ICONWARNING,
                    );
                }
            }
            Err(e) => error(self.hwnd, &format!("导出失败：{e}")),
        }
        self.redraw();
    }
}
