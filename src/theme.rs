use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    GitHub,
    Paper,
}

impl ThemeKind {
    pub fn from_name(s: &str) -> Self {
        if s.eq_ignore_ascii_case("paper") {
            Self::Paper
        } else {
            Self::GitHub
        }
    }

    pub fn as_name(self) -> &'static str {
        match self {
            Self::GitHub => "github",
            Self::Paper => "paper",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GitHub => "GitHub 风格",
            Self::Paper => "纸质风格",
        }
    }
}

pub const fn rgb(hex: u32) -> D2D1_COLOR_F {
    rgba(hex, 1.0)
}

pub const fn rgba(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 0xFF) as f32 / 255.0,
        g: ((hex >> 8) & 0xFF) as f32 / 255.0,
        b: (hex & 0xFF) as f32 / 255.0,
        a,
    }
}

pub const fn colorref(hex: u32) -> COLORREF {
    let r = (hex >> 16) & 0xFF;
    let g = (hex >> 8) & 0xFF;
    let b = hex & 0xFF;
    COLORREF((b << 16) | (g << 8) | r)
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub kind: ThemeKind,
    // Top Chrome
    pub tabbar_bg: D2D1_COLOR_F,
    pub tab_hover_bg: D2D1_COLOR_F,
    pub tab_active_bg: D2D1_COLOR_F,
    pub toolbar_bg: D2D1_COLOR_F,
    pub chrome_border: D2D1_COLOR_F,
    pub ui_text: D2D1_COLOR_F,
    pub ui_muted: D2D1_COLOR_F,
    pub btn_hover: D2D1_COLOR_F,
    pub seg_track_bg: D2D1_COLOR_F,
    pub seg_active_bg: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub accent_soft: D2D1_COLOR_F,
    pub dirty_dot: D2D1_COLOR_F,
    pub update_green: D2D1_COLOR_F,
    // TOC & Editor
    pub toc_bg: D2D1_COLOR_F,
    pub gutter_bg: D2D1_COLOR_F,
    pub gutter_text: D2D1_COLOR_F,
    pub editor_bg_hex: u32,
    pub editor_fg_hex: u32,
    // Preview Surface & Paper Sheet
    pub preview_surround_bg: D2D1_COLOR_F,
    pub preview_page_bg: D2D1_COLOR_F,
    pub preview_page_border: D2D1_COLOR_F,
    pub is_paper_sheet: bool,
    // Markdown Typography & Elements
    pub body_font: &'static str,
    pub mono_font: &'static str,
    pub body_font_size: f32,
    pub line_height_factor: f32,
    pub md_text: D2D1_COLOR_F,
    pub md_heading: D2D1_COLOR_F,
    pub md_muted: D2D1_COLOR_F,
    pub md_link: D2D1_COLOR_F,
    pub md_rule: D2D1_COLOR_F,
    pub md_code_bg: D2D1_COLOR_F,
    pub md_code_border: D2D1_COLOR_F,
    pub md_inline_code_bg: D2D1_COLOR_F,
    pub md_inline_code_fg: D2D1_COLOR_F,
    pub md_quote_bg: D2D1_COLOR_F,
    pub md_quote_bar: D2D1_COLOR_F,
    pub md_table_border: D2D1_COLOR_F,
    pub md_table_header_bg: D2D1_COLOR_F,
    pub md_table_alt_bg: D2D1_COLOR_F,
    // Mermaid Diagram Palette
    pub mmd_canvas_bg: D2D1_COLOR_F,
    pub mmd_canvas_border: D2D1_COLOR_F,
    pub mmd_node_bg: D2D1_COLOR_F,
    pub mmd_node_alt_bg: D2D1_COLOR_F,
    pub mmd_node_border: D2D1_COLOR_F,
    pub mmd_subgraph_bg: D2D1_COLOR_F,
    pub mmd_subgraph_border: D2D1_COLOR_F,
    pub mmd_line: D2D1_COLOR_F,
    pub mmd_label_bg: D2D1_COLOR_F,
    pub scrollbar_thumb: D2D1_COLOR_F,
}

