//! Owner-drawn Win32 menu. Windows keeps focus, keyboard navigation, dismissal,
//! monitor placement and the menu shadow; the rows use the current app palette.
use super::*;
use crate::theme::colorref;
use std::cell::RefCell;
use windows::Win32::{
    Foundation::{LPARAM, POINT},
    Graphics::Gdi::{ClientToScreen, CreateSolidBrush, DeleteObject},
    UI::{
        Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_HOTLIGHT, ODS_SELECTED, ODT_MENU},
        WindowsAndMessaging::*,
    },
};

const HEADER: u32 = 1;
const WIDTH: f32 = 392.;
const ROW: f32 = 48.;

pub(super) enum MenuRow {
    Header(&'static str),
    Item {
        name: String,
        detail: String,
        badge: Option<&'static str>,
    },
}

impl MenuRow {
    fn label(&self) -> String {
        match self {
            Self::Header(text) => text.to_string(),
            Self::Item {
                name,
                badge: Some(kind),
                ..
            } => format!("{kind} · {name}"),
            Self::Item { name, .. } => name.clone(),
        }
    }
}

// Display only. Always use the original path for file I/O, including long paths.
fn labels(raw: &str) -> (String, String) {
    let path = Path::new(raw);
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| raw.into());
    let folder = path.parent().unwrap_or(Path::new("")).to_string_lossy();
    let folder = if let Some(unc) = folder.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        folder.strip_prefix(r"\\?\").unwrap_or(&folder).to_string()
    };
    (name, folder)
}

// Preserve both the drive and the last directory (or the file extension).
fn fit(text: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(text) {
        return text.to_owned();
    }
    let chars: Vec<_> = text.chars().collect();
    let candidate = |n: usize| {
        let left = (n * 2) / 3;
        chars[..left]
            .iter()
            .copied()
            .chain(['…'])
            .chain(chars[chars.len() - (n - left)..].iter().copied())
            .collect::<String>()
    };
    let (mut lo, mut hi) = (0, chars.len());
    while lo + 1 < hi {
        let n = (lo + hi) / 2;
        if fits(&candidate(n)) {
            lo = n;
        } else {
            hi = n;
        }
    }
    candidate(lo)
}

struct Popup {
    menu: HMENU,
    scale: f32,
    palette: Palette,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    title: IDWriteTextFormat,
    small: IDWriteTextFormat,
    rows: Vec<MenuRow>,
    width: f32,
}
// TrackPopupMenu runs a nested message loop. Do not reborrow the main App there.
thread_local! {static ACTIVE:RefCell<Option<Popup>>=const{RefCell::new(None)};}

impl NativeRenderer {
    pub fn recent_menu(
        &self,
        paths: &[String],
        theme: ThemeKind,
        dpi: u32,
    ) -> Result<Option<usize>, String> {
        let anchor = self
            .ui_hits
            .iter()
            .find(|z| matches!(z.hit, UiHit::BtnOpen))
            .ok_or("无法定位打开按钮")?
            .rect;
        let mut rows = vec![MenuRow::Header(if paths.is_empty() {
            "暂无最近文件"
        } else {
            "最近打开"
        })];
        rows.extend(paths.iter().map(|p| {
            let (name, detail) = labels(p);
            MenuRow::Item {
                name,
                detail,
                badge: None,
            }
        }));
        let width = if paths.is_empty() { 190. } else { WIDTH };
        let selected = self.file_popup(anchor, theme, dpi, width, rows)?;
        Ok(selected.and_then(|i| i.checked_sub(1)))
    }

    // Both menus share one short-lived native popup. Return the actual row index,
    // never an index into a collection that omits section headers.
    pub(super) fn file_popup(
        &self,
        anchor: FRect,
        theme: ThemeKind,
        dpi: u32,
        width: f32,
        mut rows: Vec<MenuRow>,
    ) -> Result<Option<usize>, String> {
        let scale = dpi as f32 / 96.;
        let mut point = POINT {
            x: (anchor.x * scale).round() as i32,
            y: ((anchor.y + anchor.h + 4.) * scale).round() as i32,
        };
        let (rt, brush) = self.new_surface(dpi as f32)?;
        unsafe {
            let _ = ClientToScreen(self.notify_hwnd, &mut point);
            let title = create_format(&self.dwrite, "Microsoft YaHei UI", 12.6, true, true)?;
            let small = create_format(&self.dwrite, "Microsoft YaHei UI", 11.2, false, true)?;
            let labels: Vec<_> = rows
                .iter()
                .map(|row| (row.label(), matches!(row, MenuRow::Header(_))))
                .collect();
            for row in &mut rows {
                if let MenuRow::Item {
                    name,
                    detail,
                    badge,
                } = row
                {
                    let available = width - if badge.is_some() { 86. } else { 66. };
                    let short = |s: &str, f: &IDWriteTextFormat| {
                        fit(s, |t| {
                            measure_single_line_width(&self.dwrite, f, t) <= available
                        })
                    };
                    *name = short(name, &title);
                    *detail = short(detail, &small);
                }
            }
            let menu = CreatePopupMenu().map_err(|e| e.to_string())?;
            let palette = Palette::for_theme(theme);
            let bg = CreateSolidBrush(colorref(palette.editor_bg_hex));
            let popup = Popup {
                menu,
                scale,
                palette,
                rt,
                brush,
                title,
                small,
                rows,
                width,
            };
            ACTIVE.with(|slot| slot.replace(Some(popup)));
            let result = (|| -> windows::core::Result<Option<usize>> {
                SetMenuInfo(
                    menu,
                    &MENUINFO {
                        cbSize: std::mem::size_of::<MENUINFO>() as u32,
                        fMask: MIM_STYLE | MIM_BACKGROUND,
                        dwStyle: MNS_NOCHECK,
                        hbrBack: bg,
                        ..Default::default()
                    },
                )?;
                for (i, (label, heading)) in labels.iter().enumerate() {
                    let mut text: Vec<u16> = label.encode_utf16().chain([0]).collect();
                    let item = MENUITEMINFOW {
                        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_ID | MIIM_FTYPE | MIIM_STATE | MIIM_STRING,
                        fType: MFT_OWNERDRAW,
                        fState: if *heading { MFS_DISABLED } else { MFS_ENABLED },
                        wID: HEADER + i as u32,
                        dwTypeData: windows::core::PWSTR(text.as_mut_ptr()),
                        cch: text.len() as u32 - 1,
                        ..Default::default()
                    };
                    InsertMenuItemW(menu, i as u32, true, &item)?;
                }
                let id = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_LEFTALIGN,
                    point.x,
                    point.y,
                    Some(0),
                    self.notify_hwnd,
                    None,
                )
                .0 as u32;
                Ok(id
                    .checked_sub(HEADER)
                    .map(|n| n as usize)
                    .filter(|&n| labels.get(n).is_some_and(|(_, heading)| !*heading)))
            })();
            let _ = DestroyMenu(menu);
            let _ = DeleteObject(bg.into());
            ACTIVE.with(|s| s.take());
            result.map_err(|e| format!("无法显示菜单：{e}"))
        }
    }
}

