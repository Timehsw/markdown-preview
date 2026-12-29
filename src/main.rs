#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod editor;
mod images;
mod instance;
mod interaction;
mod maintenance;

use editor::Editor;
use marklite::{
    config::AppConfig,
    markdown::{parse_markdown, ParsedDoc},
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
thread_local! { static APP:RefCell<Option<App>>=const {RefCell::new(None)}; }

struct Tab {
    id: u64,
    path: Option<PathBuf>,
    edit: Editor,
    dirty: bool,
    pending: bool,
    bom: bool,
    crlf: bool,
    doc: ParsedDoc,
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
        self.doc = parse_markdown(
            &self.edit.text(),
            self.path.as_deref().and_then(|p| p.parent()),
        );
        self.pending = false;
    }
}

enum Drag {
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
}
fn error(hwnd: HWND, msg: &str) {
    unsafe {
        MessageBoxW(
            Some(hwnd),
            &HSTRING::from(msg),
            w!("MarkLite"),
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
        ViewMode::from_name(&self.cfg.view_mode)
    }
    fn panes(&self) -> PaneGeometry {
        compute_pane_geometry(
            self.width as f32 / self.scale(),
            self.height as f32 / self.scale(),
            self.mode(),
            self.cfg.toc_visible,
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
                    "{}{} — MarkLite",
                    if t.dirty { "*" } else { "" },
                    t.name()
                )),
            );
        }
    }
    fn layout(&self) {
        let ed = self.tab().edit.hwnd;
        unsafe {
            if let Some(r) = self.panes().editor_rect.filter(|_| self.light.is_none()) {
                let px = |v: f32| (v * self.scale()).round() as i32;
                let _ = MoveWindow(ed, px(r.x), px(r.y + 9.), px(r.w), px(r.h - 9.), true);
                let _ = ShowWindow(ed, SW_SHOWNA);
            } else {
                let _ = ShowWindow(ed, SW_HIDE);
            }
        }
        self.redraw();
    }
    fn focus(&self) {
        unsafe {
            let _ = SetFocus(Some(
                if self.light.is_none() && self.mode() != ViewMode::Preview {
                    self.tab().edit.hwnd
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
            self.width = rc.right as u32;
            self.height = rc.bottom as u32;
            self.renderer
                .resize(self.width, self.height, self.dpi as f32);
            self.layout();
        }
    }
    fn select(&mut self, i: usize) {
        if let Some(t) = self.tabs.get(self.active) {
            unsafe {
                let _ = ShowWindow(t.edit.hwnd, SW_HIDE);
            }
        }
        self.active = i;
        self.light = None;
        self.rev += 1;
        if self.tab().pending {
            self.current().parse();
        }
        self.renderer.clear_image_cache();
        self.renderer.doc_layout = None;
        let names = self.tab_entries();
        self.tabs_x =
            self.renderer
                .reveal_tab(&names, self.width as f32 / self.scale(), self.tabs_x);
        self.title();
        self.layout();
        self.focus();
    }
    fn add(&mut self, path: Option<PathBuf>, text: &str) -> Result<(), String> {
        if text.contains('\0') {
            return Err("文档含有空字符，无法作为文本安全打开。".into());
        }
        let bom = text.starts_with('\u{feff}');
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let edit = Editor::new(self.hwnd, text, self.dpi)?;
        let doc = parse_markdown(text, path.as_deref().and_then(|p| p.parent()));
        self.next += 1;
        self.tabs.push(Tab {
            id: self.next,
            path,
            edit,
            doc,
            bom,
            crlf: text.contains("\r\n"),
            dirty: false,
            pending: false,
            scroll: 0.,
            toc: 0.,
            first: 1,
        });
        self.select(self.tabs.len() - 1);
        Ok(())
    }
    fn open(&mut self, path: PathBuf) {
        let path = std::path::absolute(&path).unwrap_or(path);
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|t| t.path.as_ref().is_some_and(|p| same_file(p, &path)))
        {
            self.select(idx);
            return;
        }
        match fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| self.add(Some(path.clone()), &text))
        {
            Ok(()) => self.cfg.add_recent_file(&path.to_string_lossy()),
            Err(e) => error(self.hwnd, &format!("无法打开 {}：{e}", path.display())),
        }
    }
    fn save(&mut self, ask: bool) -> bool {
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
        if self.tabs.iter().any(|other| {
            other.id != t.id && other.path.as_ref().is_some_and(|p| same_file(p, &path))
        }) {
            error(self.hwnd, "目标文件正在另一个标签中打开。");
            return false;
        }
        let mut text = t.edit.text();
        if t.crlf {
            text = text.replace('\n', "\r\n");
        }
        if t.bom {
            text.insert(0, '\u{feff}');
        }
        if let Err(e) = fs::write(&path, text) {
            error(self.hwnd, &format!("保存失败：{e}"));
            return false;
        }
        self.cfg.add_recent_file(&path.to_string_lossy());
        let t = self.current();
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
                w!("MarkLite"),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        } {
            IDYES => self.save(false),
            IDNO => true,
            _ => false,
        }
    }
    fn close_tab(&mut self, i: usize) {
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
        self.tabs.remove(i);
        let next = self
            .tabs
            .iter()
            .position(|t| t.id == old)
            .unwrap_or(i.min(self.tabs.len() - 1));
        self.select(next);
    }
    fn close(&mut self) {
        for i in 0..self.tabs.len() {
            if self.tabs[i].dirty {
                self.select(i);
                if !self.confirm() {
                    return;
                }
            }
        }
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
    fn paint(&mut self) {
        let palette = Palette::for_theme(ThemeKind::from_name(&self.cfg.theme));
        let tabs = self.tab_entries();
        let t = &self.tabs[self.active];
        let (cursor_line, cursor_col) = t.edit.cursor();
        let path = t
            .path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| t.name());
        let st = PaintState {
            width_dip: self.width as f32 / self.scale(),
            height_dip: self.height as f32 / self.scale(),
            palette: &palette,
            view_mode: self.mode(),
            toc_visible: self.cfg.toc_visible,
            split_ratio: self.cfg.split_ratio,
            tabs: &tabs,
            tab_scroll_x: self.tabs_x,
            hover_pos: self.hover,
            version: CURRENT_VERSION,
            has_update_badge: false,
            doc: &t.doc,
            doc_rev: self.rev,
            toc_scroll_y: t.toc,
            preview_scroll_y: t.scroll,
            editor_first_line: t.edit.first(),
            editor_line_count: t.doc.line_count,
            editor_line_height_dip: t.edit.line_height() / self.scale(),
            status_path: &path,
            cursor_line,
            cursor_col,
            copied_feedback: false,
            toast: self.toast.as_ref().map(|(s, b)| (s.as_str(), *b)),
            lightbox: self.light.as_ref(),
            update_modal: None,
        };
        if let Err(e) =
            self.renderer
                .paint(self.hwnd, self.width, self.height, self.dpi as f32, &st)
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
    match msg {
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
                let _ = BeginPaint(hwnd, &mut ps);
                app.paint();
                let _ = EndPaint(hwnd, &ps);
            }
            WM_SIZE => app.resize(),
            WM_DPICHANGED => {
                app.dpi = wp.0 as u16 as u32;
                for t in &mut app.tabs {
                    t.edit.dpi(app.dpi);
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
            WM_COPYDATA => {
                for path in instance::receive(lp) {
                    app.open(path);
                }
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                app.focus();
                return Some(LRESULT(1));
            }
            CHANGED => {
                if let Some(i) = app.tabs.iter().position(|t| t.edit.hwnd.0 as isize == lp.0) {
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
        w!("MarkLite"),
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
    };
    for p in paths {
        app.open(p);
    }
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
    }
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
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
                if a.tab().edit.hwnd == msg.hwnd {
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
