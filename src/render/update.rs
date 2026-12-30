//! App-native update dialog. Render release prose only (no raw Markdown,
//! release URLs, or HTML from the network).
use super::*;
use pulldown_cmark::{Event, Parser};

#[derive(Debug)]
struct Content {
    title: String,
    subtitle: String,
    changes: Vec<String>,
    progress: Option<u8>,
    secondary: &'static str,
    primary: Option<&'static str>,
    error: bool,
}

fn summary(markdown: &str) -> Vec<String> {
    let mut result = Vec::new();
    for raw in markdown.lines().take(100) {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') || raw.starts_with('<') {
            continue;
        }
        let mut text = String::new();
        for event in Parser::new(raw) {
            if let Event::Text(s) | Event::Code(s) = event {
                text.push_str(&s);
            }
        }
        let mut text = text.trim().trim_start_matches('•').trim();
        let lower = text.to_ascii_lowercase();
        if text.is_empty()
            || lower.contains("full changelog")
            || lower.contains("github.com/") && !lower.contains(" by @")
            || lower.starts_with("http")
            || lower.starts_with("what's changed")
            || text.starts_with("完整更新日志")
            || text.starts_with("完整变更记录")
            || text == "本次更新"
        {
            continue;
        }
        if let Some((short, _)) = text.split_once(" by @") {
            text = short.trim_end();
        }
        if let Some((short, _)) = text.split_once(" https://") {
            text = short.trim_end();
        }
        if text.is_empty() || result.iter().any(|s| s == text) {
            continue;
        }
        result.push(text.to_owned());
        if result.len() == 5 {
            break;
        }
    }
    result
}

impl Content {
    fn for_state(state: &UpdateModalState, current: &str) -> Self {
        let mut c = Self {
            title: "正在检查更新…".into(),
            subtitle: format!("当前版本 v{current}，正在获取最新发布信息。"),
            changes: Vec::new(),
            progress: None,
            secondary: "关闭",
            primary: None,
            error: false,
        };
        match state {
            UpdateModalState::Checking => {}
            UpdateModalState::Result(Ok(info)) => {
                if info.has_update {
                    c.title = format!("发现新版本 v{}", info.latest_version);
                    c.subtitle = format!("当前版本 v{}，更新后重启生效。", info.current_version);
                    c.secondary = "暂不更新";
                    c.primary = Some("立即更新");
                } else {
                    c.title = "已是最新版本".into();
                    c.subtitle = format!(
                        "当前使用 DuoLeaf 双叶 v{}，无需更新。",
                        info.current_version
                    );
                    c.secondary = "知道了";
                }
                // A development build can be newer than the latest public release.
                // Never present that older release's changes as the current version's.
                if info.has_update || info.latest_version == info.current_version {
                    c.changes = summary(&info.release_notes);
                    if c.changes.is_empty() && info.has_update {
                        c.changes.push("此版本未提供更新说明。".into());
                    }
                }
            }
            UpdateModalState::Downloading { info, percent } => {
                c.title = if *percent >= 98 {
                    "正在安装更新".into()
                } else {
                    format!("正在下载 v{}", info.latest_version)
                };
                c.subtitle = if *percent >= 98 {
                    "更新即将完成，请稍候。"
                } else {
                    "可在后台继续下载，完成后再选择重启时间。"
                }
                .into();
                c.progress = Some(*percent);
                c.secondary = if *percent >= 98 {
                    "后台安装"
                } else {
                    "后台下载"
                };
            }
            UpdateModalState::Finished(Ok(())) => {
                c.title = "更新已安装".into();
                c.subtitle = "重新启动后使用新版本。关闭前会提示保存已修改的文档。".into();
                c.primary = Some("立即重启");
                c.secondary = "稍后重启";
            }
            UpdateModalState::Result(Err(reason)) | UpdateModalState::Finished(Err(reason)) => {
                c.title = if matches!(state, UpdateModalState::Result(_)) {
                    "检查更新失败"
                } else {
                    "更新未完成"
                }
                .into();
                c.subtitle = if reason.starts_with("网络请求失败")
                    || reason.starts_with("下载更新流中断")
                {
                    "无法连接更新服务，请检查网络或系统代理后重试。".into()
                } else {
                    reason.lines().next().unwrap_or("请稍后重试。").into()
                };
                c.primary = Some("重新检查");
                c.error = true;
            }
        }
        c
    }
}

