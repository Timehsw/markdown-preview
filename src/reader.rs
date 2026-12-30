//! Reader controls are isolated from editing commands. Only the active PDF owns
//! a decoder; parked tabs retain a path and normalized reading position.
use super::*;
use std::path::Path;

// Ask the Windows heap to decommit unused segments after the raster worker
// has exited. Never trim live pages or force the process working set down.
pub(super) fn release_idle_heap() {
    use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
    #[repr(C)]
    struct Optimize {
        version: u32,
        flags: u32,
    }
    let info = Optimize {
        version: 1,
        flags: 0,
    };
    unsafe {
        let _ = HeapSetInformation(
            None,
            HeapOptimizeResources,
            Some(std::ptr::addr_of!(info).cast()),
            std::mem::size_of_val(&info),
        );
    }
}

pub(super) fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
}
impl App {
    pub(super) fn sidebar(&self) -> bool {
        if self.tab().pdf.is_some() {
            self.cfg.pdf_sidebar
        } else {
            self.cfg.toc_visible
        }
    }
    pub(super) fn activate_reader(&mut self) {
        let hwnd = self.hwnd;
        let tab = self.current();
        if let (Some(v), Some(path)) = (&mut tab.pdf, &tab.path) {
            v.activate(path.clone(), hwnd);
        }
    }
    pub(super) fn park_reader(&mut self) {
        // At most one parked PDF retains compressed data, regardless of tab count.
        if self.tabs.get(self.active).is_some_and(|t| t.pdf.is_some()) {
            for (i, tab) in self.tabs.iter_mut().enumerate() {
                if i != self.active {
                    if let Some(v) = &mut tab.pdf {
                        v.discard_cache();
                    }
                }
            }
        }
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if let (Some(v), Some(path)) = (&mut tab.pdf, &tab.path) {
            let name = tab
                .canonical
                .as_ref()
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned();
            let position = v.position();
            v.deactivate();
            self.cfg
                .pdf_positions
                .retain(|(p, _)| !p.eq_ignore_ascii_case(&name));
            self.cfg.pdf_positions.insert(0, (name, position));
            self.cfg.pdf_positions.truncate(32);
            unsafe {
                SetTimer(Some(self.hwnd), PDF_IDLE, 850, None);
            }
        }
    }
    pub(super) fn reader_events(&mut self) {
        if self.current().pdf.as_mut().is_some_and(|v| v.poll()) {
            self.redraw();
        }
    }
    pub(super) fn reader_action(&mut self, a: PdfAction) {
        if a == PdfAction::Retry {
            self.park_reader();
            if let Some(v) = self.current().pdf.as_mut() {
                v.discard_cache();
            }
            self.renderer.clear_image_cache();
            self.activate_reader();
        } else if let Some(v) = self.current().pdf.as_mut() {
            v.action(a);
            if a == PdfAction::Confirm && v.entering() {
                let count = v.page_count();
                self.notice(format!("请输入 1 到 {count} 之间的页码"), true);
            } else if matches!(a, PdfAction::Confirm | PdfAction::Cancel | PdfAction::GoTo) {
                self.toast = None;
            }
        }
        self.redraw();
    }
    pub(super) fn reader_key(&mut self, key: usize, ctrl: bool, shift: bool) -> bool {
        use PdfAction::*;
        let Some(v) = self.tab().pdf.as_ref() else {
            return false;
        };
        if v.entering() {
            match key {
                27 | 9 => self.reader_action(Cancel),
                13 => self.reader_action(Confirm),
                65 | 71 if ctrl => self.reader_action(GoTo),
                _ if ctrl => {
                    self.reader_action(Cancel);
                    return false;
                }
                _ => {
                    self.current().pdf.as_mut().unwrap().digit(key);
                    self.toast = None;
                    self.redraw();
                }
            }
            return true;
        }
        let a = if ctrl {
            match key {
                71 => GoTo,
                187 | 107 => ZoomIn,
                189 | 109 => ZoomOut,
                48 | 96 => Actual,
                36 => Jump(0),
                35 => Jump(v.page_count().saturating_sub(1)),
                83 | 80 => {
                    self.notice("PDF 为只读预览，不会覆盖原文件", false);
                    self.redraw();
                    return true;
                }
                _ => return false,
            }
        } else {
            match key {
                36 => Jump(0),
                35 => Jump(v.page_count().saturating_sub(1)),
                187 | 107 => ZoomIn,
                189 | 109 => ZoomOut,
                37 => Prev,
                39 => Next,
                33 | 34 | 32 | 38 | 40 => {
                    let h = self.panes().preview_rect.map_or(600., |r| r.h) * 0.9;
                    let dy = match key {
                        38 => -48.,
                        40 => 48.,
                        33 => -h,
                        32 if shift => -h,
                        _ => h,
                    };
                    self.current().pdf.as_mut().unwrap().scroll(dy, 0.);
                    self.redraw();
                    return true;
                }
                _ => return false,
            }
        };
        self.reader_action(a);
        true
    }
    pub(super) fn reader_wheel(&mut self, x: f32, y: f32, steps: f32, ctrl: bool, shift: bool) {
        let panes = self.panes();
        let Some(v) = self.current().pdf.as_mut() else {
            return;
        };
        if v.entering() {
            v.action(PdfAction::Cancel);
        }
        if panes.toc_rect.is_some_and(|r| r.contains(x, y)) {
            v.scroll_side(-steps * 86.);
        } else if let Some(r) = panes.preview_rect {
            if ctrl {
                v.zoom_by(1.15f32.powf(steps), x - r.x, y - r.y);
            } else if shift {
                v.scroll(0., -steps * 90.);
            } else {
                v.scroll(-steps * 92., 0.);
            }
        }
    }
    pub(super) fn reader_bar(&mut self, sidebar: bool, y: f32, offset: Option<f32>) -> f32 {
        let panes = self.panes();
        let Some(mut area) = (if sidebar {
            panes.toc_rect
        } else {
            panes.preview_rect
        }) else {
            return 0.;
        };
        let Some(v) = self.current().pdf.as_mut() else {
            return 0.;
        };
        let (now, max) = v.scroll_values(sidebar);
        if max <= 0. {
            return 0.;
        }
        if sidebar {
            area.y += pdf::HEAD;
            area.h -= pdf::HEAD;
        }
        let h = (area.h * area.h / (area.h + max)).clamp(28., area.h);
        let rel = y - area.y;
        let grab = rel - (area.h - h) * now / max;
        let delta = offset.unwrap_or_else(|| {
            if (0.0..=h).contains(&grab) {
                grab
            } else {
                h / 2.
            }
        });
        v.scroll_to((rel - delta) / (area.h - h).max(1.), sidebar);
        delta
    }
}