impl Palette {
    pub fn for_theme(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::GitHub => Self::github(),
            ThemeKind::Paper => Self::paper(),
        }
    }

    pub const fn github() -> Self {
        Self {
            kind: ThemeKind::GitHub,
            tabbar_bg: rgb(0xEDF1F6),
            tab_hover_bg: rgb(0xF6F8FB),
            tab_active_bg: rgb(0xFFFFFF),
            toolbar_bg: rgb(0xF8FAFD),
            chrome_border: rgb(0xDCE2EA),
            ui_text: rgb(0x1F2328),
            ui_muted: rgb(0x656D76),
            btn_hover: rgb(0xEAEEF2),
            seg_track_bg: rgb(0xE9EEF5),
            seg_active_bg: rgb(0xFFFFFF),
            accent: rgb(0x0969DA),
            accent_soft: rgb(0xDDF4FF),
            dirty_dot: rgb(0xD97706),
            update_green: rgb(0x16A34A),
            toc_bg: rgb(0xF9FAFB),
            gutter_bg: rgb(0xF8FAFC),
            gutter_text: rgb(0x8C959F),
            editor_bg_hex: 0xFFFFFF,
            editor_fg_hex: 0x1F2328,
            preview_surround_bg: rgb(0xFFFFFF),
            preview_page_bg: rgb(0xFFFFFF),
            preview_page_border: rgb(0xFFFFFF),
            is_paper_sheet: false,
            body_font: "Microsoft YaHei UI",
            mono_font: "Consolas",
            body_font_size: 15.0,
            line_height_factor: 1.66,
            md_text: rgb(0x1F2328),
            md_heading: rgb(0x1F2328),
            md_muted: rgb(0x59636E),
            md_link: rgb(0x0969DA),
            md_rule: rgb(0xD1D9E0),
            md_code_bg: rgb(0xF6F8FA),
            md_code_border: rgb(0xD8DEE4),
            md_inline_code_bg: rgba(0x818B98, 0.14),
            md_inline_code_fg: rgb(0x1F2328),
            md_quote_bg: rgba(0xF6F8FA, 0.55),
            md_quote_bar: rgb(0xD0D7DE),
            md_table_border: rgb(0xD0D7DE),
            md_table_header_bg: rgb(0xF6F8FA),
            md_table_alt_bg: rgb(0xF8FAFC),
            mmd_canvas_bg: rgb(0xFAFBFC),
            mmd_canvas_border: rgb(0xD8DEE4),
            mmd_node_bg: rgb(0xEEF6FF),
            mmd_node_alt_bg: rgb(0xF6F8FA),
            mmd_node_border: rgb(0x3B82F6),
            mmd_subgraph_bg: rgba(0xEFF6FF, 0.45),
            mmd_subgraph_border: rgb(0x93C5FD),
            mmd_line: rgb(0x475569),
            mmd_label_bg: rgb(0xFFFFFF),
            scrollbar_thumb: rgba(0x64748B, 0.35),
        }
    }

    pub const fn paper() -> Self {
        Self {
            kind: ThemeKind::Paper,
            tabbar_bg: rgb(0xE3DACB),
            tab_hover_bg: rgb(0xECE4D5),
            tab_active_bg: rgb(0xF2ECE0),
            toolbar_bg: rgb(0xF2ECE0),
            chrome_border: rgb(0xDDD3C0),
            ui_text: rgb(0x322A22),
            ui_muted: rgb(0x766858),
            btn_hover: rgb(0xE7DECB),
            seg_track_bg: rgb(0xE3D9C6),
            seg_active_bg: rgb(0xFCFAF4),
            accent: rgb(0x8C5A2B),
            accent_soft: rgb(0xEFE3CF),
            dirty_dot: rgb(0xC2410C),
            update_green: rgb(0x15803D),
            toc_bg: rgb(0xF6F0E4),
            gutter_bg: rgb(0xF5EFE2),
            gutter_text: rgb(0x9C8F7B),
            editor_bg_hex: 0xFCFAF4,
            editor_fg_hex: 0x2F2821,
            preview_surround_bg: rgb(0xE8E2D5),
            preview_page_bg: rgb(0xFBF8F1),
            preview_page_border: rgb(0xDFD5C2),
            is_paper_sheet: true,
            body_font: "SimSun",
            mono_font: "Consolas",
            body_font_size: 16.0,
            line_height_factor: 1.84,
            md_text: rgb(0x2B2520),
            md_heading: rgb(0x3A2A1C),
            md_muted: rgb(0x6E5D4F),
            md_link: rgb(0x8C5223),
            md_rule: rgb(0xC8B89B),
            md_code_bg: rgb(0xF3EDE0),
            md_code_border: rgb(0xDFD5C2),
            md_inline_code_bg: rgb(0xEFE7D8),
            md_inline_code_fg: rgb(0x5C3A1F),
            md_quote_bg: rgb(0xF4EEE2),
            md_quote_bar: rgb(0xB5976D),
            md_table_border: rgb(0xD9CCB6),
            md_table_header_bg: rgb(0xF2EADC),
            md_table_alt_bg: rgb(0xF7F2E8),
            mmd_canvas_bg: rgb(0xF5EFE3),
            mmd_canvas_border: rgb(0xDDD1BC),
            mmd_node_bg: rgb(0xEFE5D2),
            mmd_node_alt_bg: rgb(0xFAF5EA),
            mmd_node_border: rgb(0x9C7B52),
            mmd_subgraph_bg: rgba(0xEFE5D2, 0.4),
            mmd_subgraph_border: rgb(0xBFA582),
            mmd_line: rgb(0x6B5335),
            mmd_label_bg: rgb(0xFBF8F1),
            scrollbar_thumb: rgba(0x78634A, 0.36),
        }
    }
}