unsafe fn truncate(dw: &IDWriteFactory, fmt: &IDWriteTextFormat, text: &str, max: f32) -> String {
    // Bound layout work even when upstream returns a very long line.
    let mut line: String = text.chars().take(128).collect();
    if line.len() == text.len() && measure_single_line_width(dw, fmt, &line) <= max {
        return line;
    }
    let mut lo = 0;
    let mut hi = line.chars().count();
    while lo + 1 < hi {
        let n = (lo + hi) / 2;
        let probe: String = line.chars().take(n).chain(['…']).collect();
        if measure_single_line_width(dw, fmt, &probe) <= max {
            lo = n;
        } else {
            hi = n;
        }
    }
    line.truncate(
        line.char_indices()
            .nth(lo)
            .map_or(line.len(), |(idx, _)| idx),
    );
    line.push('…');
    line
}

impl NativeRenderer {
    pub(super) unsafe fn draw_update_modal(
        &mut self,
        rt: &ID2D1DCRenderTarget,
        b: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        upd: &UpdateModalState,
    ) {
        let c = Content::for_state(upd, st.version);
        let p = st.palette;
        let accent = if c.error { p.dirty_dot } else { p.accent };
        let width = 500f32.min((st.width_dip - 36.).max(240.));
        let text_w = width - 48.;
        let rows: Vec<_> = c
            .changes
            .iter()
            .map(|line| {
                let w = text_w - 35.;
                let s = truncate(&self.dwrite, &self.fmt_ui, line, w * 1.78);
                let height = if measure_single_line_width(&self.dwrite, &self.fmt_ui, &s) > w - 2. {
                    42.
                } else {
                    25.
                };
                (s, height)
            })
            .collect();
        let body_h = if rows.is_empty() {
            0.
        } else {
            41. + rows.iter().map(|(_, h)| *h).sum::<f32>()
        };
        let progress_h = if c.progress.is_some() { 29. } else { 0. };
        let height = 173. + body_h + progress_h;
        let rect = |x, y, w, h| FRect { x, y, w, h };
        let card = rect(
            (st.width_dip - width) / 2.,
            (st.height_dip - height) / 2.,
            width,
            height,
        );
        let x = card.x + 24.;
        let y = card.y + 19.;
        let hover = |r: FRect| st.hover_pos.is_some_and(|(x, y)| r.contains(x, y));
        fill_rect(
            rt,
            b,
            rect(0., 0., st.width_dip, st.height_dip),
            rgba(if p.is_paper_sheet { 0x2B2115 } else { 0x0F172A }, 0.32),
        );
        for d in [6., 3., 1.] {
            fill_round_rect(
                rt,
                b,
                rect(
                    card.x - d,
                    card.y + 3. - d,
                    card.w + 2. * d,
                    card.h + 2. * d,
                ),
                13. + d,
                rgba(0x101820, 0.042),
            );
        }
        fill_round_rect(rt, b, card, 13., p.seg_active_bg);
        stroke_round_rect(rt, b, card, 13., 1., p.chrome_border);
        // Brand mark, heading and dismiss button.
        self.draw_brand(rt, rect(x, y + 2., 25., 25.));
        if c.error {
            fill_ellipse(rt, b, x + 23., y + 24., 7., 7., accent);
            draw_centered_text(
                rt,
                b,
                &self.fmt_ui_small,
                "!",
                rect(x + 16., y + 16., 14., 15.),
                rgb(0xffffff),
            );
        }
        let title_fmt = create_format(&self.dwrite, "Microsoft YaHei UI", 17., true, true)
            .unwrap_or_else(|_| self.fmt_ui_bold.clone());
        draw_clipped_text(
            rt,
            b,
            &title_fmt,
            &c.title,
            rect(x + 36., y + 2., text_w - 70., 28.),
            p.ui_text,
        );
        let close = rect(x + text_w - 23., y, 28., 28.);
        if hover(close) {
            fill_round_rect(rt, b, close, 6., p.btn_hover);
        }
        for sign in [1., -1.] {
            let cy = close.y + 14.;
            draw_line(
                rt,
                b,
                close.x + 9.,
                cy + sign * 5.,
                close.x + 19.,
                cy - sign * 5.,
                1.3,
                p.ui_muted,
            );
        }
        self.ui_hits.push(HitZone {
            rect: close,
            hit: UiHit::UpdClose,
        });
        let subtitle = truncate(&self.dwrite, &self.fmt_ui, &c.subtitle, text_w * 1.8);
        draw_clipped_text(
            rt,
            b,
            &self.fmt_ui,
            &subtitle,
            rect(x, y + 40., text_w, 38.),
            p.ui_muted,
        );
        let body_top = card.y + 91.;
        if !rows.is_empty() {
            fill_round_rect(rt, b, rect(x, body_top, text_w, body_h), 8., p.toc_bg);
            draw_clipped_text(
                rt,
                b,
                &self.fmt_ui_bold,
                "本次更新",
                rect(x + 13., body_top + 9., text_w - 26., 19.),
                p.ui_text,
            );
            let mut row_y = body_top + 34.;
            for (text, h) in rows {
                fill_ellipse(rt, b, x + 16., row_y + 9., 2.15, 2.15, p.accent);
                draw_clipped_text(
                    rt,
                    b,
                    &self.fmt_ui,
                    &text,
                    rect(x + 25., row_y, text_w - 35., h - 2.),
                    p.ui_text,
                );
                row_y += h;
            }
        }
        if let Some(pct) = c.progress {
            let track = rect(x, body_top + 7., text_w - 53., 7.);
            fill_round_rect(rt, b, track, 3.5, p.seg_track_bg);
            let portion = track.w * pct.min(100) as f32 / 100.;
            if portion > 0. {
                fill_round_rect(
                    rt,
                    b,
                    FRect {
                        w: portion,
                        ..track
                    },
                    3.5,
                    accent,
                );
            }
            draw_centered_text(
                rt,
                b,
                &self.fmt_ui_bold,
                &format!("{pct}%"),
                rect(x + text_w - 49., body_top, 49., 20.),
                accent,
            );
        }
        let bottom = card.y + height - 68.;
        draw_line(rt, b, x, bottom, x + text_w, bottom, 1., p.chrome_border);
        let mut right = x + text_w;
        for (label, primary) in [(c.primary, true), (Some(c.secondary), false)] {
            let Some(label) = label else {
                continue;
            };
            let r = rect(right - 92., bottom + 17., 92., 32.);
            let strong =
                primary || c.primary.is_none() && matches!(upd, UpdateModalState::Result(Ok(_)));
            if strong {
                fill_round_rect(rt, b, r, 6., p.accent);
                if hover(r) {
                    fill_round_rect(rt, b, r, 6., rgba(0, 0.09));
                }
            } else {
                fill_round_rect(
                    rt,
                    b,
                    r,
                    6.,
                    if hover(r) {
                        p.btn_hover
                    } else {
                        p.seg_active_bg
                    },
                );
                stroke_round_rect(rt, b, r, 6., 1., p.chrome_border);
            }
            draw_centered_text(
                rt,
                b,
                if strong {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                },
                label,
                r,
                if strong { rgb(0xffffff) } else { p.ui_text },
            );
            self.ui_hits.push(HitZone {
                rect: r,
                hit: if primary {
                    UiHit::UpdPrimary
                } else {
                    UiHit::UpdClose
                },
            });
            right = r.x - 10.;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_renders_and_buttons_are_hit_testable() {
        use windows::Win32::{
            Foundation::RECT,
            Graphics::Gdi::{
                CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
                GetPixel, ReleaseDC, SelectObject,
            },
        };
        let mut render = NativeRenderer::new(HWND::default(), 0).unwrap();
        let doc = crate::markdown::parse_markdown("", None);
        let info = UpdateInfo {
            has_update: true,
            current_version: "0.2.1".into(),
            latest_version: "0.3.0".into(),
            release_url: String::new(),
            download_url: None,
            release_notes:
                "## 本次更新\n- 新增可编辑 Word 导出\n- 支持 PDF 分页及图表导出\n- 支持国企风格模板"
                    .into(),
        };
        unsafe {
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, 820, 470);
            let prev = SelectObject(dc, bmp.into());
            ReleaseDC(None, screen);
            let (rt, brush) = render.new_surface(96.).unwrap();
            rt.BindDC(
                dc,
                &RECT {
                    left: 0,
                    top: 0,
                    right: 820,
                    bottom: 470,
                },
            )
            .unwrap();
            for palette in [Palette::github(), Palette::paper()] {
                let st = PaintState {
                    pdf: None,
                    width_dip: 820.,
                    height_dip: 470.,
                    palette: &palette,
                    view_mode: ViewMode::Preview,
                    toc_visible: false,
                    split_ratio: 0.5,
                    tabs: &[],
                    tab_scroll_x: 0.,
                    hover_pos: None,
                    version: "0.2.1",
                    has_update_badge: false,
                    doc: &doc,
                    doc_rev: 0,
                    toc_scroll_y: 0.,
                    preview_scroll_y: 0.,
                    editor_first_line: 1,
                    editor_line_count: 1,
                    editor_line_height_dip: 18.,
                    status_path: "",
                    cursor_line: 1,
                    cursor_col: 1,
                    copied_feedback: false,
                    toast: None,
                    lightbox: None,
                    update_modal: None,
                };
                for state in [
                    UpdateModalState::Checking,
                    UpdateModalState::Result(Ok(info.clone())),
                    UpdateModalState::Downloading {
                        info: info.clone(),
                        percent: 54,
                    },
                    UpdateModalState::Finished(Err("示例错误".into())),
                    UpdateModalState::Finished(Ok(())),
                ] {
                    render.ui_hits.clear();
                    rt.BeginDraw();
                    rt.Clear(Some(&rgb(0xffffff)));
                    render.draw_update_modal(&rt, &brush, &st, &state);
                    rt.EndDraw(None, None).unwrap();
                    assert_ne!(GetPixel(dc, 410, 235), GetPixel(dc, 10, 10));
                    let has_primary = Content::for_state(&state, st.version).primary.is_some();
                    assert_eq!(
                        render
                            .ui_hits
                            .iter()
                            .any(|h| matches!(h.hit, UiHit::UpdPrimary)),
                        has_primary
                    );
                    assert!(render
                        .ui_hits
                        .iter()
                        .any(|h| matches!(h.hit, UiHit::UpdClose)));
                    for hit in &render.ui_hits {
                        let r = hit.rect;
                        assert!(r.y > 0. && r.y + r.h < st.height_dip);
                        assert!(render.hit_test(r.x + r.w / 2., r.y + r.h / 2.).is_some());
                    }
                }
            }
            drop(brush);
            drop(rt);
            SelectObject(dc, prev);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(dc);
        }
    }
    #[test]
    fn human_readable_notes() {
        let body="## 本次更新\n- **新增** `PDF` 导出\n- 支持 [可编辑 Word](https://example.org)\n* 优化预览 by @name in https://github.com/example/repo/pull/12\n**Full Changelog**: https://github.com/example/repo/compare/1...2";
        assert_eq!(
            summary(body),
            ["新增 PDF 导出", "支持 可编辑 Word", "优化预览"]
        );
        assert!(summary("**Full Changelog**: https://github.com/abc/compare").is_empty());
    }
    #[test]
    fn no_stale_release_text() {
        let mut info = UpdateInfo {
            has_update: false,
            current_version: "0.3.0".into(),
            latest_version: "0.2.1".into(),
            release_url: String::new(),
            download_url: None,
            release_notes: "- 旧版本变更".into(),
        };
        let content = |info| Content::for_state(&UpdateModalState::Result(Ok(info)), "0.3.0");
        assert!(content(info.clone()).changes.is_empty());
        info.latest_version = "0.3.0".into();
        assert_eq!(content(info).changes, ["旧版本变更"]);
    }
}
