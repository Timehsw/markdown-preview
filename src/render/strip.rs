//! Shared title strip, drawn in device-independent units. The mark uses the
//! same artwork as the executable. Action icons are resolution-independent.
use super::*;
use crate::pdf::{Action, Zoom};
use windows::Win32::Graphics::Direct2D::{
    Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D_SIZE_U},
    D2D1_BITMAP_PROPERTIES,
};
use windows::Win32::UI::WindowsAndMessaging::IsZoomed;

fn rect(x: f32, y: f32, w: f32, h: f32) -> FRect {
    FRect { x, y, w, h }
}

#[derive(Clone, Copy)]
enum Icon {
    New,
    Open,
    Down,
    Save,
    SaveAs,
    Export,
    Sidebar,
    Min,
    Max,
    Restore,
    Close,
    Refresh,
    File,
    Prev,
    Next,
    Plus,
}

// Markdown keeps its original hit targets. In reader mode, share the first
// three actions and the last theme picker, and replace the controls between.
struct ReadingStrip {
    toc: FRect,
    page: FRect,
    zoom: FRect,
    fit: FRect,
    step: f32,
    adjust: f32,
}

impl ReadingStrip {
    fn new(right: f32) -> Self {
        let narrow = right + 3. * CAPTION_W < 900.;
        let (toc_w, step, page_w, adjust, percent_w, fit_w, gap) = if narrow {
            (30., 22., 72., 22., 46., 84., 8.)
        } else {
            (62., 26., 82., 28., 54., 92., 10.)
        };
        let fit = rect(right - 128. - fit_w, 8., fit_w, 28.);
        let zoom_w = adjust * 2. + percent_w;
        let zoom = rect(fit.x - gap - zoom_w, 8., zoom_w, 28.);
        let nav_w = step * 2. + page_w;
        let page = rect(zoom.x - gap - nav_w, 8., nav_w, 28.);
        let toc = rect(
            page.x - toc_w - if narrow { 6. } else { 8. },
            8.,
            toc_w,
            28.,
        );
        Self {
            toc,
            page,
            zoom,
            fit,
            step,
            adjust,
        }
    }
}

// A premultiplied bitmap is required by the Direct2D software target.
const fn brand_pixels() -> [u8; 4096] {
    let src = include_bytes!("../../assets/icon_32.rgba");
    let mut dst = [0u8; 4096];
    let mut i = 0;
    while i < dst.len() {
        let a = src[i + 3] as u16;
        dst[i] = ((src[i + 2] as u16 * a + 127) / 255) as u8;
        dst[i + 1] = ((src[i + 1] as u16 * a + 127) / 255) as u8;
        dst[i + 2] = ((src[i] as u16 * a + 127) / 255) as u8;
        dst[i + 3] = a as u8;
        i += 4;
    }
    dst
}

// Title-bar dimensions are in client-area DIPs, not outer window pixels.
struct FileStrip {
    compact: bool,
    tight: bool,
    divider: f32,
    toc: FRect,
}

impl FileStrip {
    fn new(width: f32) -> Self {
        let compact = width < 1000.;
        let toc_width = if width < 880. { 30. } else { 62. };
        let right = width - 3. * CAPTION_W;
        Self {
            compact,
            tight: width < 940.,
            divider: if compact { 46. } else { 111. },
            toc: rect(right - 260. - toc_width, 8., toc_width, 28.),
        }
    }

