use super::*;
use windows::Win32::System::{DataExchange::*, Memory::*};

fn copy(hwnd: HWND, text: &str) -> windows::core::Result<()> {
    unsafe {
        let data: Vec<_> = text.encode_utf16().chain([0]).collect();
        OpenClipboard(Some(hwnd))?;
        let result = (|| {
            let mem = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2)?;
            let ptr = GlobalLock(mem);
            if ptr.is_null() {
                let _ = GlobalFree(Some(mem));
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast(), data.len());
            let _ = GlobalUnlock(mem);
            if let Err(e) = EmptyClipboard().and_then(|_| SetClipboardData(13, Some(HANDLE(mem.0))))
            {
                let _ = GlobalFree(Some(mem));
                return Err(e);
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}
fn position(lp: LPARAM) -> POINT {
    POINT {
        x: lp.0 as i16 as i32,
        y: (lp.0 >> 16) as i16 as i32,
    }
}
fn interpolate(anchors: &[(usize, f32)], value: f32, reverse: bool) -> f32 {
    let pair = |(line, y): (usize, f32)| {
        if reverse {
            (y, line as f32)
        } else {
            (line as f32, y)
        }
    };
    let mut prev = if reverse { (0., 1.) } else { (1., 0.) };
    for a in anchors.iter().copied().map(pair) {
        if a.0 > value {
            return prev.1 + (a.1 - prev.1) * ((value - prev.0) / (a.0 - prev.0)).clamp(0., 1.);
        }
        prev = a;
    }
    prev.1
}
impl App {
    pub(super) fn sync_editor(&mut self) {
        let Some(line) = self.tab().edit.editor().map(Editor::first) else {
            return;
        };
        if line != self.tab().first {
            self.current().first = line;
            if self.mode() == ViewMode::Split {
                if let Some(dl) = &self.renderer.doc_layout {
                    let y = if line == 1 {
                        0.
                    } else {
                        interpolate(&dl.line_anchors, line as f32, false)
                    };
                    self.current().scroll = y.min(self.renderer.max_preview_scroll);
                }
            }
        }
    }
    fn jump(&mut self, line: usize) {
        self.current().first = self.tab().edit.editor().map_or(line, |ed| {
            ed.scroll(line);
            ed.first()
        });
    }
    fn scroll(&mut self, y: f32) {
        let y = y.clamp(0., self.renderer.max_preview_scroll);
        self.current().scroll = y;
        if self.mode() == ViewMode::Split {
            if let Some(dl) = &self.renderer.doc_layout {
                let line = interpolate(&dl.line_anchors, y, true) as usize;
                self.jump(line.max(1));
            }
        }
    }
    fn zoom(&mut self, factor: f32) {
        if let Some(lb) = &mut self.light {
            lb.scale = (lb.scale * factor).clamp(0.1, 16.);
        }
    }
    fn recent(&mut self) {
        let theme = ThemeKind::from_name(&self.cfg.theme);
        match self
            .renderer
            .recent_menu(&self.cfg.recent_files, theme, self.dpi)
        {
            Ok(Some(i)) => self.open(self.cfg.recent_files[i].clone().into()),
            Ok(None) => (),
            Err(e) => self.notice(e, true),
        }
        self.hover = None;
    }
    fn act(&mut self, hit: UiHit) {
        if self.update.is_some() && !matches!(hit, UiHit::UpdClose | UiHit::UpdPrimary) {
            return;
        }
        match hit {
            UiHit::Pdf(a) => {
                self.reader_action(a);
                self.focus();
                return;
            }
            UiHit::BtnExport => self.export_dialog(false),
            UiHit::UpdPrimary => maintenance::primary(&mut self.update),
            UiHit::UpdClose => maintenance::dismiss(&mut self.update),
            UiHit::TabAdd | UiHit::BtnNew => {
                if let Err(e) = self.add(None, "") {
                    error(self.hwnd, &e);
                }
            }
            UiHit::TabSelect(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.select(i);
                }
            }
            UiHit::TabClose(id) => {
                if let Some(i) = self.tabs.iter().position(|t| t.id == id) {
                    self.close_tab(i);
                }
            }
            UiHit::BtnOpen => {
                if let Some(paths) = rfd::FileDialog::new()
                    .add_filter(
                        "支持的文档",
                        &["md", "markdown", "mdown", "mkd", "txt", "pdf"],
                    )
                    .add_filter("PDF", &["pdf"])
                    .add_filter("Markdown", &["md", "markdown", "mdown", "mkd", "txt"])
                    .add_filter("所有文件", &["*"])
                    .pick_files()
                {
                    self.open_many(paths);
                }
            }
            UiHit::BtnRecent => self.recent(),
            UiHit::BtnSave | UiHit::BtnSaveAs => {
                self.save(matches!(hit, UiHit::BtnSaveAs));
            }
            UiHit::BtnToc if self.tab().pdf.is_some() => {
                self.cfg.pdf_sidebar = !self.cfg.pdf_sidebar
            }
            UiHit::BtnToc => self.cfg.toc_visible = !self.cfg.toc_visible,
            UiHit::ViewMode(m) => self.cfg.view_mode = m.as_name().into(),
            UiHit::Theme(t) => {
                self.cfg.theme = t.as_name().into();
                unsafe {
                    if let Some(ed) = self.tab().edit.editor() {
                        let _ = InvalidateRect(Some(ed.hwnd), None, true);
                    }
                }
            }
            UiHit::BtnUpdate => maintenance::check(true),
            UiHit::Minimize | UiHit::Maximize | UiHit::CloseWindow => unsafe {
                let command = match hit {
                    UiHit::Minimize => SC_MINIMIZE,
                    UiHit::Maximize if IsZoomed(self.hwnd).as_bool() => SC_RESTORE,
                    UiHit::Maximize => SC_MAXIMIZE,
                    _ => SC_CLOSE,
                };
                let _ = PostMessageW(
                    Some(self.hwnd),
                    WM_SYSCOMMAND,
                    WPARAM(command as usize),
                    LPARAM(0),
                );
                return;
            },
            UiHit::TocItem(i) => {
                if let Some(toc) = self.tab().doc.as_ref().and_then(|doc| doc.toc.get(i)) {
                    let line = toc.line;
                    let y = self
                        .renderer
                        .doc_layout
                        .as_ref()
                        .and_then(|d| d.heading_offsets.get(&toc.id))
                        .copied()
                        .unwrap_or(0.);
                    self.current().scroll = (y - 8.).max(0.);
                    self.jump(line);
                }
            }
            UiHit::ExternalLink(url) => {
                let lower = url.to_ascii_lowercase();
                if ["https://", "http://", "mailto:"]
                    .iter()
                    .any(|p| lower.starts_with(p))
                {
                    unsafe {
                        ShellExecuteW(
                            Some(self.hwnd),
                            w!("open"),
                            &HSTRING::from(url),
                            None,
                            None,
                            SW_SHOW,
                        );
                    }
                }
            }
            UiHit::CopyCode(text) => match copy(self.hwnd, &text) {
                Ok(()) => self.notice("代码已复制", false),
                Err(e) => self.notice(e.to_string(), true),
            },
            UiHit::OpenLightbox(target) => {
                self.light = Some(LightboxState {
                    target,
                    scale: 1.,
                    offset_x: 0.,
                    offset_y: 0.,
                })
            }
            UiHit::LbClose => self.light = None,
            UiHit::LbZoomIn => self.zoom(1.2),
            UiHit::LbZoomOut => self.zoom(1. / 1.2),
            UiHit::LbZoomReset => {
                if let Some(lb) = &mut self.light {
                    lb.scale = 1.;
                    lb.offset_x = 0.;
                    lb.offset_y = 0.;
                }
            }
            _ => return,
        }
        self.layout();
        self.focus();
    }
    pub(super) unsafe fn key(&mut self, key: usize) -> bool {
        if self.update.is_some() {
            if key == 27 {
                self.act(UiHit::UpdClose);
            }
            return true;
        }
        let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
        let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
        if self.reader_key(key, ctrl, shift) {
            return true;
        }
        if self.light.is_some() {
            match key {
                27 => self.act(UiHit::LbClose),
                187 | 107 => self.act(UiHit::LbZoomIn),
                189 | 109 => self.act(UiHit::LbZoomOut),
                _ => {}
            }
            return true;
        }
        let editor = self.tab().edit.editor().filter(|ed| GetFocus() == ed.hwnd);
        let editing = editor.is_some();
        if ctrl {
            match key {
                78 => self.act(UiHit::BtnNew),
                79 => self.act(UiHit::BtnOpen),
                80 => self.export_dialog(true),
                83 => self.act(if shift {
                    UiHit::BtnSaveAs
                } else {
                    UiHit::BtnSave
                }),
                87 => self.act(UiHit::TabClose(self.tab().id)),
                9 => {
                    let n = self.tabs.len();
                    self.select((self.active + if shift { n - 1 } else { 1 }) % n);
                }
                86 if editing => match images::paste(self.tab().path.as_deref()) {
                    Ok(Some(md)) => editor.unwrap().replace(&md),
                    Ok(None) => return false,
                    Err(e) => self.notice(e, true),
                },
                65 | 66 | 73 if editing => return editor.unwrap().shortcut(key, shift),
                _ => return false,
            }
        } else if editing && key == 9 {
            return editor.unwrap().shortcut(key, shift);
        } else if !editing && self.mode() != ViewMode::Edit {
            let y = self.tab().scroll;
            let page = self.height as f32 / self.scale() - TOP_CHROME_H - STATUSBAR_H;
            self.scroll(match key {
                33 => y - page,
                34 => y + page,
                38 => y - 40.,
                40 => y + 40.,
                36 => 0.,
                35 => self.renderer.max_preview_scroll,
                _ => return false,
            });
        } else {
            return false;
        }
        self.redraw();
        true
    }
    fn drag_to(&mut self, x: f32, y: f32) {
        match self.drag {
            Some(Drag::PdfPan(px, py)) => {
                if let Some(v) = self.current().pdf.as_mut() {
                    v.scroll(py - y, px - x);
                    self.drag = Some(Drag::PdfPan(x, y));
                }
            }
            Some(Drag::PdfScroll(sidebar, delta)) => {
                self.reader_bar(sidebar, y, Some(delta));
            }
            Some(Drag::Split) => {
                let start = self.panes().toc_rect.map_or(0., |r| r.w);
                self.cfg.split_ratio = ((x - start)
                    / (self.width as f32 / self.scale() - start - SPLITTER_W))
                    .clamp(0.2, 0.8);
                self.layout();
            }
            Some(Drag::Scroll) => {
                if let Some(r) = self.renderer.preview_scrollbar_track {
                    let max = self.renderer.max_preview_scroll;
                    let h = (r.h * r.h / (max + r.h)).clamp(28., r.h);
                    self.scroll(max * (y - r.y - h / 2.) / (r.h - h).max(1.));
                }
            }
            Some(Drag::Pan(px, py)) => {
                if let Some(lb) = &mut self.light {
                    lb.offset_x += x - px;
                    lb.offset_y += y - py;
                    self.drag = Some(Drag::Pan(x, y));
                }
            }
            None => {}
        }
    }
    pub(super) unsafe fn input(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if self.update.is_some() {
            match msg {
                WM_MOUSEWHEEL => return Some(LRESULT(0)),
                WM_LBUTTONDOWN => {
                    let pt = position(lp);
                    if let Some(hit) = self
                        .renderer
                        .hit_test(pt.x as f32 / self.scale(), pt.y as f32 / self.scale())
                    {
                        self.act(hit);
                    }
                    return Some(LRESULT(0));
                }
                WM_DROPFILES => {
                    DragFinish(HDROP(wp.0 as _));
                    return Some(LRESULT(0));
                }
                _ => {}
            }
        }
        let mut pt = position(lp);
        if msg == WM_MOUSEWHEEL {
            let _ = ScreenToClient(self.hwnd, &mut pt);
        }
        let (x, y) = (pt.x as f32 / self.scale(), pt.y as f32 / self.scale());
        match msg {
            WM_DROPFILES => {
                let drop = HDROP(wp.0 as _);
                for i in 0..DragQueryFileW(drop, u32::MAX, None) {
                    let mut buf = vec![0; DragQueryFileW(drop, i, None) as usize + 1];
                    let len = DragQueryFileW(drop, i, Some(&mut buf));
                    let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
                    let ext = path
                        .extension()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_lowercase();
                    match ext.as_str() {
                        "pdf" => self.open(path),
                        "jpg" | "jpeg" | "png" | "bmp" | "gif" | "webp" | "tif" | "tiff" => {
                            if self.tab().pdf.is_some() {
                                self.notice("图片只能插入 Markdown 文档", false);
                                continue;
                            }
                            let md = images::reference(&path, self.tab().path.as_deref());
                            if let Some(ed) = self.mount_editor() {
                                ed.replace(&md);
                            }
                        }
                        "md" | "markdown" | "mdown" | "mkd" | "txt" => self.open(path),
                        _ => self.notice("不支持此文件类型", true),
                    }
                }
                DragFinish(drop);
            }
            WM_MOUSEWHEEL => {
                let steps = (wp.0 >> 16) as i16 as f32 / 120.;
                if self.light.is_some() {
                    self.zoom(1.15f32.powf(steps));
                } else if (TOOLBAR_H..TOP_CHROME_H).contains(&y) {
                    self.tabs_x =
                        (self.tabs_x - steps * 100.).clamp(0., self.renderer.max_tab_scroll);
                } else if self.tab().pdf.is_some() {
                    self.reader_wheel(
                        x,
                        y,
                        steps,
                        GetKeyState(VK_CONTROL.0 as i32) < 0 || wp.0 & 8 != 0,
                        GetKeyState(VK_SHIFT.0 as i32) < 0 || wp.0 & 4 != 0,
                    );
                } else if self.panes().toc_rect.is_some_and(|r| r.contains(x, y)) {
                    self.current().toc =
                        (self.tab().toc - steps * 64.).clamp(0., self.renderer.max_toc_scroll);
                } else if self.panes().preview_rect.is_some_and(|r| r.contains(x, y)) {
                    self.scroll(self.tab().scroll - steps * 88.);
                } else {
                    return None;
                }
            }
            WM_MOUSEMOVE => {
                let old = self.hover;
                if old.is_none() {
                    let mut tracker = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        ..Default::default()
                    };
                    let _ = TrackMouseEvent(&mut tracker);
                }
                self.hover = Some((x, y));
                self.drag_to(x, y);
                let cursor = match self.renderer.hit_test(x, y) {
                    Some(UiHit::Splitter) => IDC_SIZEWE,
                    Some(UiHit::LbStage) => IDC_SIZEALL,
                    Some(UiHit::Pdf(PdfAction::GoTo)) => IDC_IBEAM,
                    Some(UiHit::Pdf(PdfAction::Pan)) => {
                        if self.drag.is_some() {
                            IDC_SIZEALL
                        } else {
                            IDC_ARROW
                        }
                    }
                    Some(_) => IDC_HAND,
                    None => IDC_ARROW,
                };
                SetCursor(LoadCursorW(None, cursor).ok());
                if self.drag.is_none() && self.renderer.same_hover(old, self.hover) {
                    return Some(LRESULT(0));
                }
            }
            // WM_MOUSELEAVE / WM_NCMOUSELEAVE
            0x02a3 | 0x02a2 => self.hover = None,
            WM_LBUTTONDOWN => {
                let hit = self.renderer.hit_test(x, y);
                if self.tab().pdf.as_ref().is_some_and(|v| v.entering())
                    && !matches!(hit, Some(UiHit::Pdf(PdfAction::GoTo)))
                {
                    self.reader_action(PdfAction::Cancel);
                }
                self.drag = match hit {
                    Some(UiHit::Pdf(PdfAction::Pan)) => Some(Drag::PdfPan(x, y)),
                    Some(UiHit::Pdf(a @ (PdfAction::Scroll | PdfAction::SidebarScroll))) => {
                        let side = a == PdfAction::SidebarScroll;
                        Some(Drag::PdfScroll(side, self.reader_bar(side, y, None)))
                    }
                    Some(UiHit::Splitter) => Some(Drag::Split),
                    Some(UiHit::PreviewScrollbar) => Some(Drag::Scroll),
                    Some(UiHit::LbStage) => Some(Drag::Pan(x, y)),
                    Some(h) => {
                        self.act(h);
                        None
                    }
                    None => {
                        if self.panes().preview_rect.is_some_and(|r| r.contains(x, y)) {
                            let _ = SetFocus(Some(self.hwnd));
                        }
                        None
                    }
                };
                if self.drag.is_some() {
                    let _ = SetCapture(self.hwnd);
                    self.drag_to(x, y);
                }
            }
            WM_LBUTTONUP => {
                if self.drag.take().is_some() {
                    let _ = ReleaseCapture();
                }
            }
            WM_CAPTURECHANGED => self.drag = None,
            _ => return None,
        }
        self.redraw();
        Some(LRESULT(0))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_mapping() {
        let anchors = [(1, 20.), (11, 220.), (21, 320.)];
        assert_eq!(interpolate(&anchors, 6., false), 120.);
        assert_eq!(interpolate(&anchors, 120., true), 6.);
        assert_eq!(interpolate(&anchors, 400., true), 21.);
    }
}
