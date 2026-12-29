use crate::markdown::{AlertKind, ColAlign, InlineSpan, MdBlock, ParsedDoc};
use crate::mermaid::{layout_mermaid, DiagramScene, EdgeStyle, FRect, NodeShape, SpecialNode};
use crate::theme::{rgb, rgba, Palette, ThemeKind};
use crate::updater::UpdateInfo;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, GENERIC_READ, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_FILL_MODE_WINDING,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1PathGeometry,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_CAP_STYLE_FLAT, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_DASH, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_LINE_JOIN_ROUND,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CoCreateInstance, StructuredStorage::CreateStreamOnHGlobal, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_numerics::{Matrix3x2, Vector2};

pub const TABBAR_H: f32 = 34.0;
pub const TOOLBAR_H: f32 = 40.0;
pub const TOP_CHROME_H: f32 = TABBAR_H + TOOLBAR_H;
pub const STATUSBAR_H: f32 = 24.0;
pub const TOC_W: f32 = 224.0;
pub const GUTTER_W: f32 = 46.0;
pub const SPLITTER_W: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Split,
    Preview,
    Edit,
}

impl ViewMode {
    pub fn from_name(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "preview" => Self::Preview,
            "edit" => Self::Edit,
            _ => Self::Split,
        }
    }

    pub fn as_name(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::Preview => "preview",
            Self::Edit => "edit",
        }
    }
}

#[derive(Debug, Clone)]
pub struct TabBarEntry {
    pub id: u64,
    pub name: String,
    pub dirty: bool,
    pub active: bool,
}

#[derive(Debug, Clone)]
pub enum LightboxTarget {
    Image {
        key: String,
        resolved_path: Option<PathBuf>,
        raw_url: String,
        alt: String,
    },
    Mermaid {
        scene: Arc<DiagramScene>,
    },
}

#[derive(Debug, Clone)]
pub struct LightboxState {
    pub target: LightboxTarget,
    pub scale: f32,
    pub offset_x: f32,
    pub offset_y: f32,
}

#[derive(Debug, Clone)]
pub enum UpdateModalState {
    Checking,
    Result(Result<UpdateInfo, String>),
    Downloading { info: UpdateInfo, percent: u8 },
    Finished(Result<(), String>),
}

#[derive(Debug, Clone)]
pub enum UiHit {
    TabSelect(u64),
    TabClose(u64),
    TabAdd,
    BtnNew,
    BtnOpen,
    BtnRecent,
    BtnSave,
    BtnSaveAs,
    BtnToc,
    ViewMode(ViewMode),
    Theme(ThemeKind),
    BtnUpdate,
    TocItem(usize),
    Splitter,
    PreviewScrollbar,
    CopyCode(String),
    ExternalLink(String),
    OpenLightbox(LightboxTarget),
    LbZoomOut,
    LbZoomReset,
    LbZoomIn,
    LbClose,
    LbStage,
    UpdPrimary,
    UpdClose,
}

#[derive(Debug, Clone)]
struct HitZone {
    rect: FRect,
    hit: UiHit,
}

impl FRect {
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
}

enum CachedImage {
    Loaded { bitmap: ID2D1Bitmap, w: f32, h: f32 },
    Pending,
    Failed,
}

enum LayoutItem {
    FillRound {
        rect: FRect,
        radius: f32,
        color: D2D1_COLOR_F,
    },
    StrokeRound {
        rect: FRect,
        radius: f32,
        width: f32,
        color: D2D1_COLOR_F,
    },
    FillRect {
        rect: FRect,
        color: D2D1_COLOR_F,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        width: f32,
        color: D2D1_COLOR_F,
    },
    Text {
        x: f32,
        y: f32,
        h: f32,
        layout: IDWriteTextLayout,
        color: D2D1_COLOR_F,
    },
    Checkbox {
        rect: FRect,
        checked: bool,
    },
    CopyButton {
        rect: FRect,
        code: String,
    },
    LinkZone {
        rect: FRect,
        url: String,
    },
    Mermaid {
        rect: FRect,
        scene: Arc<DiagramScene>,
    },
    Image {
        rect: FRect,
        key: String,
        resolved_path: Option<PathBuf>,
        raw_url: String,
        alt: String,
    },
}

impl LayoutItem {
    fn y_bounds(&self) -> (f32, f32) {
        match self {
            Self::FillRound { rect, .. }
            | Self::StrokeRound { rect, .. }
            | Self::FillRect { rect, .. }
            | Self::Checkbox { rect, .. }
            | Self::CopyButton { rect, .. }
            | Self::LinkZone { rect, .. }
            | Self::Mermaid { rect, .. }
            | Self::Image { rect, .. } => (rect.y, rect.y + rect.h),
            Self::Line { y1, y2, .. } => (y1.min(*y2) - 2.0, y1.max(*y2) + 2.0),
            Self::Text { y, h, .. } => (*y, *y + *h),
        }
    }
}

pub struct DocLayout {
    pub doc_rev: u64,
    pub theme: ThemeKind,
    pub width_key: i32,
    pub content_x: f32,
    pub content_w: f32,
    pub total_height: f32,
    pub heading_offsets: HashMap<String, f32>,
    pub line_anchors: Vec<(usize, f32)>,
    items: Vec<LayoutItem>,
}

pub struct PaintState<'a> {
    pub width_dip: f32,
    pub height_dip: f32,
    pub palette: &'a Palette,
    pub view_mode: ViewMode,
    pub toc_visible: bool,
    pub split_ratio: f32,
    pub tabs: &'a [TabBarEntry],
    pub tab_scroll_x: f32,
    pub hover_pos: Option<(f32, f32)>,
    pub version: &'static str,
    pub has_update_badge: bool,
    pub doc: &'a ParsedDoc,
    pub doc_rev: u64,
    pub toc_scroll_y: f32,
    pub preview_scroll_y: f32,
    pub editor_first_line: usize,
    pub editor_line_count: usize,
    pub editor_line_height_dip: f32,
    pub status_path: &'a str,
    pub cursor_line: usize,
    pub cursor_col: usize,
    pub copied_feedback: bool,
    pub toast: Option<(&'a str, bool)>,
    pub lightbox: Option<&'a LightboxState>,
    pub update_modal: Option<&'a UpdateModalState>,
}

pub struct PaneGeometry {
    pub toc_rect: Option<FRect>,
    pub gutter_rect: Option<FRect>,
    pub editor_rect: Option<FRect>,
    pub splitter_rect: Option<FRect>,
    pub preview_rect: Option<FRect>,
}

pub fn compute_pane_geometry(
    width_dip: f32,
    height_dip: f32,
    view_mode: ViewMode,
    toc_visible: bool,
    split_ratio: f32,
) -> PaneGeometry {
    let body_y = TOP_CHROME_H;
    let body_h = (height_dip - TOP_CHROME_H - STATUSBAR_H).max(60.0);

    let (toc_rect, mut cur_x) = if toc_visible {
        let tw = TOC_W.min((width_dip * 0.32).max(150.0));
        (
            Some(FRect {
                x: 0.0,
                y: body_y,
                w: tw,
                h: body_h,
            }),
            tw,
        )
    } else {
        (None, 0.0)
    };

    let avail_w = (width_dip - cur_x).max(120.0);

    match view_mode {
        ViewMode::Preview => PaneGeometry {
            toc_rect,
            gutter_rect: None,
            editor_rect: None,
            splitter_rect: None,
            preview_rect: Some(FRect {
                x: cur_x,
                y: body_y,
                w: avail_w,
                h: body_h,
            }),
        },
        ViewMode::Edit => {
            let gw = GUTTER_W.min(avail_w * 0.25);
            PaneGeometry {
                toc_rect,
                gutter_rect: Some(FRect {
                    x: cur_x,
                    y: body_y,
                    w: gw,
                    h: body_h,
                }),
                editor_rect: Some(FRect {
                    x: cur_x + gw,
                    y: body_y,
                    w: (avail_w - gw).max(60.0),
                    h: body_h,
                }),
                splitter_rect: None,
                preview_rect: None,
            }
        }
        ViewMode::Split => {
            let left_total = ((avail_w - SPLITTER_W) * split_ratio.clamp(0.2, 0.8))
                .clamp(160.0, (avail_w - 160.0).max(160.0));
            let gw = GUTTER_W;
            let ed_w = (left_total - gw).max(80.0);
            let gutter_rect = FRect {
                x: cur_x,
                y: body_y,
                w: gw,
                h: body_h,
            };
            let editor_rect = FRect {
                x: cur_x + gw,
                y: body_y,
                w: ed_w,
                h: body_h,
            };
            cur_x += gw + ed_w;
            let splitter_rect = FRect {
                x: cur_x,
                y: body_y,
                w: SPLITTER_W,
                h: body_h,
            };
            cur_x += SPLITTER_W;
            let preview_rect = FRect {
                x: cur_x,
                y: body_y,
                w: (width_dip - cur_x).max(80.0),
                h: body_h,
            };
            PaneGeometry {
                toc_rect,
                gutter_rect: Some(gutter_rect),
                editor_rect: Some(editor_rect),
                splitter_rect: Some(splitter_rect),
                preview_rect: Some(preview_rect),
            }
        }
    }
}

pub struct NativeRenderer {
    d2d_factory: ID2D1Factory,
    dwrite: IDWriteFactory,
    wic: Option<IWICImagingFactory>,
    dashed_stroke: ID2D1StrokeStyle,
    rt: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    // Cached UI text formats
    fmt_ui: IDWriteTextFormat,
    fmt_ui_bold: IDWriteTextFormat,
    fmt_ui_small: IDWriteTextFormat,
    fmt_gutter: IDWriteTextFormat,
    fmt_mmd: IDWriteTextFormat,
    fmt_mmd_small: IDWriteTextFormat,
    // Layout & image caches
    pub doc_layout: Option<DocLayout>,
    mermaid_cache: HashMap<u64, Arc<DiagramScene>>,
    images: HashMap<String, CachedImage>,
    remote_downloads: Arc<Mutex<HashMap<String, Result<Vec<u8>, ()>>>>,
    // Last frame interactive hit zones
    ui_hits: Vec<HitZone>,
    preview_hits: Vec<HitZone>, // in preview viewport coordinates
    pub preview_scrollbar_track: Option<FRect>,
    pub max_preview_scroll: f32,
    pub max_toc_scroll: f32,
    pub max_tab_scroll: f32,
    notify_hwnd: HWND,
    notify_msg: u32,
}