/// # Safety
/// `lp` must be the original Win32 owner-draw message parameter.
pub unsafe fn handle(msg: u32, lp: LPARAM) -> bool {
    ACTIVE.with_borrow(|active| {
        let Some(p) = active else {
            return false;
        };
        match msg {
            WM_MEASUREITEM => {
                let Some(m) = (lp.0 as *mut MEASUREITEMSTRUCT).as_mut() else {
                    return false;
                };
                if m.CtlType != ODT_MENU {
                    return false;
                }
                let Some(row) = p.row(m.itemID) else {
                    return false;
                };
                m.itemWidth = (p.width * p.scale).round() as u32;
                m.itemHeight = ((if matches!(row, MenuRow::Header(_)) {
                    32.
                } else {
                    ROW
                }) * p.scale)
                    .round() as u32;
                true
            }
            WM_DRAWITEM => {
                let Some(d) = (lp.0 as *const DRAWITEMSTRUCT).as_ref() else {
                    return false;
                };
                if d.CtlType != ODT_MENU || d.hwndItem.0 != p.menu.0 {
                    return false;
                }
                p.draw(d)
            }
            _ => false,
        }
    })
}
impl Popup {
    fn row(&self, id: u32) -> Option<&MenuRow> {
        self.rows.get(id.checked_sub(HEADER)? as usize)
    }
    unsafe fn draw(&self, d: &DRAWITEMSTRUCT) -> bool {
        let Some(row) = self.row(d.itemID) else {
            return false;
        };
        let (rt, b, p) = (&self.rt, &self.brush, &self.palette);
        let w = (d.rcItem.right - d.rcItem.left) as f32 / self.scale;
        let h = (d.rcItem.bottom - d.rcItem.top) as f32 / self.scale;
        if rt.BindDC(d.hDC, &d.rcItem).is_err() {
            return false;
        }
        rt.BeginDraw();
        rt.Clear(Some(&p.seg_active_bg));
        let r = |x, y, w, h| FRect { x, y, w, h };
        if let MenuRow::Header(label) = row {
            draw_clipped_text(
                rt,
                b,
                &self.small,
                label,
                r(15., 8., w - 30., 18.),
                p.ui_muted,
            );
            if self.rows.len() > 1 {
                draw_line(rt, b, 14., h - 1., w - 14., h - 1., 1., p.chrome_border);
            }
        } else if let MenuRow::Item {
            name,
            detail,
            badge,
        } = row
        {
            let selected = d.itemState.0 & (ODS_SELECTED.0 | ODS_HOTLIGHT.0) != 0;
            if selected {
                fill_round_rect(rt, b, r(5., 2., w - 10., h - 4.), 6., p.accent_soft);
            }
            let x = if let Some(kind) = badge {
                let badge_rect = r(14., h / 2. - 11., 40., 22.);
                fill_round_rect(
                    rt,
                    b,
                    badge_rect,
                    4.,
                    if selected {
                        p.seg_active_bg
                    } else {
                        p.seg_track_bg
                    },
                );
                draw_centered_text(rt, b, &self.small, kind, badge_rect, p.accent);
                63.
            } else {
                NativeRenderer::tab_icon(rt, b, 15., h / 2. - 8., p.accent);
                41.
            };
            draw_clipped_text(
                rt,
                b,
                &self.title,
                name,
                r(x, 5., w - x - 17., 19.),
                if selected { p.accent } else { p.ui_text },
            );
            draw_clipped_text(
                rt,
                b,
                &self.small,
                detail,
                r(x, 25., w - x - 17., 18.),
                p.ui_muted,
            );
        }
        rt.EndDraw(None, None).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_only_windows_prefixes() {
        assert_eq!(
            labels(r"\\?\D:\项目\预算 & 清单.md"),
            ("预算 & 清单.md".into(), r"D:\项目".into())
        );
        assert_eq!(
            labels(r"\\?\UNC\server\share\文档\合同.md"),
            labels(r"\\server\share\文档\合同.md")
        );
        assert_eq!(labels(r"C:\README.md").1, r"C:\");
    }
    #[test]
    fn shortened_labels_keep_both_ends() {
        let name = fit("项目文档😀特别长的名字.md", |s| {
            s.chars().count() <= 10
        });
        assert!(name.starts_with("项目") && name.ends_with(".md") && name.contains('…'));
    }
}
