//! Only the selected PDF owns a worker. No WinRT objects live on the UI thread.
mod bookmarks;
mod cache;
mod worker;
use crate::mermaid::FRect;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{PostMessageW, WM_APP},
};

pub const READY: u32 = WM_APP + 21;
pub(crate) const GAP: f32 = 16.;
pub const HEAD: f32 = 44.;
pub(crate) const BOOK_ROW: f32 = 31.;
pub(crate) const THUMB_ROW: f32 = 158.;
#[derive(Clone, Debug)]
pub struct Bookmark {
    pub title: String,
    pub page: u32,
    pub depth: usize,
}
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct Tile {
    pub page: u32,
    pub full_w: u32,
    pub full_h: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub thumb: bool,
}
#[derive(Debug)]
pub(crate) enum Event {
    Ready(Vec<(f32, f32)>),
    Error(String),
    Rendered(Tile, Result<Vec<u8>, String>),
    Outline(Vec<Bookmark>),
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum Zoom {
    #[default]
    Width,
    Page,
    Custom(f32),
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Prev,
    Next,
    GoTo,
    ZoomOut,
    ZoomIn,
    Actual,
    FitWidth,
    FitPage,
    Jump(u32),
    Fold(usize),
    Thumbs(bool),
    Pan,
    Scroll,
    SidebarScroll,
    Confirm,
    Cancel,
    Retry,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Position {
    pub page: u32,
    pub fraction: f32,
    pub zoom: Zoom,
    pub horizontal: f32,
}
struct Session {
    request: Sender<Vec<Tile>>,
    events: Receiver<Event>,
    last: RefCell<Vec<Tile>>,
}
#[derive(Default)]
pub struct View {
    session: Option<Session>,
    archive: cache::Shared,
    saved: Position,
    pub(crate) sizes: Vec<(f32, f32)>,
    pub(crate) tops: Vec<f32>,
    pub(crate) factors: Vec<f32>,
    pub(crate) outline: Vec<Bookmark>,
    pub(crate) rows: Vec<usize>,
    pub(crate) folded: HashSet<usize>,
    pub(crate) thumbs: bool,
    pub(crate) side: f32,
    pub(crate) y: f32,
    pub(crate) x: f32,
    width: f32,
    height: f32,
    zoom: Zoom,
    pub(crate) error: Option<String>,
    pub(crate) entry: Option<String>,
    pub(crate) selected: bool,
    pub(crate) incoming: RefCell<HashMap<Tile, Result<Vec<u8>, String>>>,
}
impl View {
    pub fn running(&self) -> bool {
        self.session.is_some()
    }
    pub fn scroll_values(&self, sidebar: bool) -> (f32, f32) {
        if sidebar {
            (self.side, self.max_side())
        } else {
            (self.y, self.max_scroll())
        }
    }
    pub fn new(saved: Position) -> Self {
        Self {
            zoom: saved.zoom,
            saved,
            ..Default::default()
        }
    }
    pub fn activate(&mut self, path: PathBuf, hwnd: HWND) {
        if self.session.is_some() {
            return;
        }
        self.error = None;
        self.entry = None;
        let (tx, rx) = mpsc::channel();
        let (out, events) = mpsc::sync_channel(3);
        let raw = hwnd.0 as usize;
        let sender = move |e: Event| {
            if out.send(e).is_err() {
                return false;
            }
            unsafe { PostMessageW(Some(HWND(raw as _)), READY, WPARAM(0), LPARAM(0)).is_ok() }
        };
        let outline = sender.clone();
        let file = path.clone();
        let archive = self.archive.clone();
        if thread::Builder::new()
            .name("pdf-pages".into())
            .spawn(move || worker::run(file, rx, sender, archive))
            .is_err()
        {
            self.error = Some("无法启动 PDF 阅读器".into());
            return;
        }
        self.session = Some(Session {
            request: tx,
            events,
            last: RefCell::new(Vec::new()),
        });
        let _ = thread::Builder::new()
            .name("pdf-outline".into())
            .spawn(move || outline(Event::Outline(bookmarks::read(&path))));
    }
    pub fn discard_cache(&mut self) {
        self.archive = Default::default();
    }
    pub fn deactivate(&mut self) {
        self.saved = self.position();
        self.session = None;
        self.incoming.get_mut().clear();
        self.sizes = vec![];
        self.tops = vec![];
        self.factors = vec![];
        self.rows = vec![];
        self.outline = vec![];
        self.entry = None;
    }
    pub fn poll(&mut self) -> bool {
        let Some(session) = self.session.as_ref() else {
            return false;
        };
        let events: Vec<_> = session.events.try_iter().take(6).collect();
        let changed = !events.is_empty();
        for event in events {
            match event {
                Event::Error(e) => self.error = Some(e),
                Event::Ready(sizes) => {
                    self.sizes = sizes;
                    self.rebuild(self.saved.clone());
                    self.reindex();
                    self.follow();
                }
                Event::Outline(nodes) => {
                    self.outline = nodes;
                    self.reindex();
                    self.follow();
                }
                Event::Rendered(tile, result) => {
                    if let Some(session) = &self.session {
                        session.last.borrow_mut().retain(|t| *t != tile);
                    }
                    self.incoming.get_mut().insert(tile, result);
                }
            }
        }
        changed
    }
    pub(crate) fn request(&self, tiles: Vec<Tile>) {
        if let Some(session) = &self.session {
            let mut last = session.last.borrow_mut();
            if *last != tiles {
                let _ = session.request.send(tiles.clone());
                *last = tiles;
            }
        }
    }
    pub fn zoom(&self) -> Zoom {
        self.zoom
    }
    pub fn page_number(&self) -> u32 {
        if self.tops.is_empty() {
            return 0;
        }
        self.tops
            .partition_point(|top| *top <= self.y + GAP + 1.)
            .max(1) as u32
    }
    pub fn page_count(&self) -> u32 {
        self.sizes.len() as u32
    }
    pub fn percent(&self) -> u32 {
        (self.factors.get(self.index()).copied().unwrap_or(1.) * 100.).round() as u32
    }
    fn index(&self) -> usize {
        self.page_number().saturating_sub(1) as usize
    }
    pub fn position(&self) -> Position {
        if self.tops.is_empty() {
            return self.saved.clone();
        }
        let i = self.index();
        Position {
            page: i as u32,
            fraction: ((self.y + GAP - self.tops[i]) / (self.sizes[i].1 * self.factors[i]))
                .clamp(0., 1.),
            zoom: self.zoom,
            horizontal: self.x / self.width.max(1.),
        }
    }
    pub fn resize(&mut self, w: f32, h: f32) {
        if (self.width, self.height) != (w, h) {
            let old = self.position();
            self.width = w.max(1.);
            self.height = h.max(1.);
            self.rebuild(old);
            self.follow();
        }
    }
    fn rebuild(&mut self, pos: Position) {
        if self.sizes.is_empty() {
            return;
        }
        self.tops.clear();
        self.factors.clear();
        let mut y = GAP;
        for &(w, h) in &self.sizes {
            let width = (self.width - 2. * GAP - 10.).max(10.) / w;
            let f = match self.zoom {
                Zoom::Width => width,
                Zoom::Page => width.min((self.height - 2. * GAP).max(10.) / h),
                Zoom::Custom(v) => v.clamp(0.15, 6.),
            }
            .clamp(0.0001, 32.);
            self.factors.push(f);
            self.tops.push(y);
            y += h * f + GAP;
        }
        let i = (pos.page as usize).min(self.sizes.len() - 1);
        self.y = (self.tops[i] - GAP
            + pos.fraction.clamp(0., 1.) * self.sizes[i].1 * self.factors[i])
            .clamp(0., self.max_scroll());
        self.x = (pos.horizontal * self.width).clamp(-self.max_x(), self.max_x());
    }
    pub(crate) fn max_scroll(&self) -> f32 {
        self.tops.last().map_or(0., |y| {
            let i = self.tops.len() - 1;
            // Allow the last page to become current even when zoomed far out.
            (*y + self.sizes[i].1 * self.factors[i] + GAP - self.height)
                .max(*y - GAP)
                .max(0.)
        })
    }
    fn max_x(&self) -> f32 {
        let i = self.index();
        self.sizes.get(i).map_or(0., |s| {
            ((s.0 * self.factors[i] - self.width + 2. * GAP) * 0.5).max(0.)
        })
    }
    pub fn scroll(&mut self, dy: f32, dx: f32) {
        let prev = self.page_number();
        self.y = (self.y + dy).clamp(0., self.max_scroll());
        self.x = (self.x + dx).clamp(-self.max_x(), self.max_x());
        if prev != self.page_number() {
            self.follow();
        }
    }
    pub fn scroll_to(&mut self, ratio: f32, sidebar: bool) {
        if sidebar {
            self.side = self.max_side() * ratio.clamp(0., 1.);
        } else {
            self.scroll(self.max_scroll() * ratio - self.y, 0.);
        }
    }
    pub fn zoom_by(&mut self, k: f32, x: f32, y: f32) {
        if self.sizes.is_empty() {
            return;
        }
        let i = self
            .tops
            .partition_point(|t| *t <= self.y + y)
            .saturating_sub(1);
        let before = self.factors[i];
        let after = (before * k).clamp(0.15, 6.);
        let center = x - self.width * 0.5;
        let old = (self.y + y - self.tops[i], self.x + center);
        self.zoom = Zoom::Custom(after);
        self.rebuild(self.position());
        self.y = (self.tops[i] + old.0 * after / before - y).clamp(0., self.max_scroll());
        self.x = (old.1 * after / before - center).clamp(-self.max_x(), self.max_x());
        self.follow();
    }
    pub fn jump(&mut self, page: u32) {
        if let Some(top) = self.tops.get(page as usize) {
            self.y = (*top - GAP).clamp(0., self.max_scroll());
            self.x = 0.;
            self.follow();
        }
    }
    pub(crate) fn is_thumbs(&self) -> bool {
        self.thumbs || self.outline.is_empty()
    }
    pub(crate) fn sidebar_len(&self) -> usize {
        if self.is_thumbs() {
            self.sizes.len()
        } else {
            self.rows.len()
        }
    }
    pub(crate) fn row_h(&self) -> f32 {
        if self.is_thumbs() {
            THUMB_ROW
        } else {
            BOOK_ROW
        }
    }
    pub(crate) fn max_side(&self) -> f32 {
        (self.sidebar_len() as f32 * self.row_h() + HEAD + 8. - self.height).max(0.)
    }
    pub fn scroll_side(&mut self, dy: f32) {
        self.side = (self.side + dy).clamp(0., self.max_side());
    }
    pub(crate) fn active_row(&self) -> usize {
        if self.is_thumbs() {
            return self.index();
        }
        let page = self.index() as u32;
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, idx)| self.outline[**idx].page <= page)
            .max_by_key(|(_, idx)| self.outline[**idx].page)
            .map_or(0, |(row, _)| row)
    }
    fn follow(&mut self) {
        let h = self.row_h();
        let y = self.active_row() as f32 * h;
        self.side = self
            .side
            .min(y)
            .max(y + h + HEAD + 8. - self.height)
            .clamp(0., self.max_side());
    }
    fn reindex(&mut self) {
        if self.sizes.is_empty() {
            return;
        }
        let count = self.page_count();
        self.outline.retain(|b| b.page < count);
        self.rows.clear();
        let mut hidden = None;
        for (i, b) in self.outline.iter().enumerate() {
            if hidden.is_some_and(|level| b.depth > level) {
                continue;
            }
            hidden = self.folded.contains(&i).then_some(b.depth);
            self.rows.push(i);
        }
        self.scroll_side(0.);
    }
    pub fn entering(&self) -> bool {
        self.entry.is_some()
    }
    pub fn digit(&mut self, key: usize) {
        if let Some(s) = &mut self.entry {
            if self.selected && matches!(key,8|46|48..=57|96..=105) {
                s.clear();
                self.selected = false;
            }
            match key {
                8 => {
                    s.pop();
                }
                46 => s.clear(),
                48..=57 if s.len() < 7 => s.push(key as u8 as char),
                96..=105 if s.len() < 7 => s.push((key - 48) as u8 as char),
                _ => {}
            }
        }
    }
    pub fn action(&mut self, action: Action) {
        use Action::*;
        if self.sizes.is_empty() {
            return;
        }
        match action {
            Prev => self.jump(self.page_number().saturating_sub(2)),
            Next => self.jump(self.page_number()),
            Jump(n) => self.jump(n),
            GoTo => {
                let number = self.page_number();
                self.entry.get_or_insert_with(|| number.to_string());
                self.selected = true;
            }
            Cancel => self.entry = None,
            Confirm => {
                if let Some(n) = self
                    .entry
                    .as_ref()
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|n| *n > 0 && *n <= self.page_count())
                {
                    self.entry = None;
                    if n != self.page_number() {
                        self.jump(n - 1);
                    }
                } else {
                    self.selected = true;
                }
            }
            ZoomIn | ZoomOut => self.zoom_by(
                if action == ZoomIn { 1.2 } else { 1. / 1.2 },
                self.width * 0.5,
                self.height * 0.5,
            ),
            FitWidth | FitPage | Actual => {
                let mut p = self.position();
                p.horizontal = 0.;
                if action == FitPage {
                    p.fraction = 0.;
                }
                self.zoom = match action {
                    FitWidth => Zoom::Width,
                    FitPage => Zoom::Page,
                    _ => Zoom::Custom(1.),
                };
                self.rebuild(p);
                self.follow();
            }
            Fold(i) => {
                if !self.folded.remove(&i) {
                    self.folded.insert(i);
                }
                self.reindex();
            }
            Thumbs(b) => {
                self.thumbs = b;
                self.side = 0.;
                self.follow();
            }
            _ => {}
        }
    }
    pub(crate) fn page_rect(&self, i: usize, pane: FRect) -> FRect {
        let (w, h) = self.sizes[i];
        let w = w * self.factors[i];
        let h = h * self.factors[i];
        FRect {
            x: pane.x + (pane.w - w) / 2. - self.x,
            y: pane.y + self.tops[i] - self.y,
            w,
            h,
        }
    }
}
impl Tile {
    pub(crate) fn preview(page: u32, size: (f32, f32)) -> Self {
        Self::overview(page, size, 480., 624.)
    }
    pub(crate) fn thumb(page: u32, size: (f32, f32)) -> Self {
        Self::overview(page, size, 216., 264.)
    }
    fn overview(page: u32, size: (f32, f32), width: f32, height: f32) -> Self {
        let k = (width / size.0).min(height / size.1);
        let w = (size.0 * k).round().max(1.) as u32;
        let h = (size.1 * k).round().max(1.) as u32;
        Self {
            page,
            x: 0,
            y: 0,
            w,
            h,
            full_w: w,
            full_h: h,
            thumb: true,
        }
    }
    pub(crate) fn visible(page: u32, r: FRect, pane: FRect, scale: f32) -> Vec<(Self, FRect)> {
        let k = scale.min(32768. / r.w.max(r.h));
        let full_w = (r.w * k).round().max(1.) as u32;
        let full_h = (r.h * k).round().max(1.) as u32;
        let sx = full_w as f32 / r.w;
        let sy = full_h as f32 / r.h;
        let mut tiles = vec![];
        const STEP: u32 = 768;
        let x0 = ((pane.x - r.x) * sx).max(0.) as u32 / STEP * STEP;
        let y0 = ((pane.y - r.y) * sy).max(0.) as u32 / STEP * STEP;
        let x1 = (((pane.x + pane.w - r.x) * sx).ceil() as u32).min(full_w);
        let y1 = (((pane.y + pane.h - r.y) * sy).ceil() as u32).min(full_h);
        for y in (y0..y1).step_by(STEP as usize) {
            for x in (x0..x1).step_by(STEP as usize) {
                let w = (full_w - x).min(STEP);
                let h = (full_h - y).min(STEP);
                tiles.push((
                    Self {
                        page,
                        full_w,
                        full_h,
                        x,
                        y,
                        w,
                        h,
                        thumb: false,
                    },
                    FRect {
                        x: r.x + x as f32 / sx,
                        y: r.y + y as f32 / sy,
                        w: w as f32 / sx,
                        h: h as f32 / sy,
                    },
                ));
            }
        }
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> View {
        let mut v = View::default();
        v.sizes = vec![(800., 1100.), (1100., 800.), (800., 1100.), (800., 1100.)];
        v.resize(950., 680.);
        v
    }
    #[test]
    fn progress_survives_reflow_and_folding() {
        let mut v = sample();
        v.jump(1);
        v.scroll(190., 0.);
        let pos = v.position();
        assert_eq!(v.page_number(), 2);
        v.resize(720., 590.);
        assert_eq!(v.page_number(), 2);
        assert!((pos.fraction - v.position().fraction).abs() < 0.001);
        v.outline = vec![(0, 0), (0, 1), (1, 2), (2, 0)]
            .into_iter()
            .map(|(page, depth)| Bookmark {
                page,
                depth,
                title: String::new(),
            })
            .collect();
        v.reindex();
        assert_eq!(v.active_row(), 2);
        v.action(Action::Fold(0));
        assert_eq!(v.rows, vec![0, 3]);
        assert_eq!(v.active_row(), 0);
        v.action(Action::GoTo);
        v.digit(52);
        v.action(Action::Confirm);
        assert_eq!(v.page_number(), 4);
        assert!(!v.entering());
    }
    #[test]
    fn zoom_anchors_cursor_and_limits_work_to_viewport() {
        let mut v = sample();
        v.zoom_by(3., 380., 300.);
        let pane = FRect {
            x: 224.,
            y: 78.,
            w: 950.,
            h: 680.,
        };
        let page = v.page_rect(0, pane);
        let parts = Tile::visible(0, page, pane, 2.);
        assert!(!parts.is_empty() && parts.len() <= 12);
        for (t, _) in parts {
            assert!(t.w <= 768 && t.h <= 768 && t.x + t.w <= t.full_w && t.y + t.h <= t.full_h);
        }
        v.action(Action::FitPage);
        assert!(v.page_rect(0, pane).h <= pane.h);
    }
    #[test]
    fn page_field_replaces_selection_validates_and_cancels() {
        let mut v = sample();
        v.scroll(80., 0.);
        v.action(Action::GoTo);
        assert!(v.selected);
        v.action(Action::Confirm);
        assert_eq!(v.y, 80.);
        v.action(Action::GoTo);
        v.digit(57);
        v.action(Action::Confirm);
        assert!(v.entering() && v.selected);
        assert_eq!(v.page_number(), 1);
        v.digit(98);
        v.action(Action::Confirm);
        assert_eq!(v.page_number(), 2);
        assert!(!v.entering());
        v.action(Action::GoTo);
        v.digit(49);
        v.action(Action::Cancel);
        assert_eq!(v.page_number(), 2);
    }
    #[test]
    fn no_page_navigation_while_loading() {
        let mut v = View::default();
        for act in [
            Action::Prev,
            Action::Next,
            Action::FitPage,
            Action::Jump(99),
            Action::GoTo,
        ] {
            v.action(act);
        }
        assert_eq!(v.page_number(), 0);
        assert!(!v.entering());
    }
}
