#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod chrome;
mod editor;
mod images;
mod instance;
mod interaction;
mod maintenance;
mod publish;
mod reader;

use editor::{Editor, Source};
use marklite::{
    config::AppConfig,
    markdown::{parse_markdown, ParsedDoc},
    pdf::{self, Action as PdfAction, View as PdfView},
    render::*,
    theme::{colorref, Palette, ThemeKind},
    updater::CURRENT_VERSION,
};
use std::{cell::RefCell, fs, path::PathBuf};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const IMAGE_READY: u32 = WM_APP + 1;
const CHANGED: u32 = WM_APP + 2;
const PARSE: usize = 1;
const FEEDBACK: usize = 2;
const EXPORT_POLL: usize = 3;
const PDF_IDLE: usize = 4;
thread_local! { static APP:RefCell<Option<App>>=const {RefCell::new(None)}; }

struct Tab {
    pdf: Option<Box<PdfView>>,
    id: u64,
    path: Option<PathBuf>,
    canonical: Option<PathBuf>,
    edit: Source,
    dirty: bool,
    pending: bool,
    bom: bool,
    crlf: bool,
    doc: Option<ParsedDoc>,
    scroll: f32,
    toc: f32,
    first: usize,
}
impl Tab {
    fn name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("未命名 {}", self.id))
    }
    fn parse(&mut self) {
        self.doc = Some(parse_markdown(
            &self.edit.text(),
            self.path.as_deref().and_then(|p| p.parent()),
        ));
        self.pending = false;
    }

    fn text_for_disk(&self) -> std::borrow::Cow<'_, str> {
        let mut text = self.edit.text();
        // Unmounted snapshots already contain the original line endings.
        if self.crlf && self.edit.editor().is_some() {
            text = text.replace('\n', "\r\n").into();
        }
        if self.bom {
            text.to_mut().insert(0, '\u{feff}');
        }
        text
    }
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn preview_then_edit_preserves_text_when_preview_is_evicted() {
        let parent = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                600,
                400,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let mut tab = Tab {
            pdf: None,
            id: 1,
            path: None,
            canonical: None,
            dirty: false,
            pending: false,
            bom: true,
            crlf: true,
            doc: None,
            scroll: 0.,
            toc: 0.,
            first: 1,
            edit: Source::Snapshot("# 文档\r\n正文😀".into()),
        };
        tab.parse();
        assert!(tab.edit.editor().is_none());
        let original = "\u{feff}# 文档\r\n正文😀";
        assert_eq!(tab.text_for_disk(), original);
        let hwnd = tab.edit.mount(parent, 96).unwrap().hwnd;
        assert_eq!(tab.text_for_disk(), original);
        tab.edit.editor().unwrap().replace("# 新增\n");
        tab.doc = None;
        tab.parse();
        assert_eq!(tab.doc.as_ref().unwrap().toc.len(), 2);
        assert_eq!(tab.edit.mount(parent, 96).unwrap().hwnd, hwnd);
        assert_eq!(tab.text_for_disk(), "\u{feff}# 新增\r\n# 文档\r\n正文😀");
        unsafe {
            SendMessageW(hwnd, WM_UNDO, None, None);
        }
        assert_eq!(tab.text_for_disk(), original);
        drop(tab);
        unsafe {
            DestroyWindow(parent).unwrap();
        }
    }
}

