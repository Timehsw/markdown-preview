//! On-demand exports. The caller supplies a snapshot; the editor and the original
//! Markdown file are never used as output streams.
mod docx;
mod pdf;
use crate::{
    markdown::{parse_markdown, MdBlock},
    render::export_image::ImageRenderer,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Pdf,
    Word,
}
impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Word => "docx",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Pdf => "PDF",
            Self::Word => "Word",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Standard,
    Business,
    Soe,
}
#[derive(Debug, Clone, Copy)]
struct Style {
    body_font: &'static str,
    title_font: &'static str,
    heading_fonts: [&'static str; 6],
    body_pt: f32,
    title_pt: f32,
    line_pt: f32,
    heading_pts: [f32; 6],
    margins_mm: [f32; 4],
    accent: u32,
    head_fill: u32,
    indent: bool,
}
impl Template {
    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "简洁标准",
            Self::Business => "商务正式",
            Self::Soe => "国企风格",
        }
    }
    fn style(self) -> Style {
        match self {
            Self::Standard => Style {
                body_font: "微软雅黑",
                title_font: "微软雅黑",
                heading_fonts: ["微软雅黑"; 6],
                body_pt: 10.5,
                title_pt: 21.,
                line_pt: 18.,
                heading_pts: [17., 15., 13., 12., 11., 10.5],
                margins_mm: [22., 22., 22., 22.],
                accent: 0x154B83,
                head_fill: 0xE8F1FA,
                indent: false,
            },
            Self::Business => Style {
                body_font: "宋体",
                title_font: "黑体",
                heading_fonts: ["黑体", "黑体", "黑体", "宋体", "宋体", "宋体"],
                body_pt: 12.,
                title_pt: 22.,
                line_pt: 21.,
                heading_pts: [18., 16., 14., 13., 12., 12.],
                margins_mm: [25.4, 25.4, 25.4, 25.4],
                accent: 0x213950,
                head_fill: 0xE9EEF2,
                indent: true,
            },
            // Client-facing reports, not a red-letter government issuance. Use fonts
            // available with Windows Chinese supplemental fonts, not proprietary families.
            Self::Soe => Style {
                body_font: "仿宋",
                title_font: "宋体",
                heading_fonts: ["黑体", "黑体", "楷体", "仿宋", "仿宋", "仿宋"],
                body_pt: 16.,
                title_pt: 22.,
                line_pt: 28.,
                heading_pts: [16., 16., 16., 16., 16., 16.],
                margins_mm: [37., 26., 35., 28.],
                accent: 0x000000,
                head_fill: 0xF0F0F0,
                indent: true,
            },
        }
    }
}
struct Picture {
    png: Vec<u8>,
    width: u32,
    height: u32,
}
type Media = HashMap<usize, Picture>;
fn collect(
    blocks: &mut [MdBlock],
    renderer: &mut Option<ImageRenderer>,
    media: &mut Media,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    for block in blocks {
        let line = block.line();
        match block {
            MdBlock::BlockQuote { blocks, .. } => collect(blocks, renderer, media, warnings)?,
            MdBlock::List { items, .. } => {
                for item in items {
                    collect(&mut item.blocks, renderer, media, warnings)?;
                }
            }
            MdBlock::Image { .. } | MdBlock::Mermaid { .. } => {
                if renderer.is_none() {
                    *renderer = Some(ImageRenderer::new()?);
                }
                let r = renderer.as_ref().unwrap();
                let res = match block {
                    MdBlock::Image {
                        resolved_path,
                        raw_url,
                        ..
                    } => r.image(resolved_path.as_deref(), raw_url),
                    MdBlock::Mermaid { code, .. } => r.diagram(code),
                    _ => unreachable!(),
                };
                match res {
                    Ok((png, width, height)) => {
                        // Inline images on the same source line must have independent media keys.
                        let key = media.len() + 1;
                        if let MdBlock::Image { line, .. } | MdBlock::Mermaid { line, .. } = block {
                            *line = key;
                        }
                        media.insert(key, Picture { png, width, height });
                    }
                    Err(reason) => {
                        warnings.push(format!("第 {line} 行：{reason}"));
                        *block = match block {
                            MdBlock::Mermaid { code, .. } => MdBlock::CodeBlock {
                                lang: "mermaid".into(),
                                code: std::mem::take(code),
                                line,
                            },
                            MdBlock::Image { alt, .. } => MdBlock::Paragraph {
                                line,
                                spans: vec![crate::markdown::InlineSpan::plain(format!(
                                    "[图片未能载入：{alt}]"
                                ))],
                            },
                            _ => unreachable!(),
                        };
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
static NEXT: AtomicU64 = AtomicU64::new(0);
/// Run on a dedicated export worker. Publish only a complete document on success.
pub fn write(
    source: &str,
    base: Option<&Path>,
    dest: &Path,
    format: Format,
    template: Template,
) -> Result<Vec<String>, String> {
    if !dest
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case(format.extension()))
    {
        return Err(format!("请选择 .{} 文件", format.extension()));
    }
    let dest = std::path::absolute(dest).map_err(|e| e.to_string())?;
    let parent = dest.parent().ok_or("无效的导出目录")?;
    let tmp = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = parent.join(format!(
            ".marklite-{}-{n}.{}",
            std::process::id(),
            format.extension()
        ));
        if !p.try_exists().map_err(|e| e.to_string())?
            && !p.as_os_str().eq_ignore_ascii_case(dest.as_os_str())
        {
            break Temp(p);
        }
    };
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| format!("无法初始化导出环境：{e}"))?;
    }
    let _com = Com;
    let mut doc = parse_markdown(source, base);
    let mut warnings = vec![];
    let mut media = Media::new();
    collect(&mut doc.blocks, &mut None, &mut media, &mut warnings)?;
    match format {
        Format::Word => docx::write(&tmp.0, &doc, template, &media)?,
        Format::Pdf => pdf::write(&tmp.0, &doc, template, &media)?,
    }
    if fs::metadata(&tmp.0).map_err(|e| e.to_string())?.len() == 0 {
        return Err("导出结果为空，已保留原文件".into());
    }
    fs::rename(&tmp.0, &dest)
        .map_err(|e| format!("无法写入 {}，请确认文件未被占用：{e}", dest.display()))?;
    Ok(warnings)
}
