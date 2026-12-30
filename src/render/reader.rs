//! Draw just the current viewport. Cache keys include the exact source rectangle;
//! changing DPI or zoom cannot reuse a tile from an incompatible scale.
use super::*;
use crate::pdf::{Action, Tile, View, HEAD, THUMB_ROW};
use std::collections::HashSet;
fn rect(x: f32, y: f32, w: f32, h: f32) -> FRect {
    FRect { x, y, w, h }
}
impl NativeRenderer {
    fn pdf_hit(&mut self, rect: FRect, action: Action) {
        self.ui_hits.push(HitZone {
            rect,
            hit: UiHit::Pdf(action),
        });
    }
    unsafe fn draw_pdf_tile(&self, rt: &ID2D1DCRenderTarget, key: Tile, r: FRect) {
        if let Some(Some(bmp)) = self.pdf_tiles.get(&key) {
            rt.DrawBitmap(
                bmp,
                Some(&r.to_d2d()),
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }
    pub(super) unsafe fn draw_pdf(
        &mut self,
        rt: &ID2D1DCRenderTarget,
        b: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        panes: &PaneGeometry,
        v: &View,
        dpi: f32,
    ) {
        let Some(pane) = panes.preview_rect else {
            return;
        };
        let p = st.palette;
        fill_rect(
            rt,
            b,
            pane,
            if p.is_paper_sheet {
                p.preview_surround_bg
            } else {
                rgb(0xE8EDF3)
            },
        );
        if v.sizes.is_empty() {
            if let Some(side) = panes.toc_rect {
                fill_rect(rt, b, side, p.toc_bg);
            }
            let center = pane.x + pane.w / 2.;
            let mid = pane.y + pane.h / 2.;
            let (headline, detail) = match &v.error {
                Some(e) => ("无法预览这份 PDF", e.as_str()),
                None => ("正在打开 PDF…", "正在读取页面信息"),
            };
            draw_centered_text(
                rt,
                b,
                &self.fmt_ui_bold,
                headline,
                rect(pane.x, mid - 54., pane.w, 26.),
                p.ui_text,
            );
            draw_centered_text(
                rt,
                b,
                &self.fmt_ui,
                detail,
                rect(pane.x + 24., mid - 26., pane.w - 48., 50.),
                p.ui_muted,
            );
            if v.error.is_some() {
                let r = rect(center - 42., mid + 36., 84., 32.);
                fill_round_rect(rt, b, r, 6., p.accent);
                draw_centered_text(rt, b, &self.fmt_ui_bold, "重新加载", r, rgb(0xffffff));
                self.pdf_hit(r, Action::Retry);
            }
            return;
        }
        let mut pages = vec![];
        let mut requested = vec![];
        let mut previews = vec![];
        let first = v.tops.partition_point(|&y| y <= v.y).saturating_sub(1);
        for i in first..v.sizes.len() {
            let r = v.page_rect(i, pane);
            if r.y >= pane.y + pane.h {
                break;
            }
            if r.y + r.h <= pane.y {
                continue;
            }
            let tiles = Tile::visible(i as u32, r, pane, dpi);
            let small = Tile::preview(i as u32, v.sizes[i]);
            previews.push(small);
            requested.extend(tiles.iter().map(|(k, _)| *k));
            pages.push((r, small, tiles));
        }
        let mut needed = previews;
        needed.extend(requested);
        if let Some(side) = panes.toc_rect.filter(|_| v.is_thumbs()) {
            let start = (v.side / THUMB_ROW) as usize;
            for i in start..(start + (side.h / THUMB_ROW).ceil() as usize + 1).min(v.sizes.len()) {
                let key = Tile::thumb(i as u32, v.sizes[i]);
                if !needed.contains(&key) {
                    needed.push(key);
                }
            }
        }
        if let Some((_, last, _)) = pages.last() {
            for i in [last.page as usize + 1, first.saturating_sub(1)] {
                if let Some(&size) = v.sizes.get(i) {
                    let key = Tile::preview(i as u32, size);
                    if !needed.contains(&key) {
                        needed.push(key);
                    }
                }
            }
        }
        let keep: HashSet<_> = needed.iter().copied().collect();
        self.pdf_tiles.retain(|k, _| keep.contains(k));
        self.pdf_presented.retain(|k| keep.contains(k));
        for (tile, data) in v.incoming.borrow_mut().drain() {
            if !keep.contains(&tile) {
                continue;
            }
            let bmp = data.ok().and_then(|data| {
                decode_memory_image_to_d2d(&self.imaging_factory()?, rt, &data)
                    .map(|(bmp, _, _)| bmp)
            });
            self.pdf_tiles.insert(tile, bmp);
        }
        needed.retain(|k| !self.pdf_tiles.contains_key(k));
        v.request(needed);
        self.pdf_hit(pane, Action::Pan);
        rt.PushAxisAlignedClip(&pane.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        for (r, small, tiles) in pages {
            fill_rect(
                rt,
                b,
                rect(r.x - 1., r.y + 1., r.w + 2., r.h + 2.),
                rgba(0x293543, 0.13),
            );
            fill_rect(rt, b, r, rgb(0xffffff));
            let failed = tiles
                .iter()
                .any(|(t, _)| matches!(self.pdf_tiles.get(t), Some(None)));
            let ready = tiles
                .iter()
                .all(|(t, _)| matches!(self.pdf_tiles.get(t), Some(Some(_))));
            if !ready {
                self.draw_pdf_tile(rt, small, r);
            }
            for (key, dest) in tiles {
                // Present a new page in one pass. During scrolling, keep pixels
                // that were already sharp rather than flashing back to a preview.
                if ready || failed {
                    self.pdf_presented.insert(key);
                }
                if self.pdf_presented.contains(&key) {
                    self.draw_pdf_tile(rt, key, dest);
                }
            }
            if failed {
                let note = rect(
                    pane.x + pane.w * 0.5 - 110.,
                    r.y.max(pane.y) + 10.,
                    220.,
                    26.,
                );
                fill_round_rect(rt, b, note, 5., p.toolbar_bg);
                draw_centered_text(
                    rt,
                    b,
                    &self.fmt_ui_small,
                    "页面未能完整渲染 · 点击重试",
                    note,
                    p.accent,
                );
                self.pdf_hit(note, Action::Retry);
            }
        }
        rt.PopAxisAlignedClip();
        self.pdf_scrollbar(rt, b, p, pane, v.y, v.max_scroll(), Action::Scroll);
        if let Some(side) = panes.toc_rect {
            self.pdf_sidebar(rt, b, st, v, side);
        }
    }
    unsafe fn pdf_scrollbar(
        &mut self,
        rt: &ID2D1DCRenderTarget,
        b: &ID2D1SolidColorBrush,
        p: &Palette,
        area: FRect,
        y: f32,
        max: f32,
        action: Action,
    ) {
        if max <= 0. {
            return;
        }
        let h = (area.h * area.h / (area.h + max)).clamp(28., area.h);
        let x = area.x + area.w - 8.;
        let top = area.y + (area.h - h) * y / max;
        fill_round_rect(rt, b, rect(x, top, 5., h), 2.5, p.scrollbar_thumb);
        self.pdf_hit(rect(x - 5., area.y, 13., area.h), action);
    }
    unsafe fn pdf_sidebar(
        &mut self,
        rt: &ID2D1DCRenderTarget,
        b: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        v: &View,
        side: FRect,
    ) {
        let p = st.palette;
        let x = side.x;
        let y = side.y;
        let hot = |r: FRect| st.hover_pos.is_some_and(|(a, b)| r.contains(a, b));
        fill_rect(rt, b, side, p.toc_bg);
        if v.outline.is_empty() {
            draw_clipped_text(
                rt,
                b,
                &self.fmt_ui_bold,
                &format!("页面缩略图  ·  {}", v.page_count()),
                rect(x + 14., y + 13., side.w - 24., 22.),
                p.ui_text,
            );
        } else {
            for (i, label) in ["书签目录", "缩略图"].iter().enumerate() {
                let w = (side.w - 20.) / 2.;
                let r = rect(x + 10. + w * i as f32, y + 8., w, 28.);
                let active = v.is_thumbs() == (i == 1);
                if active || hot(r) {
                    fill_round_rect(
                        rt,
                        b,
                        r,
                        6.,
                        if active { p.accent_soft } else { p.btn_hover },
                    );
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
                self.pdf_hit(r, Action::Thumbs(i == 1));
            }
        }
        let list = rect(x, y + HEAD, side.w, side.h - HEAD);
        let h = v.row_h();
        let start = (v.side / h) as usize;
        let active = v.active_row();
        rt.PushAxisAlignedClip(&list.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        for n in start..(start + (list.h / h).ceil() as usize + 1).min(v.sidebar_len()) {
            let y = list.y + 4. + n as f32 * h - v.side;
            let row = rect(x + 7., y + 1., side.w - 17., h - 2.);
            let top = row.y.max(list.y);
            let bottom = (row.y + row.h).min(list.y + list.h);
            if bottom <= top {
                continue;
            }
            let hit = rect(row.x, top, row.w, bottom - top);
            let chosen = n == active;
            if chosen || hot(hit) {
                fill_round_rect(
                    rt,
                    b,
                    row,
                    6.,
                    if chosen { p.accent_soft } else { p.btn_hover },
                );
            }
            let color = if chosen { p.accent } else { p.ui_text };
            if v.is_thumbs() {
                let key = Tile::thumb(n as u32, v.sizes[n]);
                let w = key.w as f32 * 0.46;
                let h = key.h as f32 * 0.46;
                let cx = x + side.w / 2.;
                let dst = rect(cx - w / 2., y + 66. - h / 2., w, h);
                fill_rect(rt, b, dst, rgb(0xffffff));
                self.draw_pdf_tile(rt, key, dst);
                stroke_round_rect(
                    rt,
                    b,
                    dst,
                    1.,
                    if chosen { 1.6 } else { 1. },
                    if chosen { p.accent } else { p.chrome_border },
                );
                draw_centered_text(
                    rt,
                    b,
                    &self.fmt_ui_small,
                    &(n + 1).to_string(),
                    rect(x, y + 130., side.w, 21.),
                    color,
                );
                self.pdf_hit(hit, Action::Jump(n as u32));
            } else {
                let idx = v.rows[n];
                let node = &v.outline[idx];
                let left = row.x + node.depth.min(5) as f32 * 12.;
                let end = row.x + row.w;
                self.pdf_hit(hit, Action::Jump(node.page));
                if v.outline
                    .get(idx + 1)
                    .is_some_and(|child| child.depth > node.depth)
                {
                    let cx = left + 10.;
                    let cy = y + h / 2.;
                    let toggle = rect(left, top, 21., hit.h);
                    let ink = if hot(toggle) || chosen {
                        p.accent
                    } else {
                        p.ui_muted
                    };
                    if hot(toggle) {
                        fill_round_rect(
                            rt,
                            b,
                            rect(cx - 8., cy - 8., 16., 16.),
                            4.,
                            p.seg_active_bg,
                        );
                    }
                    let points = if v.folded.contains(&idx) {
                        [(-1.6, -3.4), (1.8, 0.), (-1.6, 3.4)]
                    } else {
                        [(-3.4, -1.6), (0., 1.8), (3.4, -1.6)]
                    };
                    for pair in points.windows(2) {
                        draw_line(
                            rt,
                            b,
                            cx + pair[0].0,
                            cy + pair[0].1,
                            cx + pair[1].0,
                            cy + pair[1].1,
                            1.4,
                            ink,
                        );
                    }
                    for (dx, dy) in points {
                        fill_ellipse(rt, b, cx + dx, cy + dy, 0.7, 0.7, ink);
                    }
                    self.pdf_hit(toggle, Action::Fold(idx));
                }
                let label = if chosen {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                };
                let _ = label.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                draw_clipped_text(
                    rt,
                    b,
                    label,
                    &node.title,
                    rect(left + 22., y + 7., end - left - 60., 19.),
                    color,
                );
                let _ = label.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
                draw_centered_text(
                    rt,
                    b,
                    &self.fmt_ui_small,
                    &(node.page + 1).to_string(),
                    rect(end - 38., y, 36., h),
                    p.ui_muted,
                );
            }
        }
        rt.PopAxisAlignedClip();
        self.pdf_scrollbar(rt, b, p, list, v.side, v.max_side(), Action::SidebarScroll);
        draw_line(
            rt,
            b,
            side.w - 0.5,
            side.y,
            side.w - 0.5,
            side.y + side.h,
            1.,
            p.chrome_border,
        );
    }
}