enum Drag {
    PdfPan(f32, f32),
    PdfScroll(bool, f32),
    Split,
    Scroll,
    Pan(f32, f32),
}
struct App {
    hwnd: HWND,
    cfg: AppConfig,
    renderer: NativeRenderer,
    tabs: Vec<Tab>,
    active: usize,
    next: u64,
    rev: u64,
    dpi: u32,
    width: u32,
    height: u32,
    tabs_x: f32,
    hover: Option<(f32, f32)>,
    drag: Option<Drag>,
    light: Option<LightboxState>,
    toast: Option<(String, bool)>,
    update: Option<UpdateModalState>,
    exporting: Option<publish::Job>,
}
fn error(hwnd: HWND, msg: &str) {
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(msg),
            w!("DuoLeaf 双叶"),
            MB_ICONERROR,
        );
    }
}
impl App {
    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }
    fn current(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.
    }
    fn mode(&self) -> ViewMode {
        if self.tab().pdf.is_some() {
            return ViewMode::Preview;
        }
        ViewMode::from_name(&self.cfg.view_mode)
    }
    fn panes(&self) -> PaneGeometry {
        compute_pane_geometry(
            self.width as f32 / self.scale(),
            self.height as f32 / self.scale(),
            self.mode(),
            self.sidebar(),
            self.cfg.split_ratio,
        )
    }
    fn redraw(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
    fn notice(&mut self, msg: impl Into<String>, bad: bool) {
        self.toast = Some((msg.into(), bad));
        unsafe {
            SetTimer(Some(self.hwnd), FEEDBACK, 2200, None);
        }
    }
    fn title(&self) {
        let t = self.tab();
        unsafe {
            let _ = SetWindowTextW(
                self.hwnd,
                &HSTRING::from(format!(
                    "{}{} — DuoLeaf 双叶",
                    if t.dirty { "*" } else { "" },
                    t.name()
                )),
            );
        }
    }
    fn mount_editor(&mut self) -> Option<&Editor> {
        if self.tab().pdf.is_some() {
            return None;
        }
        let (hwnd, dpi) = (self.hwnd, self.dpi);
        match self.current().edit.mount(hwnd, dpi) {
            Ok(ed) => Some(ed),
            Err(e) => {
                error(hwnd, &e);
                None
            }
        }
    }
    fn layout(&mut self) {
        if let Some(pane) = self.panes().preview_rect {
            if let Some(v) = self.current().pdf.as_mut() {
                v.resize(pane.w, pane.h);
            }
        }
        unsafe {
            if let Some(r) = self
                .panes()
                .editor_rect
                .filter(|_| self.light.is_none() && self.update.is_none())
            {
                let scale = self.scale();
                let px = |v: f32| (v * scale).round() as i32;
                let first = self.tab().first;
                let Some(editor) = self.mount_editor() else {
                    self.cfg.view_mode = ViewMode::Preview.as_name().into();
                    self.redraw();
                    return;
                };
                let ed = editor.hwnd;
                let _ = MoveWindow(ed, px(r.x), px(r.y + 9.), px(r.w), px(r.h - 9.), true);
                editor.scroll(first);
                let _ = ShowWindow(ed, SW_SHOWNA);
            } else if let Some(ed) = self.tab().edit.editor() {
                let _ = ShowWindow(ed.hwnd, SW_HIDE);
            }
        }
        self.redraw();
    }
    fn focus(&self) {
        unsafe {
            let _ = SetFocus(Some(
                if self.light.is_none() && self.update.is_none() && self.mode() != ViewMode::Preview
                {
                    self.tab().edit.editor().map_or(self.hwnd, |ed| ed.hwnd)
                } else {
                    self.hwnd
                },
            ));
        }
    }
    fn resize(&mut self) {
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut rc);
            if rc.right < 100 || rc.bottom < 100 {
                return;
            }
            let initial = self.width == 0;
            self.width = rc.right as u32;
            self.height = rc.bottom as u32;
            if initial {
                self.reveal_active_tab();
            }
            self.layout();
        }
    }
    fn reveal_active_tab(&mut self) {
        let names = self.tab_entries();
        self.tabs_x =
            self.renderer
                .reveal_tab(&names, self.width as f32 / self.scale(), self.tabs_x);
    }
    fn select(&mut self, i: usize) {
        // Re-selecting the current PDF (also via Recent and WM_COPYDATA) must
        // not invalidate any decoded tiles or reset its viewport.
        if self.active == i && self.tabs[i].pdf.as_ref().is_some_and(|v| v.running()) {
            self.focus();
            return;
        }
        if self.active != i {
            self.park_reader();
            if let Some(t) = self.tabs.get_mut(self.active) {
                // The source, not this disposable preview, owns unsaved changes.
                t.doc = None;
                if let Some(ed) = t.edit.editor() {
                    unsafe {
                        let _ = ShowWindow(ed.hwnd, SW_HIDE);
                    }
                }
            }
        }
        self.active = i;
        self.drag = None;
        self.light = None;
        self.rev += 1;
        if self.tab().pdf.is_some() {
            self.activate_reader();
        } else if self.tab().pending || self.tab().doc.is_none() {
            self.current().parse();
        }
        self.renderer.clear_image_cache();
        self.renderer.doc_layout = None;
        self.title();
        if self.width != 0 {
            self.reveal_active_tab();
            self.layout();
            self.focus();
        }
    }
    fn add(&mut self, path: Option<PathBuf>, text: &str) -> Result<(), String> {
        let canonical = path.as_ref().and_then(|p| p.canonicalize().ok());
        let idx = self.queue(path, canonical, text.to_owned())?;
        self.select(idx);
        Ok(())
    }
    fn queue(
        &mut self,
        path: Option<PathBuf>,
        canonical: Option<PathBuf>,
        mut text: String,
    ) -> Result<usize, String> {
        if text.contains('\0') {
            return Err("文档含有空字符，无法作为文本安全打开。".into());
        }
        let bom = text.starts_with('\u{feff}');
        if bom {
            text.remove(0);
        }
        self.next += 1;
        self.tabs.push(Tab {
            pdf: None,
            id: self.next,
            path,
            canonical,
            doc: None,
            bom,
            crlf: text.contains("\r\n"),
            edit: Source::Snapshot(text),
            dirty: false,
            pending: false,
            scroll: 0.,
            toc: 0.,
            first: 1,
        });
        Ok(self.tabs.len() - 1)
    }
    fn open(&mut self, path: PathBuf) {
        self.open_many([path]);
    }
    fn open_many(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        // Capture every file once, but only parse and display the final selection.
        let mut last = None;
        for path in paths {
            if let Some(i) = self.queue_file(path) {
                last = Some(i);
            }
        }
        if let Some(i) = last {
            self.select(i);
        }
    }
    fn queue_file(&mut self, path: PathBuf) -> Option<usize> {
        let path = std::path::absolute(&path).unwrap_or(path);
        let canonical = path.canonicalize().ok();
        if let Some(idx) = self.tabs.iter().position(|t| {
            t.path
                .as_ref()
                .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
                || (canonical.is_some() && canonical == t.canonical)
        }) {
            return Some(idx);
        }
        if reader::is_pdf(&path) {
            let key = canonical.as_ref().unwrap_or(&path).to_string_lossy();
            let saved = self
                .cfg
                .pdf_positions
                .iter()
                .find(|(p, _)| p.eq_ignore_ascii_case(&key))
                .map(|(_, pos)| pos.clone())
                .unwrap_or_default();
            let idx = self
                .queue(Some(path.clone()), canonical, String::new())
                .ok()?;
            self.tabs[idx].pdf = Some(Box::new(PdfView::new(saved)));
            self.cfg.add_recent_file(&path.to_string_lossy());
            return Some(idx);
        }
        match fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| self.queue(Some(path.clone()), canonical, text))
        {
            Ok(idx) => {
                self.cfg.add_recent_file(&path.to_string_lossy());
                Some(idx)
            }
            Err(e) => {
                error(self.hwnd, &format!("无法打开 {}：{e}", path.display()));
                None
            }
        }
    }
    fn save(&mut self, ask: bool) -> bool {
        if self.tab().pdf.is_some() {
            self.notice("PDF 仅供阅读，原文件不会被修改", false);
            return false;
        }
        let t = self.tab();
        let path = if ask || t.path.is_none() {
            let mut dlg =
                rfd::FileDialog::new().add_filter("Markdown", &["md", "markdown", "mdown", "txt"]);
            if let Some(p) = &t.path {
                if let Some(dir) = p.parent() {
                    dlg = dlg.set_directory(dir);
                }
                dlg = dlg.set_file_name(t.name());
            } else {
                dlg = dlg.set_file_name(format!("{}.md", t.name()));
            }
            let Some(p) = dlg.save_file() else {
                return false;
            };
            p
        } else {
            t.path.clone().unwrap()
        };
        if reader::is_pdf(&path) {
            error(
                self.hwnd,
                "请使用「导出」生成 PDF，不能用 Markdown 覆盖 PDF 文件。",
            );
            return false;
        }
        if self.tabs.iter().any(|other| {
            other.id != t.id && other.path.as_ref().is_some_and(|p| same_file(p, &path))
        }) {
            error(self.hwnd, "目标文件正在另一个标签中打开。");
            return false;
        }
        if let Err(e) = fs::write(&path, t.text_for_disk().as_bytes()) {
            error(self.hwnd, &format!("保存失败：{e}"));
            return false;
        }
        self.cfg.add_recent_file(&path.to_string_lossy());
        let t = self.current();
        t.canonical = path.canonicalize().ok();
        t.path = Some(path);
        t.dirty = false;
        t.parse();
        self.rev += 1;
        self.title();
        self.notice("已保存", false);
        true
    }
    fn confirm(&mut self) -> bool {
        if !self.tab().dirty {
            return true;
        }
        let prompt = format!("是否保存对“{}”的修改？", self.tab().name());
        match unsafe {
            MessageBoxW(
                Some(self.hwnd),
                &HSTRING::from(prompt),
                w!("DuoLeaf 双叶"),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        } {
            IDYES => self.save(false),
            IDNO => true,
            _ => false,
        }
    }
    fn close_tab(&mut self, i: usize) {
        if i != self.active && !self.tabs[i].dirty {
            // Closing an untouched background tab must not instantiate its editor.
            self.tabs.remove(i);
            if i < self.active {
                self.active -= 1;
            }
            self.reveal_active_tab();
            self.redraw();
            return;
        }
        let old = self.tab().id;
        self.select(i);
        if !self.confirm() {
            return;
        }
        if self.tabs.len() == 1 {
            if let Err(e) = self.add(None, "") {
                error(self.hwnd, &e);
                return;
            }
        }
        if self.active == i {
            self.park_reader();
        }
        self.tabs.remove(i);
        self.active = usize::MAX;
        let next = self
            .tabs
            .iter()
            .position(|t| t.id == old)
            .unwrap_or(i.min(self.tabs.len() - 1));
        self.select(next);
    }
    fn close(&mut self) {
        if self.exporting.is_some() {
            self.notice("文档正在导出，请在导出完成后退出", false);
            self.redraw();
            return;
        }
        maintenance::dismiss(&mut self.update);
        for i in 0..self.tabs.len() {
            if self.tabs[i].dirty {
                self.select(i);
                if !self.confirm() {
                    return;
                }
            }
        }
        self.park_reader();
        unsafe {
            if !IsZoomed(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() {
                let mut r = RECT::default();
                if GetWindowRect(self.hwnd, &mut r).is_ok() {
                    self.cfg.window_width = ((r.right - r.left) as f32 / self.scale()) as u32;
                    self.cfg.window_height = ((r.bottom - r.top) as f32 / self.scale()) as u32;
                }
            }
            self.cfg.save();
            let _ = DestroyWindow(self.hwnd);
        }
    }
    fn tab_entries(&self) -> Vec<TabBarEntry> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, t)| TabBarEntry {
                id: t.id,
                name: t.name(),
                dirty: t.dirty,
                active: i == self.active,
            })
            .collect()
    }
    fn receive_update(&mut self) {
        if let Some(state) = maintenance::take_event() {
            let opening = self.update.is_none();
            self.update = Some(state);
            if opening {
                self.light = None;
                if self.drag.take().is_some() {
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                }
                self.toast = None;
                self.layout();
                self.focus();
            } else {
                self.redraw();
            }
        }
    }
    fn paint(&mut self, dc: HDC) {
        let palette = Palette::for_theme(ThemeKind::from_name(&self.cfg.theme));
        let tabs = self.tab_entries();
        let t = &self.tabs[self.active];
        let editor = t.edit.editor();
        let empty = ParsedDoc {
            blocks: Vec::new(),
            toc: Vec::new(),
            word_count: 0,
            line_count: 0,
        };
        let doc = t.doc.as_ref().unwrap_or(&empty);
        let (cursor_line, cursor_col) = editor.map_or((1, 1), Editor::cursor);
        let path = t
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| t.name());
        let st = PaintState {
            pdf: t.pdf.as_deref(),
            width_dip: self.width as f32 / self.scale(),
            height_dip: self.height as f32 / self.scale(),
            palette: &palette,
            view_mode: self.mode(),
            toc_visible: self.sidebar(),
            split_ratio: self.cfg.split_ratio,
            tabs: &tabs,
            tab_scroll_x: self.tabs_x,
            hover_pos: self.hover,
            version: CURRENT_VERSION,
            has_update_badge: false,
            doc,
            doc_rev: self.rev,
            toc_scroll_y: t.toc,
            preview_scroll_y: t.scroll,
            editor_first_line: editor.map_or(t.first, Editor::first),
            editor_line_count: doc.line_count,
            editor_line_height_dip: editor.map_or(18., |ed| ed.line_height() / self.scale()),
            status_path: &path,
            cursor_line,
            cursor_col,
            copied_feedback: false,
            toast: self.toast.as_ref().map(|(s, b)| (s.as_str(), *b)),
            lightbox: self.light.as_ref(),
            update_modal: self.update.as_ref(),
        };
        if let Err(e) = self
            .renderer
            .paint(dc, self.width, self.height, self.dpi as f32, &st)
        {
            eprintln!("{e}");
        }
        if self.mode() != ViewMode::Edit {
            self.current().scroll = self.tab().scroll.min(self.renderer.max_preview_scroll);
        }
        self.tabs_x = self.tabs_x.min(self.renderer.max_tab_scroll);
    }
}
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    a == b
        || a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
        || matches!((a.canonicalize(),b.canonicalize()),(Ok(x),Ok(y)) if x==y)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(result) = chrome::frame(hwnd, msg, wp, lp) {
        return result;
    }
    match msg {
        WM_MEASUREITEM | WM_DRAWITEM if wp.0 == 0 && recent::handle(msg, lp) => return LRESULT(1),
        WM_DESTROY => {
            PostQuitMessage(0);
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_GETMINMAXINFO => {
            let p = &mut *(lp.0 as *mut MINMAXINFO);
            let dpi = GetDpiForWindow(hwnd).max(96) as i32;
            p.ptMinTrackSize = POINT {
                x: 820 * dpi / 96,
                y: 480 * dpi / 96,
            };
            return LRESULT(0);
        }
        WM_COMMAND if (wp.0 >> 16) == 0x300 => {
            // Programmatic edits re-enter this procedure while the UI state is borrowed.
            if APP.with(|cell| cell.try_borrow().is_err()) {
                let _ = PostMessageW(Some(hwnd), CHANGED, wp, lp);
                return LRESULT(0);
            }
            return proc(hwnd, CHANGED, wp, lp);
        }
        WM_CLOSE if APP.with(|cell| cell.try_borrow().is_err()) => return LRESULT(0),
        _ => {}
    }
    let result = APP.with(|cell| {
        let mut state = cell.try_borrow_mut().ok()?;
        let app = state.as_mut()?;
        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                app.paint(dc);
                let _ = EndPaint(hwnd, &ps);
            }
            WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => {
                app.park_reader();
                app.renderer.suspend();
            }
            WM_SIZE if app.tab().pdf.is_some() => {
                app.activate_reader();
                app.resize();
            }
            WM_SIZE => app.resize(),
            WM_DPICHANGED => {
                app.dpi = wp.0 as u16 as u32;
                for t in &mut app.tabs {
                    if let Source::Editing(ed) = &mut t.edit {
                        ed.dpi(app.dpi);
                    }
                }
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                app.resize();
            }
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as _);
                let p = Palette::for_theme(ThemeKind::from_name(&app.cfg.theme));
                let bg = colorref(p.editor_bg_hex);
                SetTextColor(dc, colorref(p.editor_fg_hex));
                SetBkColor(dc, bg);
                SetDCBrushColor(dc, bg);
                return Some(LRESULT(GetStockObject(DC_BRUSH).0 as isize));
            }
            WM_CLOSE => app.close(),
            WM_KILLFOCUS if app.tab().pdf.as_ref().is_some_and(|v| v.entering()) => {
                app.reader_action(PdfAction::Cancel)
            }
            WM_COPYDATA => {
                app.open_many(instance::receive(lp));
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                app.focus();
                return Some(LRESULT(1));
            }
            CHANGED => {
                if let Some(i) = app
                    .tabs
                    .iter()
                    .position(|t| t.edit.editor().is_some_and(|ed| ed.hwnd.0 as isize == lp.0))
                {
                    let t = &mut app.tabs[i];
                    t.dirty = true;
                    t.pending = true;
                    if i == app.active {
                        app.title();
                        SetTimer(Some(hwnd), PARSE, 80, None);
                    }
                    app.redraw();
                }
            }
            maintenance::UPDATE_EVENT => app.receive_update(),
            WM_TIMER if wp.0 == EXPORT_POLL => app.poll_export(),
            WM_TIMER if wp.0 == PDF_IDLE => {
                let _ = KillTimer(Some(hwnd), PDF_IDLE);
                if app.tab().pdf.is_none() || IsIconic(hwnd).as_bool() {
                    reader::release_idle_heap();
                }
            }
            WM_TIMER => {
                let _ = KillTimer(Some(hwnd), wp.0);
                if wp.0 == PARSE && app.tab().pending {
                    app.current().parse();
                    app.rev += 1;
                }
                if wp.0 == FEEDBACK {
                    app.toast = None;
                }
                app.redraw();
            }
            IMAGE_READY => app.redraw(),
            pdf::READY => app.reader_events(),
            WM_COMMAND => {
                app.sync_editor();
                app.redraw();
            }
            _ => return app.input(msg, wp, lp),
        }
        Some(LRESULT(0))
    });
    result.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
}