impl NativeRenderer {
    pub fn new(notify_hwnd: HWND, notify_msg: u32) -> Result<Self, String> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("初始化 Direct2D 失败：{e}"))?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("初始化 DirectWrite 失败：{e}"))?;

            let wic: Option<IWICImagingFactory> =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok();

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_FLAT,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 4.0,
                dashStyle: D2D1_DASH_STYLE_DASH,
                dashOffset: 0.0,
            };
            let dashed_stroke = d2d_factory
                .CreateStrokeStyle(&stroke_props, None)
                .map_err(|e| format!("创建画笔样式失败：{e}"))?;

            let fmt_ui = create_format(&dwrite, "Microsoft YaHei UI", 12.2, false, false)?;
            let fmt_ui_bold = create_format(&dwrite, "Microsoft YaHei UI", 12.2, true, false)?;
            let fmt_ui_small = create_format(&dwrite, "Microsoft YaHei UI", 11.2, false, false)?;
            let fmt_gutter = create_format(&dwrite, "Consolas", 12.5, false, false)?;
            let _ = fmt_gutter.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let fmt_mmd = create_format(&dwrite, "Microsoft YaHei UI", 13.0, false, false)?;
            let _ = fmt_mmd.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt_mmd.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let fmt_mmd_small = create_format(&dwrite, "Microsoft YaHei UI", 11.5, false, false)?;
            let _ = fmt_mmd_small.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = fmt_mmd_small.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            Ok(Self {
                d2d_factory,
                dwrite,
                wic,
                dashed_stroke,
                rt: None,
                brush: None,
                fmt_ui,
                fmt_ui_bold,
                fmt_ui_small,
                fmt_gutter,
                fmt_mmd,
                fmt_mmd_small,
                doc_layout: None,
                mermaid_cache: HashMap::new(),
                images: HashMap::new(),
                remote_downloads: Arc::new(Mutex::new(HashMap::new())),
                ui_hits: Vec::with_capacity(64),
                preview_hits: Vec::with_capacity(32),
                preview_scrollbar_track: None,
                max_preview_scroll: 0.0,
                max_toc_scroll: 0.0,
                max_tab_scroll: 0.0,
                notify_hwnd,
                notify_msg,
            })
        }
    }

    pub fn resize(&mut self, phys_w: u32, phys_h: u32, dpi: f32) {
        if let Some(ref rt) = self.rt {
            unsafe {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: phys_w.max(1),
                    height: phys_h.max(1),
                });
                rt.SetDpi(dpi, dpi);
            }
        }
    }

    pub fn clear_image_cache(&mut self) {
        self.images.clear();
        self.doc_layout = None;
    }

    fn ensure_target(
        &mut self,
        hwnd: HWND,
        phys_w: u32,
        phys_h: u32,
        dpi: f32,
    ) -> Result<(), String> {
        if self.rt.is_some() {
            return Ok(());
        }
        unsafe {
            // Use SOFTWARE render target so NVIDIA/AMD discrete 3D driver pools (~45 MB) are never loaded!
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: Default::default(),
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: phys_w.max(1),
                    height: phys_h.max(1),
                },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let rt = self
                .d2d_factory
                .CreateHwndRenderTarget(&props, &hwnd_props)
                .map_err(|e| format!("创建 Direct2D HwndRenderTarget 失败：{e}"))?;
            let brush = rt
                .CreateSolidColorBrush(&rgb(0x000000), None)
                .map_err(|e| format!("创建画刷失败：{e}"))?;
            self.images.clear();
            self.rt = Some(rt);
            self.brush = Some(brush);
        }
        Ok(())
    }

    fn tab_width(&self, tab: &TabBarEntry) -> f32 {
        let w = unsafe { measure_single_line_width(&self.dwrite, &self.fmt_ui_bold, &tab.name) };
        (w + if tab.dirty { 52.0 } else { 41.0 }).clamp(92.0, 216.0)
    }

    pub fn reveal_tab(&self, tabs: &[TabBarEntry], width: f32, scroll: f32) -> f32 {
        if width < 100.0 {
            return 0.0;
        }
        let mut x = 0.0;
        for tab in tabs {
            let end = x + self.tab_width(tab) + 4.0;
            if tab.active {
                return scroll.min(x).max(end - width + 50.0);
            }
            x = end;
        }
        0.0
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> Option<UiHit> {
        // Modal/Lightbox hits live in ui_hits at the end (topmost first -> iterate in reverse)
        for z in self.ui_hits.iter().rev() {
            if z.rect.contains(x_dip, y_dip) {
                return Some(z.hit.clone());
            }
        }
        for z in self.preview_hits.iter().rev() {
            if z.rect.contains(x_dip, y_dip) {
                return Some(z.hit.clone());
            }
        }
        None
    }

    pub fn paint(
        &mut self,
        hwnd: HWND,
        phys_w: u32,
        phys_h: u32,
        dpi: f32,
        st: &PaintState<'_>,
    ) -> Result<(), String> {
        self.ensure_target(hwnd, phys_w, phys_h, dpi)?;
        self.harvest_remote_images();

        self.ui_hits.clear();
        self.preview_hits.clear();
        self.preview_scrollbar_track = None;

        let panes = compute_pane_geometry(
            st.width_dip,
            st.height_dip,
            st.view_mode,
            st.toc_visible,
            st.split_ratio,
        );

        // Rebuild cached document layout only if needed
        if let Some(pr) = panes.preview_rect {
            let w_key = (pr.w * 2.0).round() as i32;
            let need_rebuild = match self.doc_layout {
                Some(ref dl) => {
                    dl.doc_rev != st.doc_rev || dl.theme != st.palette.kind || dl.width_key != w_key
                }
                None => true,
            };
            if need_rebuild {
                self.doc_layout = Some(self.build_doc_layout(st.doc, st.doc_rev, st.palette, pr.w));
            }
        }

        let rt = self.rt.as_ref().unwrap().clone();
        let brush = self.brush.as_ref().unwrap().clone();

        unsafe {
            rt.BeginDraw();
            rt.SetTransform(&Matrix3x2::identity());
            rt.Clear(Some(&st.palette.preview_surround_bg));

            // 1. Top Tab Bar
            self.draw_tabbar(&rt, &brush, st);

            // 2. Action Toolbar
            self.draw_toolbar(&rt, &brush, st);

            // 3. Left TOC Sidebar
            if let Some(toc_r) = panes.toc_rect {
                self.draw_toc(&rt, &brush, st, toc_r);
            }

            // 4. Editor Line-Number Gutter
            if let Some(gut_r) = panes.gutter_rect {
                self.draw_gutter(&rt, &brush, st, gut_r);
            }

            // 5. Splitter
            if let Some(sp_r) = panes.splitter_rect {
                let hovered = st.hover_pos.is_some_and(|(hx, hy)| sp_r.contains(hx, hy));
                if hovered {
                    fill_rect(&rt, &brush, sp_r, st.palette.accent_soft);
                } else {
                    fill_rect(&rt, &brush, sp_r, st.palette.toolbar_bg);
                }
                draw_line(
                    &rt,
                    &brush,
                    sp_r.x,
                    sp_r.y,
                    sp_r.x,
                    sp_r.y + sp_r.h,
                    1.0,
                    if hovered {
                        st.palette.accent
                    } else {
                        st.palette.chrome_border
                    },
                );
                self.ui_hits.push(HitZone {
                    rect: FRect {
                        x: sp_r.x - 3.0,
                        y: sp_r.y,
                        w: sp_r.w + 6.0,
                        h: sp_r.h,
                    },
                    hit: UiHit::Splitter,
                });
            }

            // 6. Markdown Preview Pane
            if let Some(pr) = panes.preview_rect {
                self.draw_preview_pane(&rt, &brush, st, pr);
            }

            // 7. Bottom Status Bar
            self.draw_statusbar(&rt, &brush, st);

            // 8. Overlays (Modal / Lightbox / Toast)
            if let Some(upd) = st.update_modal {
                // Block clicks behind modal
                self.ui_hits.clear();
                self.preview_hits.clear();
                self.draw_update_modal(&rt, &brush, st, upd);
            } else if let Some(lb) = st.lightbox {
                self.ui_hits.clear();
                self.preview_hits.clear();
                self.draw_lightbox(&rt, &brush, st, lb);
            }

            if let Some((msg, is_err)) = st.toast {
                self.draw_toast(&rt, &brush, st, msg, is_err);
            }

            if rt.EndDraw(None, None).is_err() {
                // D2DERR_RECREATE_TARGET: drop target so next WM_PAINT recreates cleanly
                self.rt = None;
                self.brush = None;
                self.images.clear();
            }
        }

        Ok(())
    }

    // ==================== Chrome Drawing ====================

    unsafe fn draw_tabbar(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
    ) {
        let pal = st.palette;
        let bar = FRect {
            x: 0.0,
            y: 0.0,
            w: st.width_dip,
            h: TABBAR_H,
        };
        fill_rect(rt, brush, bar, pal.tabbar_bg);
        draw_line(
            rt,
            brush,
            0.0,
            TABBAR_H - 0.5,
            st.width_dip,
            TABBAR_H - 0.5,
            1.0,
            pal.chrome_border,
        );

        let add_area_w = 36.0;
        let list_clip = FRect {
            x: 6.0,
            y: 0.0,
            w: (st.width_dip - add_area_w - 10.0).max(40.0),
            h: TABBAR_H,
        };
        rt.PushAxisAlignedClip(&list_clip.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        let mut cur_x = 8.0 - st.tab_scroll_x;
        let mut total_tabs_w = 8.0f32;
        for tab in st.tabs {
            let tab_w = self.tab_width(tab);
            total_tabs_w += tab_w + 4.0;
            let tr = FRect {
                x: cur_x,
                y: 4.0,
                w: tab_w,
                h: TABBAR_H - 4.0,
            };
            cur_x += tab_w + 4.0;

            if tr.x + tr.w < list_clip.x || tr.x > list_clip.x + list_clip.w {
                continue;
            }

            let hovered = st
                .hover_pos
                .is_some_and(|(hx, hy)| tr.contains(hx, hy) && list_clip.contains(hx, hy));

            if tab.active {
                fill_round_rect(
                    rt,
                    brush,
                    FRect {
                        x: tr.x,
                        y: tr.y,
                        w: tr.w,
                        h: tr.h + 4.0,
                    },
                    6.0,
                    pal.tab_active_bg,
                );
                stroke_round_rect(
                    rt,
                    brush,
                    FRect {
                        x: tr.x,
                        y: tr.y,
                        w: tr.w,
                        h: tr.h + 5.0,
                    },
                    6.0,
                    1.0,
                    pal.chrome_border,
                );
                // Active top accent bar
                fill_rect(
                    rt,
                    brush,
                    FRect {
                        x: tr.x + 2.0,
                        y: tr.y,
                        w: tr.w - 4.0,
                        h: 2.5,
                    },
                    pal.accent,
                );
            } else if hovered {
                fill_round_rect(rt, brush, tr, 6.0, pal.tab_hover_bg);
            }

            let mut label_x = tr.x + 10.0;
            if tab.dirty {
                fill_ellipse(
                    rt,
                    brush,
                    label_x + 3.0,
                    tr.y + tr.h * 0.5,
                    3.5,
                    3.5,
                    pal.dirty_dot,
                );
                label_x += 11.0;
            }

            let close_r = FRect {
                x: tr.x + tr.w - 22.0,
                y: tr.y + 6.0,
                w: 17.0,
                h: 17.0,
            };
            let label_w = (close_r.x - label_x - 4.0).max(20.0);
            draw_clipped_text(
                rt,
                brush,
                if tab.active {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                },
                &tab.name,
                FRect {
                    x: label_x,
                    y: tr.y + 6.0,
                    w: label_w,
                    h: 18.0,
                },
                if tab.active {
                    pal.ui_text
                } else {
                    pal.ui_muted
                },
            );

            let close_hover = st
                .hover_pos
                .is_some_and(|(hx, hy)| close_r.contains(hx, hy) && list_clip.contains(hx, hy));
            if close_hover {
                fill_round_rect(rt, brush, close_r, 4.0, pal.btn_hover);
            }
            // Crisp vector 'X'
            let cx = close_r.x + close_r.w * 0.5;
            let cy = close_r.y + close_r.h * 0.5;
            let c_col = if close_hover {
                pal.ui_text
            } else {
                pal.ui_muted
            };
            draw_line(
                rt,
                brush,
                cx - 3.5,
                cy - 3.5,
                cx + 3.5,
                cy + 3.5,
                1.3,
                c_col,
            );
            draw_line(
                rt,
                brush,
                cx + 3.5,
                cy - 3.5,
                cx - 3.5,
                cy + 3.5,
                1.3,
                c_col,
            );

            // Register hit zones clipped to visible list area
            let vis_left = tr.x.max(list_clip.x);
            let vis_right = (tr.x + tr.w).min(list_clip.x + list_clip.w);
            if vis_right > vis_left {
                self.ui_hits.push(HitZone {
                    rect: FRect {
                        x: vis_left,
                        y: tr.y,
                        w: vis_right - vis_left,
                        h: tr.h,
                    },
                    hit: UiHit::TabSelect(tab.id),
                });
            }
            if close_r.x >= list_clip.x && close_r.x + close_r.w <= list_clip.x + list_clip.w {
                self.ui_hits.push(HitZone {
                    rect: close_r,
                    hit: UiHit::TabClose(tab.id),
                });
            }
        }
        self.max_tab_scroll = (total_tabs_w - list_clip.w).max(0.0);
        rt.PopAxisAlignedClip();

        // '+' new tab button positioned right after last visible tab (clamped to right edge)
        let add_x =
            (8.0 + total_tabs_w - st.tab_scroll_x).clamp(8.0, (st.width_dip - 34.0).max(8.0));
        let add_r = FRect {
            x: add_x,
            y: 5.0,
            w: 25.0,
            h: 25.0,
        };
        let add_hover = st.hover_pos.is_some_and(|(hx, hy)| add_r.contains(hx, hy));
        if add_hover {
            fill_round_rect(rt, brush, add_r, 5.0, pal.btn_hover);
        }
        let acx = add_r.x + add_r.w * 0.5;
        let acy = add_r.y + add_r.h * 0.5;
        draw_line(rt, brush, acx - 5.0, acy, acx + 5.0, acy, 1.5, pal.ui_text);
        draw_line(rt, brush, acx, acy - 5.0, acx, acy + 5.0, 1.5, pal.ui_text);
        self.ui_hits.push(HitZone {
            rect: add_r,
            hit: UiHit::TabAdd,
        });
    }

    unsafe fn draw_toolbar(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
    ) {
        let pal = st.palette;
        let y0 = TABBAR_H;
        fill_rect(
            rt,
            brush,
            FRect {
                x: 0.0,
                y: y0,
                w: st.width_dip,
                h: TOOLBAR_H,
            },
            pal.toolbar_bg,
        );
        draw_line(
            rt,
            brush,
            0.0,
            y0 + TOOLBAR_H - 0.5,
            st.width_dip,
            y0 + TOOLBAR_H - 0.5,
            1.0,
            pal.chrome_border,
        );

        let btn_y = y0 + 6.0;
        let btn_h = 28.0;
        let mut x = 10.0;

        // Brand badge
        let badge_r = FRect {
            x,
            y: y0 + 9.0,
            w: 22.0,
            h: 22.0,
        };
        fill_round_rect(rt, brush, badge_r, 6.0, pal.accent);
        draw_centered_text(rt, brush, &self.fmt_ui_bold, "M", badge_r, rgb(0xFFFFFF));
        x += 28.0;
        draw_clipped_text(
            rt,
            brush,
            &self.fmt_ui_bold,
            "MarkLite",
            FRect {
                x,
                y: y0 + 11.0,
                w: 58.0,
                h: 20.0,
            },
            pal.ui_text,
        );
        x += 62.0;
        draw_line(
            rt,
            brush,
            x,
            y0 + 11.0,
            x,
            y0 + 29.0,
            1.0,
            pal.chrome_border,
        );
        x += 8.0;

        // Left action buttons
        x = self.draw_tb_btn(
            rt,
            brush,
            st,
            x,
            btn_y,
            44.0,
            btn_h,
            "新建",
            false,
            UiHit::BtnNew,
        );
        x = self.draw_tb_btn(
            rt,
            brush,
            st,
            x,
            btn_y,
            44.0,
            btn_h,
            "打开",
            false,
            UiHit::BtnOpen,
        );
        x -= 3.0;
        x = self.draw_tb_btn(
            rt,
            brush,
            st,
            x,
            btn_y,
            20.0,
            btn_h,
            "▾",
            false,
            UiHit::BtnRecent,
        );
        x += 2.0;
        x = self.draw_tb_btn(
            rt,
            brush,
            st,
            x,
            btn_y,
            44.0,
            btn_h,
            "保存",
            false,
            UiHit::BtnSave,
        );
        let _ = self.draw_tb_btn(
            rt,
            brush,
            st,
            x,
            btn_y,
            52.0,
            btn_h,
            "另存为",
            false,
            UiHit::BtnSaveAs,
        );

        // Right update button
        let upd_text = if st.has_update_badge {
            "发现新版本"
        } else {
            &format!("检查更新 v{}", st.version)
        };
        let upd_w = measure_single_line_width(&self.dwrite, &self.fmt_ui, upd_text)
            + if st.has_update_badge { 28.0 } else { 20.0 };
        let upd_r = FRect {
            x: (st.width_dip - upd_w - 10.0).max(460.0),
            y: btn_y,
            w: upd_w,
            h: btn_h,
        };
        let upd_hover = st.hover_pos.is_some_and(|(hx, hy)| upd_r.contains(hx, hy));
        fill_round_rect(
            rt,
            brush,
            upd_r,
            6.0,
            if upd_hover {
                pal.btn_hover
            } else {
                pal.seg_active_bg
            },
        );
        stroke_round_rect(rt, brush, upd_r, 6.0, 1.0, pal.chrome_border);
        if st.has_update_badge {
            fill_ellipse(
                rt,
                brush,
                upd_r.x + 11.0,
                upd_r.y + btn_h * 0.5,
                3.5,
                3.5,
                pal.update_green,
            );
            draw_centered_text(
                rt,
                brush,
                &self.fmt_ui_bold,
                upd_text,
                FRect {
                    x: upd_r.x + 14.0,
                    y: upd_r.y,
                    w: upd_r.w - 16.0,
                    h: upd_r.h,
                },
                pal.update_green,
            );
        } else {
            draw_centered_text(rt, brush, &self.fmt_ui, upd_text, upd_r, pal.ui_text);
        }
        self.ui_hits.push(HitZone {
            rect: upd_r,
            hit: UiHit::BtnUpdate,
        });

        // Center controls: [目录]  [同屏|预览|编辑]  [GitHub|纸质]
        let center_total_w = 46.0 + 8.0 + 132.0 + 8.0 + 106.0;
        let mut cx = ((st.width_dip - center_total_w) * 0.5).max(348.0);
        if cx + center_total_w + 8.0 > upd_r.x {
            cx = (upd_r.x - center_total_w - 8.0).max(320.0);
        }

        cx = self.draw_tb_btn(
            rt,
            brush,
            st,
            cx,
            btn_y,
            46.0,
            btn_h,
            "目录",
            st.toc_visible,
            UiHit::BtnToc,
        );
        cx += 4.0;

        // View mode segmented control
        let seg1 = FRect {
            x: cx,
            y: btn_y + 1.0,
            w: 132.0,
            h: 26.0,
        };
        fill_round_rect(rt, brush, seg1, 6.0, pal.seg_track_bg);
        stroke_round_rect(rt, brush, seg1, 6.0, 1.0, pal.chrome_border);
        let modes = [
            ("同屏", ViewMode::Split),
            ("预览", ViewMode::Preview),
            ("编辑", ViewMode::Edit),
        ];
        for (i, (lbl, m)) in modes.iter().enumerate() {
            let item_r = FRect {
                x: seg1.x + 2.0 + i as f32 * 43.0,
                y: seg1.y + 2.0,
                w: 42.0,
                h: 22.0,
            };
            let active = st.view_mode == *m;
            if active {
                fill_round_rect(rt, brush, item_r, 4.5, pal.seg_active_bg);
            }
            draw_centered_text(
                rt,
                brush,
                if active {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                },
                lbl,
                item_r,
                if active { pal.accent } else { pal.ui_muted },
            );
            self.ui_hits.push(HitZone {
                rect: item_r,
                hit: UiHit::ViewMode(*m),
            });
        }
        cx += 132.0 + 8.0;

        // Theme segmented control
        let seg2 = FRect {
            x: cx,
            y: btn_y + 1.0,
            w: 112.0,
            h: 26.0,
        };
        fill_round_rect(rt, brush, seg2, 6.0, pal.seg_track_bg);
        stroke_round_rect(rt, brush, seg2, 6.0, 1.0, pal.chrome_border);
        let themes = [("GitHub", ThemeKind::GitHub), ("纸质", ThemeKind::Paper)];
        for (i, (lbl, tk)) in themes.iter().enumerate() {
            let item_r = FRect {
                x: seg2.x + 2.0 + i as f32 * 54.0,
                y: seg2.y + 2.0,
                w: 54.0,
                h: 22.0,
            };
            let active = pal.kind == *tk;
            if active {
                fill_round_rect(rt, brush, item_r, 4.5, pal.seg_active_bg);
            }
            draw_centered_text(
                rt,
                brush,
                if active {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                },
                lbl,
                item_r,
                if active { pal.accent } else { pal.ui_muted },
            );
            self.ui_hits.push(HitZone {
                rect: item_r,
                hit: UiHit::Theme(*tk),
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_tb_btn(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        label: &str,
        active: bool,
        hit: UiHit,
    ) -> f32 {
        let r = FRect { x, y, w, h };
        let hovered = st.hover_pos.is_some_and(|(hx, hy)| r.contains(hx, hy));
        if active {
            fill_round_rect(rt, brush, r, 6.0, st.palette.accent_soft);
            stroke_round_rect(rt, brush, r, 6.0, 1.0, st.palette.accent);
        } else if hovered {
            fill_round_rect(rt, brush, r, 6.0, st.palette.btn_hover);
        }
        draw_centered_text(
            rt,
            brush,
            if active {
                &self.fmt_ui_bold
            } else {
                &self.fmt_ui
            },
            label,
            r,
            if active {
                st.palette.accent
            } else {
                st.palette.ui_text
            },
        );
        self.ui_hits.push(HitZone { rect: r, hit });
        x + w + 4.0
    }

    unsafe fn draw_toc(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        rect: FRect,
    ) {
        let pal = st.palette;
        fill_rect(rt, brush, rect, pal.toc_bg);
        draw_line(
            rt,
            brush,
            rect.x + rect.w - 0.5,
            rect.y,
            rect.x + rect.w - 0.5,
            rect.y + rect.h,
            1.0,
            pal.chrome_border,
        );

        let hdr_h = 32.0;
        draw_clipped_text(
            rt,
            brush,
            &self.fmt_ui_bold,
            &format!("文档目录 ({})", st.doc.toc.len()),
            FRect {
                x: rect.x + 12.0,
                y: rect.y + 8.0,
                w: rect.w - 24.0,
                h: 18.0,
            },
            pal.ui_muted,
        );
        draw_line(
            rt,
            brush,
            rect.x,
            rect.y + hdr_h,
            rect.x + rect.w,
            rect.y + hdr_h,
            1.0,
            pal.chrome_border,
        );

        let list_r = FRect {
            x: rect.x,
            y: rect.y + hdr_h + 1.0,
            w: rect.w - 1.0,
            h: (rect.h - hdr_h - 1.0).max(10.0),
        };
        rt.PushAxisAlignedClip(&list_r.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        if st.doc.toc.is_empty() {
            draw_clipped_text(
                rt,
                brush,
                &self.fmt_ui_small,
                "当前文档暂无 # 标题",
                FRect {
                    x: list_r.x + 12.0,
                    y: list_r.y + 14.0,
                    w: list_r.w - 24.0,
                    h: 24.0,
                },
                pal.ui_muted,
            );
            self.max_toc_scroll = 0.0;
            rt.PopAxisAlignedClip();
            return;
        }

        // Determine active TOC index from current preview scroll
        let mut active_idx = 0usize;
        if let Some(ref dl) = self.doc_layout {
            let probe = st.preview_scroll_y + 36.0;
            for (idx, item) in st.doc.toc.iter().enumerate() {
                if let Some(&hy) = dl.heading_offsets.get(&item.id) {
                    if hy <= probe {
                        active_idx = idx;
                    }
                }
            }
        }

        let row_h = 27.0f32;
        let total_h = st.doc.toc.len() as f32 * row_h + 12.0;
        self.max_toc_scroll = (total_h - list_r.h).max(0.0);

        for (idx, item) in st.doc.toc.iter().enumerate() {
            let iy = list_r.y + 6.0 + idx as f32 * row_h - st.toc_scroll_y;
            if iy + row_h < list_r.y || iy > list_r.y + list_r.h {
                continue;
            }
            let item_r = FRect {
                x: list_r.x + 5.0,
                y: iy,
                w: list_r.w - 10.0,
                h: row_h - 2.0,
            };
            let is_active = idx == active_idx;
            let hovered = st
                .hover_pos
                .is_some_and(|(hx, hy)| item_r.contains(hx, hy) && list_r.contains(hx, hy));

            if is_active {
                fill_round_rect(rt, brush, item_r, 4.0, pal.accent_soft);
                fill_rect(
                    rt,
                    brush,
                    FRect {
                        x: item_r.x,
                        y: item_r.y + 3.0,
                        w: 2.5,
                        h: item_r.h - 6.0,
                    },
                    pal.accent,
                );
            } else if hovered {
                fill_round_rect(rt, brush, item_r, 4.0, pal.btn_hover);
            }

            let indent = ((item.level.saturating_sub(1)) as f32 * 11.0).min(48.0);
            draw_clipped_text(
                rt,
                brush,
                if is_active || item.level == 1 {
                    &self.fmt_ui_bold
                } else {
                    &self.fmt_ui
                },
                &item.text,
                FRect {
                    x: item_r.x + 8.0 + indent,
                    y: item_r.y + 4.0,
                    w: (item_r.w - 14.0 - indent).max(20.0),
                    h: 18.0,
                },
                if is_active {
                    pal.accent
                } else if item.level <= 2 {
                    pal.ui_text
                } else {
                    pal.ui_muted
                },
            );

            let vis_top = item_r.y.max(list_r.y);
            let vis_bot = (item_r.y + item_r.h).min(list_r.y + list_r.h);
            if vis_bot > vis_top {
                self.ui_hits.push(HitZone {
                    rect: FRect {
                        x: item_r.x,
                        y: vis_top,
                        w: item_r.w,
                        h: vis_bot - vis_top,
                    },
                    hit: UiHit::TocItem(idx),
                });
            }
        }

        rt.PopAxisAlignedClip();
    }

    unsafe fn draw_gutter(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        rect: FRect,
    ) {
        let pal = st.palette;
        fill_rect(rt, brush, rect, pal.gutter_bg);
        draw_line(
            rt,
            brush,
            rect.x + rect.w - 0.5,
            rect.y,
            rect.x + rect.w - 0.5,
            rect.y + rect.h,
            1.0,
            pal.chrome_border,
        );

        rt.PushAxisAlignedClip(&rect.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        let lh = st.editor_line_height_dip.max(15.0);
        let visible_rows = (rect.h / lh).ceil() as usize + 1;
        let first = st.editor_first_line.max(1);
        let max_line = st.editor_line_count.max(1);

        for i in 0..visible_rows {
            let line_no = first + i;
            if line_no > max_line {
                break;
            }
            let y = rect.y + 10.0 + i as f32 * lh;
            let s = line_no.to_string();
            let col = if line_no == st.cursor_line {
                pal.accent
            } else {
                pal.gutter_text
            };
            draw_clipped_text(
                rt,
                brush,
                &self.fmt_gutter,
                &s,
                FRect {
                    x: rect.x + 2.0,
                    y,
                    w: rect.w - 10.0,
                    h: lh + 2.0,
                },
                col,
            );
        }
        rt.PopAxisAlignedClip();
    }

    unsafe fn draw_statusbar(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
    ) {
        let pal = st.palette;
        let y0 = st.height_dip - STATUSBAR_H;
        fill_rect(
            rt,
            brush,
            FRect {
                x: 0.0,
                y: y0,
                w: st.width_dip,
                h: STATUSBAR_H,
            },
            pal.toolbar_bg,
        );
        draw_line(
            rt,
            brush,
            0.0,
            y0 + 0.5,
            st.width_dip,
            y0 + 0.5,
            1.0,
            pal.chrome_border,
        );

        draw_clipped_text(
            rt,
            brush,
            &self.fmt_ui_small,
            st.status_path,
            FRect {
                x: 12.0,
                y: y0 + 4.0,
                w: (st.width_dip * 0.52).max(120.0),
                h: 18.0,
            },
            pal.ui_muted,
        );

        let right_info = format!(
            "第 {} 行, 第 {} 列   |   {} 行 · {} 字   |   {}",
            st.cursor_line,
            st.cursor_col,
            st.doc.line_count,
            st.doc.word_count,
            pal.kind.label()
        );
        let rw = measure_single_line_width(&self.dwrite, &self.fmt_ui_small, &right_info) + 8.0;
        draw_clipped_text(
            rt,
            brush,
            &self.fmt_ui_small,
            &right_info,
            FRect {
                x: (st.width_dip - rw - 12.0).max(200.0),
                y: y0 + 4.0,
                w: rw + 4.0,
                h: 18.0,
            },
            pal.ui_muted,
        );
    }

    // ==================== Markdown Preview Layout Builder ====================

    fn build_doc_layout(
        &mut self,
        doc: &ParsedDoc,
        doc_rev: u64,
        pal: &Palette,
        pane_w: f32,
    ) -> DocLayout {
        let outer_pad_x = if pal.is_paper_sheet { 26.0 } else { 32.0 };
        let max_measure = if pal.is_paper_sheet { 800.0 } else { 850.0 };
        let card_w = (pane_w - outer_pad_x * 2.0 - 10.0)
            .min(max_measure)
            .max(140.0);
        let card_x = ((pane_w - 10.0 - card_w) * 0.5).max(12.0);
        let inner_pad = if pal.is_paper_sheet { 42.0 } else { 6.0 };
        let content_x = card_x + inner_pad;
        let content_w = (card_w - inner_pad * 2.0).max(100.0);

        let mut items: Vec<LayoutItem> = Vec::with_capacity(doc.blocks.len() * 3);
        let mut heading_offsets: HashMap<String, f32> = HashMap::new();
        let mut line_anchors: Vec<(usize, f32)> = Vec::with_capacity(doc.blocks.len());

        let mut cur_y = if pal.is_paper_sheet {
            34.0 + 36.0
        } else {
            24.0
        };

        for block in &doc.blocks {
            line_anchors.push((block.line(), cur_y));
            self.layout_block(
                block,
                pal,
                content_x,
                content_w,
                &mut cur_y,
                &mut items,
                &mut heading_offsets,
            );
        }

        let bottom_end = if pal.is_paper_sheet {
            let sheet_top = 24.0;
            let sheet_h = (cur_y + 34.0 - sheet_top).max(240.0);
            let sheet_rect = FRect {
                x: card_x,
                y: sheet_top,
                w: card_w,
                h: sheet_h,
            };
            // Prepend soft double shadow + warm paper sheet behind all items
            let mut bg_items = vec![
                LayoutItem::FillRound {
                    rect: FRect {
                        x: sheet_rect.x + 2.0,
                        y: sheet_rect.y + 5.0,
                        w: sheet_rect.w,
                        h: sheet_rect.h,
                    },
                    radius: 4.0,
                    color: rgba(0x3A2A18, 0.07),
                },
                LayoutItem::FillRound {
                    rect: FRect {
                        x: sheet_rect.x + 1.0,
                        y: sheet_rect.y + 2.0,
                        w: sheet_rect.w,
                        h: sheet_rect.h,
                    },
                    radius: 4.0,
                    color: rgba(0x3A2A18, 0.04),
                },
                LayoutItem::FillRound {
                    rect: sheet_rect,
                    radius: 4.0,
                    color: pal.preview_page_bg,
                },
                LayoutItem::StrokeRound {
                    rect: sheet_rect,
                    radius: 4.0,
                    width: 1.0,
                    color: pal.preview_page_border,
                },
            ];
            bg_items.append(&mut items);
            items = bg_items;
            sheet_top + sheet_h + 36.0
        } else {
            cur_y + 44.0
        };

        DocLayout {
            doc_rev,
            theme: pal.kind,
            width_key: (pane_w * 2.0).round() as i32,
            content_x,
            content_w,
            total_height: bottom_end,
            heading_offsets,
            line_anchors,
            items,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_block(
        &mut self,
        block: &MdBlock,
        pal: &Palette,
        x: f32,
        w: f32,
        cur_y: &mut f32,
        items: &mut Vec<LayoutItem>,
        heading_offsets: &mut HashMap<String, f32>,
    ) {
        match block {
            MdBlock::Heading {
                level, id, spans, ..
            } => {
                *cur_y += if *level <= 2 { 10.0 } else { 6.0 };
                heading_offsets.insert(id.clone(), *cur_y);
                let scale = match level {
                    1 => 1.9,
                    2 => 1.46,
                    3 => 1.22,
                    4 => 1.06,
                    5 => 0.95,
                    _ => 0.9,
                };
                let font_size = pal.body_font_size * scale;
                let center = pal.is_paper_sheet && *level == 1;
                if let Some((tl, th, pills, links)) = build_rich_text_layout(
                    &self.dwrite,
                    spans,
                    pal.body_font,
                    pal.mono_font,
                    font_size,
                    w,
                    true,
                    center,
                ) {
                    for p in pills {
                        items.push(LayoutItem::FillRound {
                            rect: FRect {
                                x: x + p.x - 2.0,
                                y: *cur_y + p.y,
                                w: p.w + 4.0,
                                h: p.h,
                            },
                            radius: 4.0,
                            color: pal.md_inline_code_bg,
                        });
                    }
                    items.push(LayoutItem::Text {
                        x,
                        y: *cur_y,
                        h: th,
                        layout: tl,
                        color: if *level == 6 {
                            pal.md_muted
                        } else {
                            pal.md_heading
                        },
                    });
                    for (lr, url) in links {
                        items.push(LayoutItem::LinkZone {
                            rect: FRect {
                                x: x + lr.x,
                                y: *cur_y + lr.y,
                                w: lr.w,
                                h: lr.h,
                            },
                            url,
                        });
                    }
                    *cur_y += th + 6.0;
                }
                if *level <= 2 {
                    items.push(LayoutItem::Line {
                        x1: x,
                        y1: *cur_y,
                        x2: x + w,
                        y2: *cur_y,
                        width: 1.0,
                        color: pal.md_rule,
                    });
                    if pal.is_paper_sheet && *level == 1 {
                        items.push(LayoutItem::Line {
                            x1: x,
                            y1: *cur_y + 3.0,
                            x2: x + w,
                            y2: *cur_y + 3.0,
                            width: 1.0,
                            color: pal.md_rule,
                        });
                        *cur_y += 4.0;
                    }
                    *cur_y += 8.0;
                }
                *cur_y += 6.0;
            }

            MdBlock::Paragraph { spans, .. } => {
                if let Some((tl, th, pills, links)) = build_rich_text_layout(
                    &self.dwrite,
                    spans,
                    pal.body_font,
                    pal.mono_font,
                    pal.body_font_size,
                    w,
                    false,
                    false,
                ) {
                    for p in pills {
                        items.push(LayoutItem::FillRound {
                            rect: FRect {
                                x: x + p.x - 2.0,
                                y: *cur_y + p.y,
                                w: p.w + 4.0,
                                h: p.h,
                            },
                            radius: 4.0,
                            color: pal.md_inline_code_bg,
                        });
                    }
                    items.push(LayoutItem::Text {
                        x,
                        y: *cur_y,
                        h: th,
                        layout: tl,
                        color: pal.md_text,
                    });
                    for (lr, url) in links {
                        items.push(LayoutItem::LinkZone {
                            rect: FRect {
                                x: x + lr.x,
                                y: *cur_y + lr.y,
                                w: lr.w,
                                h: lr.h,
                            },
                            url,
                        });
                    }
                    *cur_y += th + 13.0;
                }
            }

            MdBlock::CodeBlock { lang, code, .. } => {
                let pad_x = 14.0;
                let pad_y = 13.0;
                let inner_w = (w - pad_x * 2.0).max(60.0);
                let code_spans = [InlineSpan::plain(if code.is_empty() { " " } else { code })];
                if let Some((tl, th, _, _)) = build_rich_text_layout(
                    &self.dwrite,
                    &code_spans,
                    pal.mono_font,
                    pal.mono_font,
                    13.0,
                    inner_w,
                    false,
                    false,
                ) {
                    let top_extra = if !lang.is_empty() { 18.0 } else { 0.0 };
                    let box_h = th + pad_y * 2.0 + top_extra;
                    let box_r = FRect {
                        x,
                        y: *cur_y,
                        w,
                        h: box_h,
                    };
                    items.push(LayoutItem::FillRound {
                        rect: box_r,
                        radius: 6.0,
                        color: pal.md_code_bg,
                    });
                    items.push(LayoutItem::StrokeRound {
                        rect: box_r,
                        radius: 6.0,
                        width: 1.0,
                        color: pal.md_code_border,
                    });
                    if !lang.is_empty() {
                        let lang_spans = [InlineSpan::plain(lang.as_str())];
                        if let Some((ltl, lth, _, _)) = build_rich_text_layout(
                            &self.dwrite,
                            &lang_spans,
                            pal.mono_font,
                            pal.mono_font,
                            11.0,
                            140.0,
                            true,
                            false,
                        ) {
                            items.push(LayoutItem::Text {
                                x: x + pad_x,
                                y: *cur_y + 7.0,
                                h: lth,
                                layout: ltl,
                                color: pal.md_muted,
                            });
                        }
                    }
                    items.push(LayoutItem::CopyButton {
                        rect: FRect {
                            x: x + w - 52.0,
                            y: *cur_y + 7.0,
                            w: 44.0,
                            h: 21.0,
                        },
                        code: code.clone(),
                    });
                    items.push(LayoutItem::Text {
                        x: x + pad_x,
                        y: *cur_y + pad_y + top_extra,
                        h: th,
                        layout: tl,
                        color: pal.md_text,
                    });
                    *cur_y += box_h + 15.0;
                }
            }

            MdBlock::Mermaid { code, .. } => {
                let hash = hash_str_u64(code);
                let scene = self
                    .mermaid_cache
                    .entry(hash)
                    .or_insert_with(|| Arc::new(layout_mermaid(code)))
                    .clone();
                if self.mermaid_cache.len() > 48 {
                    self.mermaid_cache.clear();
                }

                let scale = if scene.width > w - 24.0 && scene.width > 1.0 {
                    ((w - 24.0) / scene.width).clamp(0.35, 1.0)
                } else {
                    1.0
                };
                let box_h = (scene.height * scale + 24.0).max(64.0);
                let box_r = FRect {
                    x,
                    y: *cur_y,
                    w,
                    h: box_h,
                };
                items.push(LayoutItem::Mermaid { rect: box_r, scene });
                *cur_y += box_h + 16.0;
            }

            MdBlock::BlockQuote { alert, blocks, .. } => {
                let (bg_col, bar_col) = match alert {
                    Some(AlertKind::Note) => (rgb(0xF0F7FF), rgb(0x0969DA)),
                    Some(AlertKind::Tip) => (rgb(0xF0FDF4), rgb(0x1A7F37)),
                    Some(AlertKind::Important) => (rgb(0xF6F2FF), rgb(0x8250DF)),
                    Some(AlertKind::Warning) => (rgb(0xFFF8E6), rgb(0x9A6700)),
                    Some(AlertKind::Caution) => (rgb(0xFFF0F1), rgb(0xCF222E)),
                    None => (pal.md_quote_bg, pal.md_quote_bar),
                };

                let start_y = *cur_y;
                let bg_slot = items.len();
                items.push(LayoutItem::FillRound {
                    rect: FRect {
                        x,
                        y: start_y,
                        w,
                        h: 10.0,
                    },
                    radius: 5.0,
                    color: bg_col,
                });
                let bar_slot = items.len();
                items.push(LayoutItem::FillRect {
                    rect: FRect {
                        x,
                        y: start_y,
                        w: 4.0,
                        h: 10.0,
                    },
                    color: bar_col,
                });

                *cur_y += 10.0;
                let inner_x = x + 16.0;
                let inner_w = (w - 28.0).max(60.0);

                if let Some(ak) = alert {
                    let title_spans = [InlineSpan::plain(ak.title())];
                    if let Some((tl, th, _, _)) = build_rich_text_layout(
                        &self.dwrite,
                        &title_spans,
                        "Microsoft YaHei UI",
                        pal.mono_font,
                        12.8,
                        inner_w,
                        true,
                        false,
                    ) {
                        items.push(LayoutItem::Text {
                            x: inner_x,
                            y: *cur_y,
                            h: th,
                            layout: tl,
                            color: bar_col,
                        });
                        *cur_y += th + 5.0;
                    }
                }

                for child in blocks {
                    self.layout_block(child, pal, inner_x, inner_w, cur_y, items, heading_offsets);
                }

                let end_y = (*cur_y - 3.0).max(start_y + 26.0);
                let total_h = end_y - start_y;
                if let LayoutItem::FillRound { ref mut rect, .. } = items[bg_slot] {
                    rect.h = total_h;
                }
                if let LayoutItem::FillRect { ref mut rect, .. } = items[bar_slot] {
                    rect.h = total_h;
                }
                *cur_y = end_y + 14.0;
            }

            MdBlock::List {
                ordered_start,
                items: list_items,
                ..
            } => {
                for (i, li) in list_items.iter().enumerate() {
                    let item_top = *cur_y;
                    let indent = 24.0;
                    if let Some(checked) = li.checked {
                        items.push(LayoutItem::Checkbox {
                            rect: FRect {
                                x: x + 4.0,
                                y: item_top + 4.0,
                                w: 14.0,
                                h: 14.0,
                            },
                            checked,
                        });
                    } else if let Some(start_n) = ordered_start {
                        let num_txt = format!("{}.", *start_n + i as u64);
                        let sp = [InlineSpan::plain(num_txt)];
                        if let Some((tl, th, _, _)) = build_rich_text_layout(
                            &self.dwrite,
                            &sp,
                            pal.body_font,
                            pal.mono_font,
                            pal.body_font_size,
                            24.0,
                            false,
                            false,
                        ) {
                            items.push(LayoutItem::Text {
                                x,
                                y: item_top,
                                h: th,
                                layout: tl,
                                color: pal.md_muted,
                            });
                        }
                    } else {
                        items.push(LayoutItem::FillRound {
                            rect: FRect {
                                x: x + 8.0,
                                y: item_top + 9.0,
                                w: 5.0,
                                h: 5.0,
                            },
                            radius: 2.5,
                            color: pal.md_muted,
                        });
                    }

                    let before_y = *cur_y;
                    for (bi, b) in li.blocks.iter().enumerate() {
                        self.layout_block(
                            b,
                            pal,
                            x + indent,
                            (w - indent).max(60.0),
                            cur_y,
                            items,
                            heading_offsets,
                        );
                        // Tighten spacing between list siblings
                        if bi + 1 == li.blocks.len() && *cur_y > before_y + 8.0 {
                            *cur_y -= 7.0;
                        }
                    }
                }
                *cur_y += 8.0;
            }

            MdBlock::Table {
                alignments,
                headers,
                rows,
                ..
            } => {
                let cols = headers
                    .len()
                    .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
                if cols == 0 {
                    return;
                }
                let col_w = (w / cols as f32).max(52.0);
                let table_w = (col_w * cols as f32).min(w);
                let cell_pad_x = 10.0;
                let cell_pad_y = 7.0;

                // Helper closure for one table row
                let mut draw_row = |cells: &[Vec<InlineSpan>],
                                    is_header: bool,
                                    row_idx: usize,
                                    y_pos: &mut f32| {
                    let mut cell_layouts = Vec::with_capacity(cols);
                    let mut row_h = 30.0f32;
                    for c in 0..cols {
                        let spans = cells.get(c).map(|v| v.as_slice()).unwrap_or(&[]);
                        let align = alignments.get(c).copied().unwrap_or(ColAlign::Left);
                        let tl_opt = build_aligned_cell_layout(
                            &self.dwrite,
                            spans,
                            pal.body_font,
                            pal.mono_font,
                            pal.body_font_size * 0.94,
                            (col_w - cell_pad_x * 2.0).max(24.0),
                            is_header,
                            align,
                        );
                        if let Some((_, th)) = &tl_opt {
                            row_h = row_h.max(*th + cell_pad_y * 2.0);
                        }
                        cell_layouts.push(tl_opt);
                    }

                    let row_rect = FRect {
                        x,
                        y: *y_pos,
                        w: table_w,
                        h: row_h,
                    };
                    if is_header {
                        items.push(LayoutItem::FillRect {
                            rect: row_rect,
                            color: pal.md_table_header_bg,
                        });
                    } else if row_idx % 2 == 1 {
                        items.push(LayoutItem::FillRect {
                            rect: row_rect,
                            color: pal.md_table_alt_bg,
                        });
                    }

                    for (c, tl_opt) in cell_layouts.into_iter().enumerate() {
                        let cx = x + c as f32 * col_w;
                        items.push(LayoutItem::StrokeRound {
                            rect: FRect {
                                x: cx,
                                y: *y_pos,
                                w: col_w,
                                h: row_h,
                            },
                            radius: 0.0,
                            width: 1.0,
                            color: pal.md_table_border,
                        });
                        if let Some((tl, th)) = tl_opt {
                            items.push(LayoutItem::Text {
                                x: cx + cell_pad_x,
                                y: *y_pos + (row_h - th) * 0.5,
                                h: th,
                                layout: tl,
                                color: pal.md_text,
                            });
                        }
                    }
                    *y_pos += row_h;
                };

                if !headers.is_empty() {
                    draw_row(headers, true, 0, cur_y);
                }
                for (ri, r) in rows.iter().enumerate() {
                    draw_row(r, false, ri, cur_y);
                }
                *cur_y += 16.0;
            }

            MdBlock::Image {
                alt,
                raw_url,
                resolved_path,
                ..
            } => {
                let key = resolved_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_else(|| raw_url.clone());

                // Query natural dimensions if already cached or load metadata via WIC
                let (nat_w, nat_h) = self.peek_or_load_image_size(&key, resolved_path.as_deref());
                let disp_h = if nat_w > 1.0 && nat_h > 1.0 {
                    let scale = (w / nat_w).min(1.0).min(460.0 / nat_h);
                    (nat_h * scale).max(48.0)
                } else {
                    180.0
                };
                let disp_w = if nat_w > 1.0 && nat_h > 1.0 {
                    let scale = (w / nat_w).min(1.0).min(460.0 / nat_h);
                    (nat_w * scale).min(w)
                } else {
                    w.min(420.0)
                };

                let img_rect = FRect {
                    x: x + (w - disp_w) * 0.5,
                    y: *cur_y,
                    w: disp_w,
                    h: disp_h,
                };
                items.push(LayoutItem::Image {
                    rect: img_rect,
                    key,
                    resolved_path: resolved_path.clone(),
                    raw_url: raw_url.clone(),
                    alt: alt.clone(),
                });
                *cur_y += disp_h + 14.0;
            }

            MdBlock::Rule { .. } => {
                *cur_y += 8.0;
                let rw = if pal.is_paper_sheet { w * 0.65 } else { w };
                let rx = x + (w - rw) * 0.5;
                items.push(LayoutItem::Line {
                    x1: rx,
                    y1: *cur_y,
                    x2: rx + rw,
                    y2: *cur_y,
                    width: if pal.is_paper_sheet { 1.2 } else { 2.0 },
                    color: pal.md_rule,
                });
                *cur_y += 18.0;
            }
        }
    }

    // ==================== Preview Pane & Vector Mermaid Painter ====================

    unsafe fn draw_preview_pane(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        pane: FRect,
    ) {
        let pal = st.palette;
        fill_rect(rt, brush, pane, pal.preview_surround_bg);
        rt.PushAxisAlignedClip(&pane.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

        let Some(ref dl_ref) = self.doc_layout else {
            rt.PopAxisAlignedClip();
            return;
        };
        let total_h = dl_ref.total_height;
        self.max_preview_scroll = (total_h - pane.h).max(0.0);
        let scroll_y = st.preview_scroll_y.clamp(0.0, self.max_preview_scroll);

        // Apply scroll transform
        rt.SetTransform(&Matrix3x2::translation(pane.x, pane.y - scroll_y));

        let vis_top = scroll_y - 120.0;
        let vis_bot = scroll_y + pane.h + 120.0;

        let mut local_hits: Vec<HitZone> = Vec::new();

        // Temporarily move out the layout so visible bitmaps can load on the first paint.
        if let Some(dl) = self.doc_layout.take() {
            for item in &dl.items {
                let (iy1, iy2) = item.y_bounds();
                if iy2 < vis_top || iy1 > vis_bot {
                    continue;
                }
                match item {
                    LayoutItem::FillRound {
                        rect,
                        radius,
                        color,
                    } => fill_round_rect(rt, brush, *rect, *radius, *color),
                    LayoutItem::StrokeRound {
                        rect,
                        radius,
                        width,
                        color,
                    } => {
                        if *radius <= 0.1 {
                            stroke_rect(rt, brush, *rect, *width, *color);
                        } else {
                            stroke_round_rect(rt, brush, *rect, *radius, *width, *color);
                        }
                    }
                    LayoutItem::FillRect { rect, color } => fill_rect(rt, brush, *rect, *color),
                    LayoutItem::Line {
                        x1,
                        y1,
                        x2,
                        y2,
                        width,
                        color,
                    } => draw_line(rt, brush, *x1, *y1, *x2, *y2, *width, *color),
                    LayoutItem::Text {
                        x,
                        y,
                        layout,
                        color,
                        ..
                    } => {
                        brush.SetColor(color);
                        rt.DrawTextLayout(
                            Vector2 { X: *x, Y: *y },
                            layout,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                    LayoutItem::Checkbox { rect, checked } => {
                        if *checked {
                            fill_round_rect(rt, brush, *rect, 3.0, pal.accent);
                            draw_line(
                                rt,
                                brush,
                                rect.x + 3.2,
                                rect.y + 7.2,
                                rect.x + 6.0,
                                rect.y + 10.2,
                                1.6,
                                rgb(0xFFFFFF),
                            );
                            draw_line(
                                rt,
                                brush,
                                rect.x + 6.0,
                                rect.y + 10.2,
                                rect.x + 11.0,
                                rect.y + 4.2,
                                1.6,
                                rgb(0xFFFFFF),
                            );
                        } else {
                            fill_round_rect(rt, brush, *rect, 3.0, pal.seg_active_bg);
                            stroke_round_rect(rt, brush, *rect, 3.0, 1.2, pal.chrome_border);
                        }
                    }
                    LayoutItem::CopyButton { rect, code } => {
                        let screen_r = FRect {
                            x: pane.x + rect.x,
                            y: pane.y + rect.y - scroll_y,
                            w: rect.w,
                            h: rect.h,
                        };
                        let hovered = st
                            .hover_pos
                            .is_some_and(|(hx, hy)| screen_r.contains(hx, hy));
                        fill_round_rect(
                            rt,
                            brush,
                            *rect,
                            4.0,
                            if hovered {
                                pal.btn_hover
                            } else {
                                pal.seg_active_bg
                            },
                        );
                        stroke_round_rect(rt, brush, *rect, 4.0, 1.0, pal.chrome_border);
                        draw_centered_text(
                            rt,
                            brush,
                            &self.fmt_ui_small,
                            if st.copied_feedback && hovered {
                                "已复制"
                            } else {
                                "复制"
                            },
                            *rect,
                            pal.ui_muted,
                        );
                        local_hits.push(HitZone {
                            rect: screen_r,
                            hit: UiHit::CopyCode(code.clone()),
                        });
                    }
                    LayoutItem::LinkZone { rect, url } => {
                        local_hits.push(HitZone {
                            rect: FRect {
                                x: pane.x + rect.x,
                                y: pane.y + rect.y - scroll_y,
                                w: rect.w,
                                h: rect.h,
                            },
                            hit: UiHit::ExternalLink(url.clone()),
                        });
                    }
                    LayoutItem::Mermaid { rect, scene } => {
                        self.draw_mermaid_card(rt, brush, pal, *rect, scene);
                        local_hits.push(HitZone {
                            rect: FRect {
                                x: pane.x + rect.x,
                                y: pane.y + rect.y - scroll_y,
                                w: rect.w,
                                h: rect.h,
                            },
                            hit: UiHit::OpenLightbox(LightboxTarget::Mermaid {
                                scene: Arc::clone(scene),
                            }),
                        });
                    }
                    LayoutItem::Image {
                        rect,
                        key,
                        resolved_path,
                        raw_url,
                        alt,
                    } => {
                        if !self.images.contains_key(key) {
                            self.load_image_into_cache(rt, key, resolved_path.as_deref(), raw_url);
                        }
                        match self.images.get(key) {
                            Some(CachedImage::Loaded { bitmap, .. }) => {
                                if pal.is_paper_sheet {
                                    let frame = FRect {
                                        x: rect.x - 4.0,
                                        y: rect.y - 4.0,
                                        w: rect.w + 8.0,
                                        h: rect.h + 8.0,
                                    };
                                    fill_round_rect(rt, brush, frame, 4.0, rgb(0xFFFFFF));
                                    stroke_round_rect(
                                        rt,
                                        brush,
                                        frame,
                                        4.0,
                                        1.0,
                                        pal.md_code_border,
                                    );
                                }
                                rt.DrawBitmap(
                                    bitmap,
                                    Some(&rect.to_d2d()),
                                    1.0,
                                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                    None,
                                );
                                local_hits.push(HitZone {
                                    rect: FRect {
                                        x: pane.x + rect.x,
                                        y: pane.y + rect.y - scroll_y,
                                        w: rect.w,
                                        h: rect.h,
                                    },
                                    hit: UiHit::OpenLightbox(LightboxTarget::Image {
                                        key: key.clone(),
                                        resolved_path: resolved_path.clone(),
                                        raw_url: raw_url.clone(),
                                        alt: alt.clone(),
                                    }),
                                });
                            }
                            Some(CachedImage::Pending) | None => {
                                fill_round_rect(rt, brush, *rect, 6.0, pal.md_code_bg);
                                stroke_round_rect(rt, brush, *rect, 6.0, 1.0, pal.md_code_border);
                                draw_centered_text(
                                    rt,
                                    brush,
                                    &self.fmt_ui,
                                    "正在加载图片...",
                                    *rect,
                                    pal.md_muted,
                                );
                            }
                            Some(CachedImage::Failed) => {
                                let warn_r = FRect {
                                    x: rect.x,
                                    y: rect.y,
                                    w: rect.w,
                                    h: rect.h.min(44.0),
                                };
                                fill_round_rect(rt, brush, warn_r, 6.0, rgb(0xFFFBEB));
                                stroke_round_rect(rt, brush, warn_r, 6.0, 1.0, rgb(0xF59E0B));
                                let label = if alt.is_empty() { raw_url } else { alt };
                                draw_centered_text(
                                    rt,
                                    brush,
                                    &self.fmt_ui_small,
                                    &format!("⚠ 图片未找到：{label}"),
                                    warn_r,
                                    rgb(0x92400E),
                                );
                            }
                        }
                    }
                }
            }
            self.doc_layout = Some(dl);
        }

        for mut hz in local_hits {
            // Clip hit zone vertically to preview pane
            let top = hz.rect.y.max(pane.y);
            let bot = (hz.rect.y + hz.rect.h).min(pane.y + pane.h);
            if bot > top {
                hz.rect.y = top;
                hz.rect.h = bot - top;
                self.preview_hits.push(hz);
            }
        }

        rt.SetTransform(&Matrix3x2::identity());

        // Draw sleek vertical scrollbar thumb
        if total_h > pane.h + 2.0 {
            let track = FRect {
                x: pane.x + pane.w - 9.0,
                y: pane.y + 4.0,
                w: 6.0,
                h: pane.h - 8.0,
            };
            let thumb_h = ((pane.h / total_h) * track.h).clamp(28.0, track.h);
            let ratio = if self.max_preview_scroll > 0.0 {
                scroll_y / self.max_preview_scroll
            } else {
                0.0
            };
            let thumb_y = track.y + ratio * (track.h - thumb_h);
            fill_round_rect(
                rt,
                brush,
                FRect {
                    x: track.x,
                    y: thumb_y,
                    w: track.w,
                    h: thumb_h,
                },
                3.0,
                pal.scrollbar_thumb,
            );
            let hit_track = FRect {
                x: pane.x + pane.w - 14.0,
                y: pane.y,
                w: 14.0,
                h: pane.h,
            };
            self.preview_scrollbar_track = Some(track);
            self.ui_hits.push(HitZone {
                rect: hit_track,
                hit: UiHit::PreviewScrollbar,
            });
        }

        rt.PopAxisAlignedClip();
    }

    unsafe fn draw_mermaid_card(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        card: FRect,
        scene: &DiagramScene,
    ) {
        fill_round_rect(rt, brush, card, 8.0, pal.mmd_canvas_bg);
        stroke_round_rect(rt, brush, card, 8.0, 1.0, pal.mmd_canvas_border);

        if let Some(ref src) = scene.fallback_source {
            draw_centered_text(rt, brush, &self.fmt_ui, src, card, pal.md_muted);
            return;
        }

        let avail_w = (card.w - 24.0).max(40.0);
        let avail_h = (card.h - 24.0).max(40.0);
        let scale = (avail_w / scene.width.max(1.0))
            .min(avail_h / scene.height.max(1.0))
            .min(1.0);
        let ox = card.x + (card.w - scene.width * scale) * 0.5;
        let oy = card.y + (card.h - scene.height * scale) * 0.5;

        let prev_transform = rt_current_transform(rt);
        let local = Matrix3x2::scale(scale, scale) * Matrix3x2::translation(ox, oy);
        rt.SetTransform(&(local * prev_transform));

        self.draw_mermaid_scene_primitives(rt, brush, pal, scene);

        rt.SetTransform(&prev_transform);
    }

    unsafe fn draw_mermaid_scene_primitives(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        pal: &Palette,
        scene: &DiagramScene,
    ) {
        // 1. Subgraph / Sequence frames
        for sg in &scene.subgraphs {
            fill_round_rect(rt, brush, sg.rect, 6.0, pal.mmd_subgraph_bg);
            brush.SetColor(&pal.mmd_subgraph_border);
            let rr = D2D1_ROUNDED_RECT {
                rect: sg.rect.to_d2d(),
                radiusX: 6.0,
                radiusY: 6.0,
            };
            if sg.dashed {
                rt.DrawRoundedRectangle(&rr, brush, 1.2, &self.dashed_stroke);
            } else {
                rt.DrawRoundedRectangle(&rr, brush, 1.2, None);
            }
            draw_clipped_text(
                rt,
                brush,
                &self.fmt_ui_bold,
                &sg.title,
                FRect {
                    x: sg.rect.x + 10.0,
                    y: sg.rect.y + 5.0,
                    w: (sg.rect.w - 20.0).max(20.0),
                    h: 18.0,
                },
                pal.md_muted,
            );
        }

        // 2. Sequence lifelines
        for &(lx, y1, y2) in &scene.lifelines {
            brush.SetColor(&pal.mmd_subgraph_border);
            rt.DrawLine(
                Vector2 { X: lx, Y: y1 },
                Vector2 { X: lx, Y: y2 },
                brush,
                1.2,
                &self.dashed_stroke,
            );
        }

        // 3. Edges (Bezier curves / polylines + arrowheads)
        for edge in &scene.edges {
            if edge.points.len() < 2 {
                continue;
            }
            let stroke_w = match edge.style {
                EdgeStyle::Thick => 2.4,
                _ => 1.5,
            };
            let stroke_style = if edge.style == EdgeStyle::Dashed {
                Some(&self.dashed_stroke)
            } else {
                None
            };

            if let Ok(geom) = build_edge_geometry(&self.d2d_factory, &edge.points, edge.is_bezier) {
                brush.SetColor(&pal.mmd_line);
                if let Some(ss) = stroke_style {
                    rt.DrawGeometry(&geom, brush, stroke_w, ss);
                } else {
                    rt.DrawGeometry(&geom, brush, stroke_w, None);
                }
            }

            if edge.arrow_end {
                let n = edge.points.len();
                let tip = edge.points[n - 1];
                let prev = edge.points[n - 2];
                // If Bezier p2 == tip horizontally/vertically degenerate, fall back to p0
                let ref_pt = if (tip.0 - prev.0).hypot(tip.1 - prev.1) < 1.0 && n >= 4 {
                    edge.points[0]
                } else {
                    prev
                };
                draw_arrowhead(&self.d2d_factory, rt, brush, ref_pt, tip, pal.mmd_line);
            }
            if edge.arrow_start {
                let tip = edge.points[0];
                let next = edge.points[1];
                draw_arrowhead(&self.d2d_factory, rt, brush, next, tip, pal.mmd_line);
            }
        }

        // 4. Nodes
        for node in &scene.nodes {
            let r = node.rect;
            match node.special {
                SpecialNode::StartDot => {
                    let (cx, cy) = r.center();
                    fill_ellipse(rt, brush, cx, cy, 8.0, 8.0, pal.md_heading);
                    continue;
                }
                SpecialNode::EndBullseye => {
                    let (cx, cy) = r.center();
                    stroke_ellipse(rt, brush, cx, cy, 11.0, 11.0, 1.8, pal.md_heading);
                    fill_ellipse(rt, brush, cx, cy, 6.0, 6.0, pal.md_heading);
                    continue;
                }
                SpecialNode::NoteCard => {
                    fill_round_rect(rt, brush, r, 4.0, rgb(0xFEF9C3));
                    stroke_round_rect(rt, brush, r, 4.0, 1.2, rgb(0xD97706));
                    let txt = node.lines.join("\n");
                    draw_centered_text(rt, brush, &self.fmt_mmd_small, &txt, r, rgb(0x451A03));
                    continue;
                }
                _ => {}
            }

            let fill_col = if node.special == SpecialNode::ActorBox {
                pal.mmd_node_alt_bg
            } else {
                pal.mmd_node_bg
            };

            match node.shape {
                NodeShape::Rect => {
                    fill_round_rect(rt, brush, r, 3.0, fill_col);
                    stroke_round_rect(rt, brush, r, 3.0, 1.4, pal.mmd_node_border);
                }
                NodeShape::RoundRect => {
                    fill_round_rect(rt, brush, r, 8.0, fill_col);
                    stroke_round_rect(rt, brush, r, 8.0, 1.4, pal.mmd_node_border);
                }
                NodeShape::Stadium => {
                    let rad = r.h * 0.5;
                    fill_round_rect(rt, brush, r, rad, fill_col);
                    stroke_round_rect(rt, brush, r, rad, 1.4, pal.mmd_node_border);
                }
                NodeShape::Subroutine => {
                    fill_round_rect(rt, brush, r, 3.0, fill_col);
                    stroke_round_rect(rt, brush, r, 3.0, 1.4, pal.mmd_node_border);
                    draw_line(
                        rt,
                        brush,
                        r.x + 7.0,
                        r.y,
                        r.x + 7.0,
                        r.y + r.h,
                        1.2,
                        pal.mmd_node_border,
                    );
                    draw_line(
                        rt,
                        brush,
                        r.x + r.w - 7.0,
                        r.y,
                        r.x + r.w - 7.0,
                        r.y + r.h,
                        1.2,
                        pal.mmd_node_border,
                    );
                }
                NodeShape::Cylinder => {
                    fill_round_rect(rt, brush, r, 8.0, fill_col);
                    stroke_round_rect(rt, brush, r, 8.0, 1.4, pal.mmd_node_border);
                    stroke_ellipse(
                        rt,
                        brush,
                        r.x + r.w * 0.5,
                        r.y + 7.0,
                        r.w * 0.5 - 1.0,
                        6.0,
                        1.2,
                        pal.mmd_node_border,
                    );
                }
                NodeShape::Circle => {
                    let (cx, cy) = r.center();
                    fill_ellipse(rt, brush, cx, cy, r.w * 0.5, r.h * 0.5, fill_col);
                    stroke_ellipse(
                        rt,
                        brush,
                        cx,
                        cy,
                        r.w * 0.5,
                        r.h * 0.5,
                        1.4,
                        pal.mmd_node_border,
                    );
                }
                NodeShape::Diamond => {
                    let (cx, cy) = r.center();
                    let pts = [(cx, r.y), (r.x + r.w, cy), (cx, r.y + r.h), (r.x, cy)];
                    fill_and_stroke_polygon(
                        &self.d2d_factory,
                        rt,
                        brush,
                        &pts,
                        fill_col,
                        pal.mmd_node_border,
                        1.4,
                    );
                }
                NodeShape::Hexagon => {
                    let inset = 14.0f32.min(r.w * 0.22);
                    let cy = r.y + r.h * 0.5;
                    let pts = [
                        (r.x + inset, r.y),
                        (r.x + r.w - inset, r.y),
                        (r.x + r.w, cy),
                        (r.x + r.w - inset, r.y + r.h),
                        (r.x + inset, r.y + r.h),
                        (r.x, cy),
                    ];
                    fill_and_stroke_polygon(
                        &self.d2d_factory,
                        rt,
                        brush,
                        &pts,
                        fill_col,
                        pal.mmd_node_border,
                        1.4,
                    );
                }
            }

            let txt = node.lines.join("\n");
            draw_centered_text(rt, brush, &self.fmt_mmd, &txt, r, pal.md_text);
        }

        // 5. Edge label pills on top so arrows never strike through label text
        for edge in &scene.edges {
            if let Some((cx, cy, lw, lh, ref text)) = edge.label {
                let pill = FRect {
                    x: cx - lw * 0.5,
                    y: cy - lh * 0.5,
                    w: lw,
                    h: lh,
                };
                fill_round_rect(rt, brush, pill, 4.0, pal.mmd_label_bg);
                stroke_round_rect(rt, brush, pill, 4.0, 1.0, pal.mmd_canvas_border);
                draw_centered_text(rt, brush, &self.fmt_mmd_small, text, pill, pal.md_text);
            }
        }
    }

    // ==================== Overlays: Lightbox, Update Modal, Toast ====================

    unsafe fn draw_lightbox(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        lb: &LightboxState,
    ) {
        let full = FRect {
            x: 0.0,
            y: 0.0,
            w: st.width_dip,
            h: st.height_dip,
        };
        fill_rect(rt, brush, full, rgba(0x0F172A, 0.86));
        self.ui_hits.push(HitZone {
            rect: full,
            hit: UiHit::LbStage,
        });

        let cx = st.width_dip * 0.5 + lb.offset_x;
        let cy = st.height_dip * 0.5 + lb.offset_y;

        match lb.target {
            LightboxTarget::Mermaid { ref scene } => {
                let base_scale = ((st.width_dip * 0.84) / scene.width.max(1.0))
                    .min((st.height_dip * 0.8) / scene.height.max(1.0))
                    .min(1.6);
                let s = base_scale * lb.scale;
                let cw = scene.width * s + 44.0;
                let ch = scene.height * s + 44.0;
                let card = FRect {
                    x: cx - cw * 0.5,
                    y: cy - ch * 0.5,
                    w: cw,
                    h: ch,
                };
                fill_round_rect(rt, brush, card, 10.0, st.palette.mmd_canvas_bg);
                stroke_round_rect(rt, brush, card, 10.0, 1.5, st.palette.mmd_canvas_border);

                // Vector redraw at zoomed resolution - infinitely crisp!
                let xf =
                    Matrix3x2::scale(s, s) * Matrix3x2::translation(card.x + 22.0, card.y + 22.0);
                rt.SetTransform(&xf);
                self.draw_mermaid_scene_primitives(rt, brush, st.palette, scene);
                rt.SetTransform(&Matrix3x2::identity());
            }
            LightboxTarget::Image { ref key, .. } => {
                if let Some(CachedImage::Loaded { bitmap, w, h }) = self.images.get(key) {
                    let base_scale = ((st.width_dip * 0.86) / w.max(1.0))
                        .min((st.height_dip * 0.84) / h.max(1.0))
                        .min(1.0);
                    let dw = w * base_scale * lb.scale;
                    let dh = h * base_scale * lb.scale;
                    let dst = FRect {
                        x: cx - dw * 0.5,
                        y: cy - dh * 0.5,
                        w: dw,
                        h: dh,
                    };
                    fill_round_rect(
                        rt,
                        brush,
                        FRect {
                            x: dst.x - 4.0,
                            y: dst.y - 4.0,
                            w: dst.w + 8.0,
                            h: dst.h + 8.0,
                        },
                        6.0,
                        rgb(0xFFFFFF),
                    );
                    rt.DrawBitmap(
                        bitmap,
                        Some(&dst.to_d2d()),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            }
        }

        // Top-right floating zoom toolbar
        let bar = FRect {
            x: st.width_dip - 216.0,
            y: 16.0,
            w: 200.0,
            h: 34.0,
        };
        fill_round_rect(rt, brush, bar, 8.0, rgba(0x1E293B, 0.92));
        stroke_round_rect(rt, brush, bar, 8.0, 1.0, rgba(0xFFFFFF, 0.2));

        let pct = format!("{}%", (lb.scale * 100.0).round() as i32);
        draw_centered_text(
            rt,
            brush,
            &self.fmt_ui_small,
            &pct,
            FRect {
                x: bar.x + 6.0,
                y: bar.y,
                w: 48.0,
                h: bar.h,
            },
            rgb(0xF8FAFC),
        );

        let btns = [
            ("−", UiHit::LbZoomOut),
            ("1:1", UiHit::LbZoomReset),
            ("+", UiHit::LbZoomIn),
            ("✕", UiHit::LbClose),
        ];
        for (i, (lbl, h)) in btns.iter().enumerate() {
            let br = FRect {
                x: bar.x + 58.0 + i as f32 * 34.0,
                y: bar.y + 4.0,
                w: 30.0,
                h: 26.0,
            };
            let hov = st.hover_pos.is_some_and(|(hx, hy)| br.contains(hx, hy));
            fill_round_rect(
                rt,
                brush,
                br,
                5.0,
                if hov {
                    rgba(0xFFFFFF, 0.26)
                } else {
                    rgba(0xFFFFFF, 0.1)
                },
            );
            draw_centered_text(rt, brush, &self.fmt_ui_bold, lbl, br, rgb(0xFFFFFF));
            self.ui_hits.push(HitZone {
                rect: br,
                hit: h.clone(),
            });
        }
    }

    unsafe fn draw_update_modal(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        upd: &UpdateModalState,
    ) {
        let full = FRect {
            x: 0.0,
            y: 0.0,
            w: st.width_dip,
            h: st.height_dip,
        };
        fill_rect(rt, brush, full, rgba(0x0F172A, 0.45));

        let cw = 430.0f32.min(st.width_dip - 32.0);
        let ch = 230.0f32;
        let card = FRect {
            x: (st.width_dip - cw) * 0.5,
            y: (st.height_dip - ch) * 0.5,
            w: cw,
            h: ch,
        };
        fill_round_rect(rt, brush, card, 10.0, rgb(0xFFFFFF));
        stroke_round_rect(rt, brush, card, 10.0, 1.0, rgb(0xD0D7DE));

        let (title, body, pct_opt, primary_lbl): (&str, String, Option<u8>, Option<&str>) =
            match upd {
                UpdateModalState::Checking => (
                    "检查更新",
                    format!(
                        "正在连接 GitHub Releases 检测最新版本（当前 v{}）...",
                        st.version
                    ),
                    None,
                    None,
                ),
                UpdateModalState::Result(Ok(info)) => {
                    if info.has_update {
                        let notes = info
                            .release_notes
                            .lines()
                            .take(4)
                            .collect::<Vec<_>>()
                            .join("\n");
                        (
                            "发现新版本",
                            format!(
                                "发现新版本 v{}（当前 v{}）\n\n{}",
                                info.latest_version, info.current_version, notes
                            ),
                            None,
                            Some(if info.download_url.is_some() {
                                "立即更新"
                            } else {
                                "打开下载页"
                            }),
                        )
                    } else {
                        (
                            "已是最新版本",
                            format!(
                                "当前 MarkLite v{} 已是最新版本，无需更新。",
                                info.current_version
                            ),
                            None,
                            Some("查看 Releases"),
                        )
                    }
                }
                UpdateModalState::Result(Err(err)) => (
                    "检查更新失败",
                    format!("暂时无法连接 GitHub Releases：\n{err}"),
                    None,
                    None,
                ),
                UpdateModalState::Downloading { info, percent } => (
                    "正在下载更新",
                    format!("正在下载 MarkLite v{} ({percent}%)...", info.latest_version),
                    Some(*percent),
                    None,
                ),
                UpdateModalState::Finished(Ok(())) => (
                    "更新完成",
                    "新版本已完成校验与原地原子替换，点击“立即重启”即可生效。".to_string(),
                    Some(100),
                    Some("立即重启"),
                ),
                UpdateModalState::Finished(Err(err)) => (
                    "更新失败",
                    format!("自动更新过程中出现错误：\n{err}"),
                    None,
                    None,
                ),
            };

        draw_clipped_text(
            rt,
            brush,
            &self.fmt_ui_bold,
            title,
            FRect {
                x: card.x + 18.0,
                y: card.y + 14.0,
                w: card.w - 60.0,
                h: 22.0,
            },
            rgb(0x1F2328),
        );
        draw_line(
            rt,
            brush,
            card.x,
            card.y + 44.0,
            card.x + card.w,
            card.y + 44.0,
            1.0,
            rgb(0xEAEEF2),
        );

        let body_spans = [InlineSpan::plain(body)];
        if let Some((tl, _, _, _)) = build_rich_text_layout(
            &self.dwrite,
            &body_spans,
            "Microsoft YaHei UI",
            "Consolas",
            13.0,
            card.w - 36.0,
            false,
            false,
        ) {
            brush.SetColor(&rgb(0x1F2328));
            rt.DrawTextLayout(
                Vector2 {
                    X: card.x + 18.0,
                    Y: card.y + 56.0,
                },
                &tl,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }

        if let Some(pct) = pct_opt {
            let track = FRect {
                x: card.x + 18.0,
                y: card.y + card.h - 68.0,
                w: card.w - 36.0,
                h: 8.0,
            };
            fill_round_rect(rt, brush, track, 4.0, rgb(0xE5E7EB));
            let fill_w = (track.w * (pct as f32 / 100.0)).clamp(0.0, track.w);
            if fill_w > 1.0 {
                fill_round_rect(
                    rt,
                    brush,
                    FRect {
                        x: track.x,
                        y: track.y,
                        w: fill_w,
                        h: track.h,
                    },
                    4.0,
                    rgb(0x0969DA),
                );
            }
        }

        // Footer buttons
        let foot_y = card.y + card.h - 46.0;
        draw_line(
            rt,
            brush,
            card.x,
            foot_y,
            card.x + card.w,
            foot_y,
            1.0,
            rgb(0xEAEEF2),
        );

        let close_btn = FRect {
            x: card.x + card.w - if primary_lbl.is_some() { 166.0 } else { 82.0 },
            y: foot_y + 9.0,
            w: 66.0,
            h: 28.0,
        };
        fill_round_rect(rt, brush, close_btn, 6.0, rgb(0xF6F8FA));
        stroke_round_rect(rt, brush, close_btn, 6.0, 1.0, rgb(0xD0D7DE));
        draw_centered_text(rt, brush, &self.fmt_ui, "关闭", close_btn, rgb(0x1F2328));
        self.ui_hits.push(HitZone {
            rect: close_btn,
            hit: UiHit::UpdClose,
        });

        if let Some(plbl) = primary_lbl {
            let pri_btn = FRect {
                x: card.x + card.w - 92.0,
                y: foot_y + 9.0,
                w: 76.0,
                h: 28.0,
            };
            fill_round_rect(rt, brush, pri_btn, 6.0, rgb(0x0969DA));
            draw_centered_text(rt, brush, &self.fmt_ui_bold, plbl, pri_btn, rgb(0xFFFFFF));
            self.ui_hits.push(HitZone {
                rect: pri_btn,
                hit: UiHit::UpdPrimary,
            });
        }
    }

    unsafe fn draw_toast(
        &self,
        rt: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        st: &PaintState<'_>,
        msg: &str,
        is_err: bool,
    ) {
        let tw =
            (measure_single_line_width(&self.dwrite, &self.fmt_ui, msg) + 28.0).clamp(110.0, 420.0);
        let r = FRect {
            x: (st.width_dip - tw - 18.0).max(16.0),
            y: st.height_dip - STATUSBAR_H - 42.0,
            w: tw,
            h: 32.0,
        };
        fill_round_rect(
            rt,
            brush,
            r,
            7.0,
            if is_err { rgb(0xB91C1C) } else { rgb(0x1F2328) },
        );
        draw_centered_text(rt, brush, &self.fmt_ui, msg, r, rgb(0xFFFFFF));
    }

    // ==================== WIC Image Decoding & Remote Fetch ====================

    fn peek_or_load_image_size(&mut self, key: &str, resolved_path: Option<&Path>) -> (f32, f32) {
        if let Some(CachedImage::Loaded { w, h, .. }) = self.images.get(key) {
            return (*w, *h);
        }
        if let (Some(ref wic), Some(path)) = (&self.wic, resolved_path) {
            if path.exists() {
                unsafe {
                    let hpath = HSTRING::from(path.as_os_str());
                    if let Ok(dec) = wic.CreateDecoderFromFilename(
                        PCWSTR(hpath.as_ptr()),
                        None,
                        GENERIC_READ,
                        WICDecodeMetadataCacheOnDemand,
                    ) {
                        if let Ok(frame) = dec.GetFrame(0) {
                            let mut w = 0u32;
                            let mut h = 0u32;
                            if frame.GetSize(&mut w, &mut h).is_ok() && w > 0 && h > 0 {
                                return (w as f32, h as f32);
                            }
                        }
                    }
                }
            }
        }
        (0.0, 0.0)
    }

    fn load_image_into_cache(
        &mut self,
        rt: &ID2D1HwndRenderTarget,
        key: &str,
        resolved_path: Option<&Path>,
        raw_url: &str,
    ) {
        if self.images.len() > 32 {
            self.images
                .retain(|_, image| matches!(image, CachedImage::Pending));
        }
        if let (Some(ref wic), Some(path)) = (&self.wic, resolved_path) {
            if path.exists() {
                unsafe {
                    let hpath = HSTRING::from(path.as_os_str());
                    if let Ok(dec) = wic.CreateDecoderFromFilename(
                        PCWSTR(hpath.as_ptr()),
                        None,
                        GENERIC_READ,
                        WICDecodeMetadataCacheOnDemand,
                    ) {
                        if let Some((bmp, w, h)) = decode_wic_to_d2d(wic, rt, &dec) {
                            self.images
                                .insert(key.to_string(), CachedImage::Loaded { bitmap: bmp, w, h });
                            return;
                        }
                    }
                }
            }
            self.images.insert(key.to_string(), CachedImage::Failed);
            return;
        }

        let lower = raw_url.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            self.spawn_remote_image_download(key.to_string(), raw_url.to_string());
        } else {
            self.images.insert(key.to_string(), CachedImage::Failed);
        }
    }

    fn spawn_remote_image_download(&mut self, key: String, url: String) {
        // A completion posts another paint, which will pick up the next visible URL.
        if self
            .images
            .values()
            .filter(|i| matches!(i, CachedImage::Pending))
            .count()
            >= 4
        {
            return;
        }
        self.images.insert(key.clone(), CachedImage::Pending);
        let store = Arc::clone(&self.remote_downloads);
        let hwnd_raw = self.notify_hwnd.0 as isize;
        let msg = self.notify_msg;
        let _ = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(move || {
                let res = fetch_remote_bytes(&url);
                if let Ok(mut guard) = store.lock() {
                    guard.insert(key, res);
                }
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        msg,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            });
    }

    fn harvest_remote_images(&mut self) {
        let ready: Vec<(String, Result<Vec<u8>, ()>)> = match self.remote_downloads.lock() {
            Ok(mut g) if !g.is_empty() => g.drain().collect(),
            _ => return,
        };
        let (Some(ref wic), Some(ref rt)) = (&self.wic, &self.rt) else {
            return;
        };
        let mut decoded_any = false;
        for (key, res) in ready {
            match res {
                Ok(bytes) => unsafe {
                    if let Some((bmp, w, h)) = decode_memory_image_to_d2d(wic, rt, &bytes) {
                        self.images
                            .insert(key, CachedImage::Loaded { bitmap: bmp, w, h });
                        decoded_any = true;
                    } else {
                        self.images.insert(key, CachedImage::Failed);
                    }
                },
                Err(()) => {
                    self.images.insert(key, CachedImage::Failed);
                }
            }
        }
        if decoded_any {
            // Invalidate layout so natural image dimensions apply cleanly
            self.doc_layout = None;
        }
    }
}

fn fetch_remote_bytes(url: &str) -> Result<Vec<u8>, ()> {
    use std::io::Read;
    use std::time::Duration;
    use ureq::tls::{TlsConfig, TlsProvider};
    use ureq::{Agent, Proxy};

    let mut builder = Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .build(),
        );
    if let Some(p) = Proxy::try_from_env() {
        builder = builder.proxy(Some(p));
    }
    let agent: Agent = builder.build().into();
    let mut resp = agent.get(url).call().map_err(|_| ())?;
    let mut out = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(12 * 1024 * 1024)
        .read_to_end(&mut out)
        .map_err(|_| ())?;
    if out.is_empty() {
        Err(())
    } else {
        Ok(out)
    }
}

unsafe fn decode_wic_to_d2d(
    wic: &IWICImagingFactory,
    rt: &ID2D1HwndRenderTarget,
    decoder: &windows::Win32::Graphics::Imaging::IWICBitmapDecoder,
) -> Option<(ID2D1Bitmap, f32, f32)> {
    let frame = decoder.GetFrame(0).ok()?;
    let mut w = 0u32;
    let mut h = 0u32;
    frame.GetSize(&mut w, &mut h).ok()?;
    if w == 0 || h == 0 {
        return None;
    }
    let conv = wic.CreateFormatConverter().ok()?;
    conv.Initialize(
        &frame,
        &GUID_WICPixelFormat32bppPBGRA,
        WICBitmapDitherTypeNone,
        None,
        0.0,
        WICBitmapPaletteTypeMedianCut,
    )
    .ok()?;
    let bmp = rt.CreateBitmapFromWicBitmap(&conv, None).ok()?;
    Some((bmp, w as f32, h as f32))
}

unsafe fn decode_memory_image_to_d2d(
    wic: &IWICImagingFactory,
    rt: &ID2D1HwndRenderTarget,
    bytes: &[u8],
) -> Option<(ID2D1Bitmap, f32, f32)> {
    let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).ok()?;
    let ptr = GlobalLock(hmem);
    if ptr.is_null() {
        let _ = GlobalFree(Some(hmem));
        return None;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
    let _ = GlobalUnlock(hmem);
    let Ok(stream) = CreateStreamOnHGlobal(hmem, true) else {
        let _ = GlobalFree(Some(hmem));
        return None;
    };
    let dec = wic
        .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
        .ok()?;
    decode_wic_to_d2d(wic, rt, &dec)
}

// ==================== DirectWrite & Direct2D Low-Level Primitives ====================

fn hash_str_u64(s: &str) -> u64 {
    let mut h = 14695981039346656037u64;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

unsafe fn create_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    bold: bool,
    nowrap: bool,
) -> Result<IDWriteTextFormat, String> {
    let fam = HSTRING::from(family);
    let fmt = dwrite
        .CreateTextFormat(
            PCWSTR(fam.as_ptr()),
            None,
            if bold {
                DWRITE_FONT_WEIGHT_SEMI_BOLD
            } else {
                DWRITE_FONT_WEIGHT_NORMAL
            },
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("zh-CN"),
        )
        .map_err(|e| format!("创建字体格式失败：{e}"))?;
    if nowrap {
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }
    Ok(fmt)
}

unsafe fn measure_single_line_width(
    dwrite: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    text: &str,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let utf16: Vec<u16> = text.encode_utf16().collect();
    if let Ok(tl) = dwrite.CreateTextLayout(&utf16, fmt, 4000.0, 100.0) {
        let _ = tl.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let mut m = DWRITE_TEXT_METRICS::default();
        if tl.GetMetrics(&mut m).is_ok() {
            return m.widthIncludingTrailingWhitespace;
        }
    }
    text.chars().count() as f32 * 9.0
}

#[allow(clippy::too_many_arguments)]
fn build_rich_text_layout(
    dwrite: &IDWriteFactory,
    spans: &[InlineSpan],
    body_family: &str,
    mono_family: &str,
    font_size: f32,
    max_width: f32,
    base_bold: bool,
    center_align: bool,
) -> Option<(IDWriteTextLayout, f32, Vec<FRect>, Vec<(FRect, String)>)> {
    let mut full_utf16: Vec<u16> = Vec::new();
    struct RangeOp {
        start: u32,
        len: u32,
        bold: bool,
        italic: bool,
        strike: bool,
        code: bool,
        link: Option<String>,
    }
    let mut ops: Vec<RangeOp> = Vec::new();

    for sp in spans {
        if sp.text.is_empty() {
            continue;
        }
        let start = full_utf16.len() as u32;
        full_utf16.extend(sp.text.encode_utf16());
        let len = (full_utf16.len() as u32) - start;
        if len > 0
            && (sp.style.bold
                || sp.style.italic
                || sp.style.strike
                || sp.style.code
                || sp.style.link.is_some())
        {
            ops.push(RangeOp {
                start,
                len,
                bold: sp.style.bold,
                italic: sp.style.italic,
                strike: sp.style.strike,
                code: sp.style.code,
                link: sp.style.link.clone(),
            });
        }
    }

    if full_utf16.is_empty() {
        return None;
    }

    unsafe {
        let fam = HSTRING::from(body_family);
        let fmt = dwrite
            .CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                if base_bold {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                w!("zh-CN"),
            )
            .ok()?;
        let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        if center_align {
            let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        }

        let tl = dwrite
            .CreateTextLayout(&full_utf16, &fmt, max_width.max(30.0), 100_000.0)
            .ok()?;

        let mono_h = HSTRING::from(mono_family);
        let mut code_ranges: Vec<(u32, u32)> = Vec::new();
        let mut link_ranges: Vec<(u32, u32, String)> = Vec::new();

        for op in ops {
            let r = DWRITE_TEXT_RANGE {
                startPosition: op.start,
                length: op.len,
            };
            if op.bold {
                let _ = tl.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, r);
            }
            if op.italic {
                let _ = tl.SetFontStyle(DWRITE_FONT_STYLE_ITALIC, r);
            }
            if op.strike {
                let _ = tl.SetStrikethrough(true, r);
            }
            if op.code {
                let _ = tl.SetFontFamilyName(PCWSTR(mono_h.as_ptr()), r);
                let _ = tl.SetFontSize(font_size * 0.88, r);
                code_ranges.push((op.start, op.len));
            }
            if let Some(url) = op.link {
                let _ = tl.SetUnderline(true, r);
                link_ranges.push((op.start, op.len, url));
            }
        }

        let mut m = DWRITE_TEXT_METRICS::default();
        tl.GetMetrics(&mut m).ok()?;

        let mut pills = Vec::new();
        for (st_pos, len) in code_ranges {
            for r in hit_test_range_rects(&tl, st_pos, len) {
                pills.push(r);
            }
        }

        let mut links = Vec::new();
        for (st_pos, len, url) in link_ranges {
            for r in hit_test_range_rects(&tl, st_pos, len) {
                links.push((r, url.clone()));
            }
        }

        Some((tl, m.height.max(font_size * 1.3), pills, links))
    }
}

#[allow(clippy::too_many_arguments)]
fn build_aligned_cell_layout(
    dwrite: &IDWriteFactory,
    spans: &[InlineSpan],
    body_family: &str,
    mono_family: &str,
    font_size: f32,
    max_width: f32,
    bold: bool,
    align: ColAlign,
) -> Option<(IDWriteTextLayout, f32)> {
    let (tl, h, _, _) = build_rich_text_layout(
        dwrite,
        spans,
        body_family,
        mono_family,
        font_size,
        max_width,
        bold,
        align == ColAlign::Center,
    )?;
    unsafe {
        match align {
            ColAlign::Left => {
                let _ = tl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            }
            ColAlign::Center => {
                let _ = tl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            }
            ColAlign::Right => {
                let _ = tl.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            }
        }
    }
    Some((tl, h))
}

unsafe fn hit_test_range_rects(tl: &IDWriteTextLayout, start: u32, len: u32) -> Vec<FRect> {
    let mut actual = 0u32;
    let _ = tl.HitTestTextRange(start, len, 0.0, 0.0, None, &mut actual);
    if actual == 0 {
        return Vec::new();
    }
    let mut buf = vec![DWRITE_HIT_TEST_METRICS::default(); actual as usize];
    if tl
        .HitTestTextRange(start, len, 0.0, 0.0, Some(&mut buf), &mut actual)
        .is_ok()
    {
        buf.truncate(actual as usize);
        buf.into_iter()
            .map(|m| FRect {
                x: m.left,
                y: m.top,
                w: m.width,
                h: m.height,
            })
            .collect()
    } else {
        Vec::new()
    }
}

unsafe fn fill_rect(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    r: FRect,
    c: D2D1_COLOR_F,
) {
    brush.SetColor(&c);
    rt.FillRectangle(&r.to_d2d(), brush);
}

unsafe fn stroke_rect(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    r: FRect,
    w: f32,
    c: D2D1_COLOR_F,
) {
    brush.SetColor(&c);
    rt.DrawRectangle(&r.to_d2d(), brush, w, None);
}

unsafe fn fill_round_rect(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    r: FRect,
    rad: f32,
    c: D2D1_COLOR_F,
) {
    brush.SetColor(&c);
    let rr = D2D1_ROUNDED_RECT {
        rect: r.to_d2d(),
        radiusX: rad,
        radiusY: rad,
    };
    rt.FillRoundedRectangle(&rr, brush);
}

unsafe fn stroke_round_rect(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    r: FRect,
    rad: f32,
    w: f32,
    c: D2D1_COLOR_F,
) {
    brush.SetColor(&c);
    let rr = D2D1_ROUNDED_RECT {
        rect: r.to_d2d(),
        radiusX: rad,
        radiusY: rad,
    };
    rt.DrawRoundedRectangle(&rr, brush, w, None);
}

unsafe fn fill_ellipse(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    c: D2D1_COLOR_F,
) {
    brush.SetColor(&c);
    let el = D2D1_ELLIPSE {
        point: Vector2 { X: cx, Y: cy },
        radiusX: rx,
        radiusY: ry,
    };
    rt.FillEllipse(&el, brush);
}

unsafe fn stroke_ellipse(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    w: f32,
    c: D2D1_COLOR_F,
) {
    brush.SetColor(&c);
    let el = D2D1_ELLIPSE {
        point: Vector2 { X: cx, Y: cy },
        radiusX: rx,
        radiusY: ry,
    };
    rt.DrawEllipse(&el, brush, w, None);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_line(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    w: f32,
    c: D2D1_COLOR_F,
) {
    brush.SetColor(&c);
    rt.DrawLine(
        Vector2 { X: x1, Y: y1 },
        Vector2 { X: x2, Y: y2 },
        brush,
        w,
        None,
    );
}

unsafe fn draw_clipped_text(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: FRect,
    color: D2D1_COLOR_F,
) {
    if text.is_empty() || rect.w <= 1.0 {
        return;
    }
    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
    let utf16: Vec<u16> = text.encode_utf16().collect();
    brush.SetColor(&color);
    rt.PushAxisAlignedClip(&rect.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    rt.DrawText(
        &utf16,
        fmt,
        &rect.to_d2d(),
        brush,
        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        Default::default(),
    );
    rt.PopAxisAlignedClip();
}

unsafe fn draw_centered_text(
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    fmt: &IDWriteTextFormat,
    text: &str,
    rect: FRect,
    color: D2D1_COLOR_F,
) {
    if text.is_empty() || rect.w <= 1.0 {
        return;
    }
    let prev_ta = fmt.GetTextAlignment();
    let prev_pa = fmt.GetParagraphAlignment();
    let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    let utf16: Vec<u16> = text.encode_utf16().collect();
    brush.SetColor(&color);
    rt.PushAxisAlignedClip(&rect.to_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    rt.DrawText(
        &utf16,
        fmt,
        &rect.to_d2d(),
        brush,
        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        Default::default(),
    );
    rt.PopAxisAlignedClip();
    let _ = fmt.SetTextAlignment(prev_ta);
    let _ = fmt.SetParagraphAlignment(prev_pa);
}

unsafe fn rt_current_transform(rt: &ID2D1HwndRenderTarget) -> Matrix3x2 {
    let mut m = Matrix3x2::identity();
    rt.GetTransform(&mut m);
    m
}

unsafe fn build_edge_geometry(
    factory: &ID2D1Factory,
    pts: &[(f32, f32)],
    is_bezier: bool,
) -> windows::core::Result<ID2D1PathGeometry> {
    let geom = factory.CreatePathGeometry()?;
    let sink = geom.Open()?;
    sink.BeginFigure(
        Vector2 {
            X: pts[0].0,
            Y: pts[0].1,
        },
        D2D1_FIGURE_BEGIN_HOLLOW,
    );
    if is_bezier && pts.len() == 4 {
        let seg = D2D1_BEZIER_SEGMENT {
            point1: Vector2 {
                X: pts[1].0,
                Y: pts[1].1,
            },
            point2: Vector2 {
                X: pts[2].0,
                Y: pts[2].1,
            },
            point3: Vector2 {
                X: pts[3].0,
                Y: pts[3].1,
            },
        };
        sink.AddBeziers(&[seg]);
    } else {
        let vecs: Vec<Vector2> = pts[1..]
            .iter()
            .map(|&(x, y)| Vector2 { X: x, Y: y })
            .collect();
        sink.AddLines(&vecs);
    }
    sink.EndFigure(D2D1_FIGURE_END_OPEN);
    sink.Close()?;
    Ok(geom)
}

unsafe fn fill_and_stroke_polygon(
    factory: &ID2D1Factory,
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    pts: &[(f32, f32)],
    fill: D2D1_COLOR_F,
    stroke: D2D1_COLOR_F,
    stroke_w: f32,
) {
    if pts.len() < 3 {
        return;
    }
    let Ok(geom) = factory.CreatePathGeometry() else {
        return;
    };
    let Ok(sink) = geom.Open() else {
        return;
    };
    sink.SetFillMode(D2D1_FILL_MODE_WINDING);
    sink.BeginFigure(
        Vector2 {
            X: pts[0].0,
            Y: pts[0].1,
        },
        D2D1_FIGURE_BEGIN_FILLED,
    );
    let vecs: Vec<Vector2> = pts[1..]
        .iter()
        .map(|&(x, y)| Vector2 { X: x, Y: y })
        .collect();
    sink.AddLines(&vecs);
    sink.EndFigure(D2D1_FIGURE_END_CLOSED);
    if sink.Close().is_ok() {
        brush.SetColor(&fill);
        rt.FillGeometry(&geom, brush, None);
        brush.SetColor(&stroke);
        rt.DrawGeometry(&geom, brush, stroke_w, None);
    }
}

unsafe fn draw_arrowhead(
    factory: &ID2D1Factory,
    rt: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    from: (f32, f32),
    tip: (f32, f32),
    color: D2D1_COLOR_F,
) {
    let dx = tip.0 - from.0;
    let dy = tip.1 - from.1;
    let len = dx.hypot(dy);
    if len < 0.5 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let arrow_len = 8.5f32;
    let half_w = 4.2f32;
    let bx = tip.0 - ux * arrow_len;
    let by = tip.1 - uy * arrow_len;
    let px = -uy * half_w;
    let py = ux * half_w;
    let pts = [tip, (bx + px, by + py), (bx - px, by - py)];
    fill_and_stroke_polygon(factory, rt, brush, &pts, color, color, 1.0);
}

/// Pure-Rust PNG encoder using `flate2` to save a top-down or bottom-up 32bpp/24bpp Win32 DIB to PNG.
pub fn encode_rgba_to_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    use flate2::write::ZlibEncoder;
    use flate2::Compression;
    use std::io::Write;

    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > (rgba.len() / 4) as u64 {
        return Err("无效的图片像素尺寸".to_string());
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = (c >> 1) ^ (0xEDB8_8320 & (0u32.wrapping_sub(c & 1)));
            }
        }
        !c
    }

    fn write_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let row_bytes = width as usize * 4;
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    for row in rgba.chunks_exact(row_bytes).take(height as usize) {
        enc.write_all(&[0]).map_err(|e| e.to_string())?;
        enc.write_all(row).map_err(|e| e.to_string())?;
    }
    let idat = enc.finish().map_err(|e| e.to_string())?;

    let mut png = Vec::with_capacity(idat.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit
    ihdr[9] = 6; // RGBA
    write_chunk(&mut png, b"IHDR", &ihdr);
    write_chunk(&mut png, b"IDAT", &idat);
    write_chunk(&mut png, b"IEND", &[]);
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_rejects_invalid_sizes() {
        assert!(encode_rgba_to_png(0, 1, &[]).is_err());
        assert!(encode_rgba_to_png(u32::MAX, u32::MAX, &[]).is_err());
        assert!(encode_rgba_to_png(2, 1, &[0; 7]).is_err());
    }

    #[test]
    fn png_preserves_rgba_scanlines() {
        use std::io::Read;
        let png = encode_rgba_to_png(1, 2, &[255, 0, 0, 255, 0, 255, 0, 128]).unwrap();
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&png[37..41], b"IDAT");
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(&png[41..])
            .read_to_end(&mut raw)
            .unwrap();
        assert_eq!(raw, [0, 255, 0, 0, 255, 0, 0, 255, 0, 128]);
    }
}