    fn actions(&self) -> impl Iterator<Item = (Icon, &'static str, UiHit, FRect)> + '_ {
        let mut x = self.divider + 9.;
        [
            (Icon::New, "新建", 62., 39., UiHit::BtnNew),
            (Icon::Open, "打开", 61., 37., UiHit::BtnOpen),
            (Icon::Down, "", 21., 19., UiHit::BtnRecent),
            (Icon::Save, "保存", 62., 40., UiHit::BtnSave),
            (Icon::SaveAs, "另存为", 76., 51., UiHit::BtnSaveAs),
            (Icon::Export, "导出", 78., 73., UiHit::BtnExport),
        ]
        .into_iter()
        .map(move |(kind, label, len, narrow, hit)| {
            let w = if self.tight { narrow } else { len };
            let r = rect(x, 7., w, 30.);
            x += w + match hit {
                UiHit::BtnRecent => 9.,
                UiHit::BtnOpen => 0.,
                _ => 2.,
            };
            (kind, label, hit, r)
        })
    }
}

unsafe fn icon(
    rt: &ID2D1DCRenderTarget,
    b: &ID2D1SolidColorBrush,
    kind: Icon,
    x: f32,
    y: f32,
    c: D2D1_COLOR_F,
) {
    let line =
        |a: f32, d: f32, u: f32, v: f32| draw_line(rt, b, x + a, y + d, x + u, y + v, 1.25, c);
    let box_at = |a, d, w, h| stroke_round_rect(rt, b, rect(x + a, y + d, w, h), 1.4, 1.25, c);
    let path = |points: &[(f32, f32)]| {
        for pair in points.windows(2) {
            line(pair[0].0, pair[0].1, pair[1].0, pair[1].1);
        }
    };
    match kind {
        Icon::Prev => path(&[(10., 3.), (5., 8.), (10., 13.)]),
        Icon::Next => path(&[(6., 3.), (11., 8.), (6., 13.)]),
        Icon::Plus => {
            line(3., 8., 13., 8.);
            line(8., 3., 8., 13.);
        }
        Icon::New | Icon::File => {
            path(&[
                (13., 6.),
                (9., 2.),
                (2.5, 2.),
                (2.5, 14.5),
                (13., 14.5),
                (13., 6.),
                (9., 6.),
                (9., 2.),
            ]);
            if matches!(kind, Icon::New) {
                line(5., 10., 10., 10.);
                line(7.5, 7.5, 7.5, 12.5);
            } else {
                line(5., 9., 10., 9.);
                line(5., 11.5, 9., 11.5);
            }
        }
        Icon::Open => {
            path(&[
                (1., 13.5),
                (1., 3.),
                (6., 3.),
                (8., 5.),
                (13.5, 5.),
                (13.5, 7.5),
            ]);
            path(&[(1., 13.5), (3.5, 7.5), (15.5, 7.5), (13., 13.5), (1., 13.5)]);
        }
        Icon::Down => path(&[(4.5, 6.5), (8., 10.), (11.5, 6.5)]),
        Icon::Export => {
            line(8., 1., 8., 10.);
            path(&[(4., 6.5), (8., 10.5), (12., 6.5)]);
            path(&[(1.5, 10.), (1.5, 14.), (14.5, 14.), (14.5, 10.)]);
        }
        Icon::Save | Icon::SaveAs => {
            path(&[
                (14., if matches!(kind, Icon::Save) { 14. } else { 7. }),
                (14., 5.),
                (11., 2.),
                (2., 2.),
                (2., 14.),
                (if matches!(kind, Icon::Save) { 14. } else { 7. }, 14.),
            ]);
            path(&[(5., 2.), (5., 6.), (10., 6.), (10., 2.)]);
            if matches!(kind, Icon::Save) {
                path(&[(5., 14.), (5., 9.), (11., 9.), (11., 14.)]);
            } else {
                path(&[
                    (8., 15.),
                    (9., 12.),
                    (13.5, 7.5),
                    (15.5, 9.5),
                    (11., 14.),
                    (8., 15.),
                ]);
            }
        }
        Icon::Sidebar => {
            box_at(1.5, 2.5, 13., 11.);
            line(6., 3., 6., 13.);
        }
        Icon::Min => line(3., 8., 13., 8.),
        Icon::Max => box_at(3., 3., 10., 10.),
        Icon::Restore => {
            box_at(3., 5., 8., 8.);
            path(&[(5., 5.), (5., 3.), (13., 3.), (13., 11.), (11., 11.)]);
        }
        Icon::Close => {
            line(3., 3., 13., 13.);
            line(3., 13., 13., 3.);
        }
        Icon::Refresh => {
            path(&[
                (2., 7.),
                (3., 4.),
                (6., 2.5),
                (9., 2.5),
                (12., 4.),
                (14., 7.),
            ]);
            path(&[(14., 3.), (14., 7.), (10., 7.)]);
            path(&[
                (14., 9.),
                (13., 12.),
                (10., 13.5),
                (7., 13.5),
                (4., 12.),
                (2., 9.),
            ]);
            path(&[(2., 13.), (2., 9.), (6., 9.)]);
        }
    }
}

impl NativeRenderer {
    pub(super) unsafe fn draw_brand(&mut self, rt: &ID2D1DCRenderTarget, r: FRect) {
        // Reserved non-path key; suspend() drops this bitmap with its device.
        const KEY: &str = "\0duoleaf:brand";
        if !self.images.contains_key(KEY) {
            static PIXELS: [u8; 4096] = brand_pixels();
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.,
                dpiY: 96.,
            };
            if let Ok(bitmap) = rt.CreateBitmap(
                D2D_SIZE_U {
                    width: 32,
                    height: 32,
                },
                Some(PIXELS.as_ptr().cast()),
                128,
                &props,
            ) {
                self.images.insert(
                    KEY.into(),
                    CachedImage::Loaded {
                        bitmap,
                        w: 32.,
                        h: 32.,
                    },
                );
            }
        }
        if let Some(CachedImage::Loaded { bitmap, .. }) = self.images.get(KEY) {
            rt.DrawBitmap(
                bitmap,
                Some(&r.to_d2d()),
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    unsafe fn draw_reading_controls(
        &mut self,
        rt: &ID2D1DCRenderTarget,
        b: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        layout: &ReadingStrip,
        pdf: &crate::pdf::View,
    ) {
        let p = st.palette;
        let hover = |r: FRect| st.hover_pos.is_some_and(|(x, y)| r.contains(x, y));
        let number = pdf.page_number();
        let count = pdf.page_count();
        let ready = count != 0;
        let page = if !ready {
            "— / —".into()
        } else if count > 99999 {
            number.to_string()
        } else if count > 9999 {
            format!("{number}/{count}")
        } else {
            format!("{number} / {count}")
        };
        let zoom = if ready {
            format!("{}%", pdf.percent())
        } else {
            "—".into()
        };
        for (group, button_w, label, action, buttons) in [
            (
                layout.page,
                layout.step,
                page,
                Action::GoTo,
                [
                    (Icon::Prev, Action::Prev, number > 1),
                    (Icon::Next, Action::Next, number < count),
                ],
            ),
            (
                layout.zoom,
                layout.adjust,
                zoom,
                Action::Actual,
                [
                    (Icon::Min, Action::ZoomOut, ready),
                    (Icon::Plus, Action::ZoomIn, ready),
                ],
            ),
        ] {
            fill_round_rect(rt, b, group, 7., p.seg_track_bg);
            let field = rect(group.x + button_w, 10., group.w - button_w * 2., 24.);
            fill_round_rect(
                rt,
                b,
                field,
                5.,
                if ready && hover(field) {
                    p.accent_soft
                } else {
                    p.seg_active_bg
                },
            );
            let font = if label.chars().count() > 9 {
                &self.fmt_ui_small
            } else {
                &self.fmt_ui
            };
            if let Some(text) = pdf.entry.as_deref().filter(|_| action == Action::GoTo) {
                let valid =
                    text.is_empty() || text.parse::<u32>().is_ok_and(|n| n > 0 && n <= count);
                let ink = if valid { p.accent } else { rgb(0xC33732) };
                fill_round_rect(rt, b, field, 5., p.seg_active_bg);
                stroke_round_rect(rt, b, field, 5., 1.25, ink);
                let suffix = format!(" / {count}");
                let tw = measure_single_line_width(&self.dwrite, &self.fmt_ui, text).max(3.);
                let sw = measure_single_line_width(&self.dwrite, &self.fmt_ui_small, &suffix);
                let show_total = tw + sw + 15. <= field.w;
                let left = field.x + (field.w - tw - if show_total { sw + 4. } else { 0. }) / 2.;
                if pdf.selected {
                    fill_round_rect(
                        rt,
                        b,
                        rect(left - 2., field.y + 3., tw + 4., 18.),
                        2.,
                        p.accent_soft,
                    );
                } else {
                    draw_line(
                        rt,
                        b,
                        left + tw + 1.,
                        field.y + 5.,
                        left + tw + 1.,
                        field.y + 19.,
                        1.,
                        ink,
                    );
                }
                draw_centered_text(
                    rt,
                    b,
                    &self.fmt_ui,
                    text,
                    rect(left - 1., field.y, tw + 2., field.h),
                    ink,
                );
                if show_total {
                    draw_centered_text(
                        rt,
                        b,
                        &self.fmt_ui_small,
                        &suffix,
                        rect(left + tw + 3., field.y, sw + 3., field.h),
                        p.ui_muted,
                    );
                }
            } else {
                draw_centered_text(
                    rt,
                    b,
                    font,
                    &label,
                    field,
                    if ready && hover(field) {
                        p.accent
                    } else {
                        p.ui_text
                    },
                );
            }
            if ready {
                self.ui_hits.push(HitZone {
                    rect: field,
                    hit: UiHit::Pdf(action),
                });
            }
            for (idx, (glyph, action, enabled)) in buttons.into_iter().enumerate() {
                let x = if idx == 0 {
                    group.x
                } else {
                    group.x + group.w - button_w
                };
                let r = rect(x, 8., button_w, 28.);
                let hot = enabled && hover(r);
                if hot {
                    fill_round_rect(
                        rt,
                        b,
                        rect(x + 2., 10., button_w - 4., 24.),
                        5.,
                        p.seg_active_bg,
                    );
                }
                let mut color = if hot { p.accent } else { p.ui_text };
                if !enabled {
                    color.a = 0.28;
                }
                icon(rt, b, glyph, x + (button_w - 16.) / 2., 14., color);
                if enabled {
                    self.ui_hits.push(HitZone {
                        rect: r,
                        hit: UiHit::Pdf(action),
                    });
                }
            }
        }
        fill_round_rect(rt, b, layout.fit, 7., p.seg_track_bg);
        let w = (layout.fit.w - 4.) / 2.;
        for (i, (label, action, zoom)) in [
            ("适宽", Action::FitWidth, Zoom::Width),
            ("整页", Action::FitPage, Zoom::Page),
        ]
        .into_iter()
        .enumerate()
        {
            let r = rect(layout.fit.x + 2. + i as f32 * w, 10., w, 24.);
            let active = pdf.zoom() == zoom;
            if active || hover(r) {
                fill_round_rect(rt, b, r, 5., p.seg_active_bg);
            }
            draw_centered_text(
                rt,
                b,
                if active {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                },
                label,
                r,
                if active { p.accent } else { p.ui_muted },
            );
            if ready {
                self.ui_hits.push(HitZone {
                    rect: r,
                    hit: UiHit::Pdf(action),
                });
            }
        }
    }

    pub(super) unsafe fn draw_toolbar(
        &mut self,
        rt: &ID2D1DCRenderTarget,
        b: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
    ) {
        let p = st.palette;
        let width = st.width_dip;
        let hover = |r: FRect| st.hover_pos.is_some_and(|(x, y)| r.contains(x, y));
        fill_rect(rt, b, rect(0., 0., width, TOOLBAR_H), p.toolbar_bg);
        let strip = FileStrip::new(width);
        self.draw_brand(rt, rect(12., 10., 24., 24.));
        if !strip.compact {
            draw_centered_text(
                rt,
                b,
                &self.fmt_ui_bold,
                "DuoLeaf",
                rect(41., 0., 59., 44.),
                p.ui_text,
            );
        }
        draw_line(
            rt,
            b,
            strip.divider,
            13.,
            strip.divider,
            31.,
            1.,
            p.chrome_border,
        );
        // Keep all labels and a draggable gap even at 820 DIP outer width.
        let pdf = st.pdf.is_some();
        for (kind, label, hit, r) in strip.actions().take(if pdf { 3 } else { 6 }) {
            let (x, w) = (r.x, r.w);
            let hot = hover(r);
            let dirty =
                matches!(hit, UiHit::BtnSave) && st.tabs.iter().any(|t| t.active && t.dirty);
            if hot || dirty {
                fill_round_rect(rt, b, r, 6., if hot { p.btn_hover } else { p.accent_soft });
            }
            let color = if hot || dirty { p.accent } else { p.ui_text };
            let text = if label.is_empty() {
                icon(rt, b, kind, x + (w - 16.) / 2., 14., color);
                r
            } else if matches!(kind, Icon::Export) {
                let ix = x + if strip.tight { 5. } else { 8. };
                icon(rt, b, kind, ix, 14., color);
                icon(rt, b, Icon::Down, x + w - 20., 14., color);
                rect(ix + 20., 7., 28., 30.)
            } else if strip.tight {
                r
            } else {
                icon(rt, b, kind, x + 8., 14., color);
                rect(x + 28., 7., w - 32., 30.)
            };
            draw_centered_text(rt, b, &self.fmt_ui, label, text, color);
            if matches!(hit, UiHit::BtnRecent) {
                draw_line(rt, b, x + w + 4., 15., x + w + 4., 29., 1., p.chrome_border);
            }
            self.ui_hits.push(HitZone { rect: r, hit });
        }
        // Leave a draggable gap between file actions and the reading controls.
        let right = width - 3. * CAPTION_W;
        let reader = st.pdf.map(|_| ReadingStrip::new(right));
        let toc = reader.as_ref().map_or(strip.toc, |layout| layout.toc);
        let mut cx = toc.x;
        let fg = if st.toc_visible { p.accent } else { p.ui_muted };
        if hover(toc) {
            fill_round_rect(rt, b, toc, 6., p.btn_hover);
        }
        icon(rt, b, Icon::Sidebar, cx + 7., 14., fg);
        if toc.w > 30. {
            draw_centered_text(
                rt,
                b,
                &self.fmt_ui,
                "目录",
                rect(cx + 26., 8., 31., 28.),
                fg,
            );
        }
        self.ui_hits.push(HitZone {
            rect: toc,
            hit: UiHit::BtnToc,
        });
        cx += toc.w + 4.;
        if let (Some(layout), Some(view)) = (&reader, st.pdf) {
            self.draw_reading_controls(rt, b, st, layout, view);
            cx = layout.fit.x + layout.fit.w;
        }
        for (i, (label, active, hit, w)) in [
            (
                "同屏",
                st.view_mode == ViewMode::Split,
                UiHit::ViewMode(ViewMode::Split),
                42.,
            ),
            (
                "预览",
                st.view_mode == ViewMode::Preview,
                UiHit::ViewMode(ViewMode::Preview),
                42.,
            ),
            (
                "编辑",
                st.view_mode == ViewMode::Edit,
                UiHit::ViewMode(ViewMode::Edit),
                42.,
            ),
            (
                "GitHub",
                p.kind == ThemeKind::GitHub,
                UiHit::Theme(ThemeKind::GitHub),
                59.,
            ),
            (
                "纸质",
                p.kind == ThemeKind::Paper,
                UiHit::Theme(ThemeKind::Paper),
                43.,
            ),
        ]
        .into_iter()
        .enumerate()
        .skip(if pdf { 3 } else { 0 })
        {
            if i == 0 || i == 3 {
                if i == 3 {
                    cx += 10.;
                }
                fill_round_rect(
                    rt,
                    b,
                    rect(cx, 8., if i == 0 { 130. } else { 106. }, 28.),
                    7.,
                    p.seg_track_bg,
                );
                cx += 2.;
            }
            let r = rect(cx, 10., w, 24.);
            if active || hover(r) {
                fill_round_rect(rt, b, r, 5., p.seg_active_bg);
            }
            draw_centered_text(
                rt,
                b,
                if active {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                },
                label,
                r,
                if active { p.accent } else { p.ui_muted },
            );
            self.ui_hits.push(HitZone { rect: r, hit });
            cx += w;
        }
        draw_line(rt, b, right, 13., right, 31., 1., p.chrome_border);
        let max = if IsZoomed(self.notify_hwnd).as_bool() {
            Icon::Restore
        } else {
            Icon::Max
        };
        for (i, (kind, hit)) in [
            (Icon::Min, UiHit::Minimize),
            (max, UiHit::Maximize),
            (Icon::Close, UiHit::CloseWindow),
        ]
        .into_iter()
        .enumerate()
        {
            let r = rect(right + i as f32 * CAPTION_W, 0., CAPTION_W, TOOLBAR_H);
            let hot = hover(r);
            if hot {
                fill_rect(rt, b, r, if i == 2 { rgb(0xC42B1C) } else { p.btn_hover });
            }
            icon(
                rt,
                b,
                kind,
                r.x + (CAPTION_W - 16.) / 2.,
                14.,
                if i == 2 && hot {
                    rgb(0xffffff)
                } else {
                    p.ui_text
                },
            );
            self.ui_hits.push(HitZone { rect: r, hit });
        }
        let update = rect(width - 130., TOOLBAR_H + 4., 122., 26.);
        if hover(update) {
            fill_round_rect(rt, b, update, 5., p.tab_hover_bg);
        }
        let fg = if hover(update) { p.accent } else { p.ui_muted };
        icon(rt, b, Icon::Refresh, update.x + 6., update.y + 5., fg);
        draw_centered_text(
            rt,
            b,
            &self.fmt_ui_small,
            &format!("检查更新  v{}", st.version),
            rect(update.x + 23., update.y, 95., 26.),
            fg,
        );
        self.ui_hits.push(HitZone {
            rect: update,
            hit: UiHit::BtnUpdate,
        });
    }
    pub(super) unsafe fn tab_icon(
        rt: &ID2D1DCRenderTarget,
        b: &ID2D1SolidColorBrush,
        x: f32,
        y: f32,
        color: D2D1_COLOR_F,
    ) {
        icon(rt, b, Icon::File, x, y, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_keeps_page_and_zoom_fields_clear_of_window_controls() {
        for width in 800..=1500 {
            let strip = FileStrip::new(width as f32);
            let open = strip.actions().nth(2).unwrap().3;
            let right = width as f32 - 3. * CAPTION_W;
            let reader = ReadingStrip::new(right);
            assert!(reader.toc.x - open.x - open.w >= 40., "width={width}");
            assert!(reader.page.w - reader.step * 2. >= 72.);
            assert!(reader.zoom.w - reader.adjust * 2. >= 46.);
            assert!(reader.fit.x + reader.fit.w + 10. + 106. <= right - 12.);
        }
    }

    #[test]
    fn export_keeps_a_drag_target_at_every_breakpoint() {
        for width in 800..=1280 {
            let strip = FileStrip::new(width as f32);
            let actions: Vec<_> = strip.actions().collect();
            assert!(actions
                .windows(2)
                .all(|pair| pair[0].3.x + pair[0].3.w <= pair[1].3.x));
            let (_, _, hit, rect) = actions.last().unwrap();
            assert!(matches!(hit, UiHit::BtnExport));
            assert!(strip.toc.x - rect.x - rect.w >= 40., "width={width}");
        }
    }
}