unsafe fn run(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    let cfg = AppConfig::load();
    let module: HINSTANCE = GetModuleHandleW(None).map_err(|e| e.to_string())?.into();
    let class = w!("MarkLiteNative");
    let wc = WNDCLASSW {
        hInstance: module,
        lpszClassName: class,
        lpfnWndProc: Some(proc),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        hIcon: LoadIconW(Some(module), PCWSTR(1 as _)).unwrap_or_default(),
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return Err("无法注册窗口类".into());
    }
    let px = |v: u32| (v as f32 * GetDpiForSystem() as f32 / 96.) as i32;
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        class,
        w!("DuoLeaf 双叶"),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        px(cfg.window_width.max(820)).min(GetSystemMetrics(SM_CXSCREEN)),
        px(cfg.window_height).min(GetSystemMetrics(SM_CYSCREEN)),
        None,
        None,
        Some(module),
        None,
    )
    .map_err(|e| e.to_string())?;
    let _ = SetWindowPos(
        hwnd,
        None,
        0,
        0,
        0,
        0,
        SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    let mut app = App {
        hwnd,
        cfg,
        renderer: NativeRenderer::new(hwnd, IMAGE_READY)?,
        tabs: vec![],
        active: 0,
        next: 0,
        rev: 0,
        dpi: GetDpiForWindow(hwnd),
        width: 0,
        height: 0,
        tabs_x: 0.,
        hover: None,
        drag: None,
        light: None,
        toast: None,
        update: None,
        exporting: None,
    };
    app.open_many(paths);
    if app.tabs.is_empty() {
        app.add(None, include_str!("../assets/welcome.md"))?;
    }
    app.resize();
    APP.with(|s| *s.borrow_mut() = Some(app));
    DragAcceptFiles(hwnd, true);
    let _ = ShowWindow(hwnd, SW_SHOW);
    APP.with_borrow(|s| s.as_ref().unwrap().focus());
    maintenance::set_window(hwnd);
    if std::env::current_exe()
        .is_ok_and(|p| same_file(&p, &marklite::installer::installed_exe_path()))
    {
        maintenance::check(false);
        let _ = std::thread::Builder::new()
            .name("installed-migration".into())
            .spawn(marklite::installer::migrate_if_installed);
    }
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        // A native file picker or popup menu may have consumed the notification
        // in its nested message loop while the main state was borrowed.
        APP.with_borrow_mut(|s| {
            let app = s.as_mut().unwrap();
            app.receive_update();
            if app.tab().pdf.is_some() {
                app.reader_events();
            }
        });
        if msg.message == WM_KEYDOWN
            && APP.with_borrow_mut(|s| s.as_mut().unwrap().key(msg.wParam.0))
        {
            continue;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
        if matches!(
            msg.message,
            WM_KEYUP | WM_LBUTTONUP | WM_MOUSEWHEEL | WM_VSCROLL
        ) {
            APP.with_borrow_mut(|s| {
                let a = s.as_mut().unwrap();
                if a.tab().edit.editor().is_some_and(|ed| ed.hwnd == msg.hwnd) {
                    a.sync_editor();
                    a.redraw();
                }
            });
        }
    }
    Ok(APP.with(|s| {
        s.take()
            .unwrap()
            .tabs
            .into_iter()
            .filter_map(|t| t.path)
            .collect()
    }))
}
fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        if !maintenance::startup() {
            return;
        }
        let paths: Vec<_> = std::env::args_os()
            .skip(1)
            .map(PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        if instance::forward(&paths) {
            return;
        }
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let result = run(paths);
        if com.is_ok() {
            CoUninitialize();
        }
        instance::release();
        match result {
            Ok(paths) => maintenance::restart_if_requested(paths),
            Err(e) => error(HWND::default(), &e),
        }
    }
}
