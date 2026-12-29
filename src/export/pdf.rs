//! A4 report layout. Use printer metrics and Unicode text, never screen captures.
mod device;
use super::{Media, Picture, Style, Template};
use crate::markdown::{ColAlign, InlineSpan, MdBlock, ParsedDoc};
use device::{Device, Font};
use std::path::Path;
type Result<T = ()> = std::result::Result<T, String>;

#[derive(Default)]
struct Line {
    runs: Vec<(Font, Vec<u16>, i32)>,
    width: i32,
}

// Avoid splitting surrogate pairs and keep punctuation next to its preceding
// character. Alphabetic identifiers break at a word boundary when possible.
fn breakpoint(text: &[u16], fit: usize) -> usize {
    if fit >= text.len() {
        return text.len();
    }
    let floor = if (0xd800..=0xdbff).contains(&text[0]) {
        2
    } else {
        1
    };
    let mut n = fit.max(floor);
    let at = |i| char::from_u32(text[i] as u32).unwrap_or('\u{fffd}');
    if n < text.len() && at(n - 1).is_ascii_alphanumeric() && at(n).is_ascii_alphanumeric() {
        let mut b = n;
        while b > 0 && at(b - 1).is_ascii_alphanumeric() {
            b -= 1;
        }
        if b > 0 && n - b < 24 {
            n = b;
        }
    }
    while n > floor
        && n < text.len()
        && ((0xdc00..=0xdfff).contains(&text[n])
            || "。，、；：？！）】》’”‰％,.!?)]".contains(at(n))
            || "（【《‘“([".contains(at(n - 1)))
    {
        n -= 1;
    }
    n.min(text.len())
}

impl Device {
    fn lines(
        &mut self,
        spans: &[InlineSpan],
        base: Font,
        width: i32,
        indent: i32,
    ) -> Result<Vec<Line>> {
        let mut lines = vec![Line {
            width: indent,
            ..Default::default()
        }];
        for span in spans {
            let mut f = base;
            f.bold |= span.style.bold;
            f.italic = span.style.italic;
            f.strike = span.style.strike;
            f.link = span.style.link.is_some();
            if span.style.code {
                f.family = "Consolas";
            }
            for (i, part) in span.text.split('\n').enumerate() {
                if i != 0 {
                    lines.push(Line::default());
                }
                let text: Vec<u16> = part
                    .trim_end_matches('\r')
                    .replace('\t', "    ")
                    .encode_utf16()
                    .collect();
                let mut remaining = &text[..];
                while !remaining.is_empty() {
                    let line = lines.last_mut().unwrap();
                    let fit = self.fit(f, remaining, width - line.width)?;
                    if fit == 0 && !line.runs.is_empty() {
                        lines.push(Line::default());
                        continue;
                    }
                    let n = breakpoint(remaining, fit);
                    let w = self.width(f, &remaining[..n])?;
                    line.runs.push((f, remaining[..n].to_owned(), w));
                    line.width += w;
                    remaining = &remaining[n..];
                    if !remaining.is_empty() {
                        lines.push(Line::default());
                    }
                }
            }
        }
        Ok(lines)
    }
    fn draw_line(&mut self, line: &Line, x: i32, y: i32, h: i32, color: u32) -> Result {
        let mut xx = x + line.width - line.runs.iter().map(|r| r.2).sum::<i32>();
        for (f, s, w) in &line.runs {
            self.text(
                *f,
                xx,
                y + (h - f.size * 6 / 5) / 2,
                if f.link { 0x19538B } else { color },
                s,
            )?;
            xx += w;
        }
        Ok(())
    }
}

struct Report<'a> {
    d: Device,
    template: Template,
    style: Style,
    media: &'a Media,
    width: i32,
    left: i32,
    top: i32,
    end: i32,
    y: i32,
    page: usize,
    rule: i32,
    ink: u32,
    body: Font,
    lh: i32,
}
impl Report<'_> {
    fn next_page(&mut self) -> Result {
        if self.page != 0 {
            self.d.end_page()?;
        }
        self.d.start_page()?;
        self.page += 1;
        self.y = self.top;
        let soe = self.template == Template::Soe;
        let footer = if soe {
            format!("— {} —", self.page)
        } else {
            format!("第 {} 页", self.page)
        };
        let text: Vec<_> = footer.encode_utf16().collect();
        let font = Font::new("宋体", self.d.pt(if soe { 14. } else { 10. }), false);
        let w = self.d.width(font, &text)?;
        let x = if soe {
            if self.page % 2 == 1 {
                self.width - w - font.size
            } else {
                font.size
            }
        } else {
            (self.width - w) / 2
        };
        let y = (self.end + self.d.page_h - self.d.offset_y - font.size) / 2;
        self.d.text(
            font,
            self.left + x,
            y,
            if soe { 0 } else { 0x526376 },
            &text,
        )
    }
    fn room(&mut self, height: i32) -> Result {
        if self.y > self.top && self.y + height > self.end {
            self.next_page()?;
        }
        Ok(())
    }
    fn image_size(&self, p: &Picture, width: i32) -> Result<(i32, i32)> {
        if p.width == 0 || p.height == 0 || p.width as u64 * p.height as u64 > 64_000_000 {
            return Err("PDF 图片尺寸超出限制".into());
        }
        let scale = (width as f32 / p.width as f32)
            .min((self.end - self.top - self.lh * 2) as f32 / p.height as f32)
            .min(self.d.dpi as f32 / 96.);
        Ok((
            ((p.width as f32 * scale) as i32).max(1),
            ((p.height as f32 * scale) as i32).max(1),
        ))
    }
    fn blocks(
        &mut self,
        blocks: &[MdBlock],
        indent: i32,
        quote: bool,
        mut marker: Option<String>,
        root: bool,
    ) -> Result {
        let indent = indent.min(self.width / 3);
        let x = self.left + indent;
        let width = self.width - indent;
        let gap = self.d.pt(5.);
        for (i, block) in blocks.iter().enumerate() {
            if !matches!(block, MdBlock::Paragraph { .. }) {
                if let Some(m) = marker.take() {
                    self.room(self.lh * 2)?;
                    self.d.text(
                        self.body,
                        x,
                        self.y,
                        self.ink,
                        &m.encode_utf16().collect::<Vec<_>>(),
                    )?;
                    self.y += self.lh;
                }
            }
            match block {
                MdBlock::Heading { level, spans, .. } => {
                    let title = root && i == 0 && *level == 1;
                    let idx = level.saturating_sub(1).min(5) as usize;
                    let s = self.style;
                    let (family, pt) = if title {
                        (s.title_font, s.title_pt)
                    } else {
                        (s.heading_fonts[idx], s.heading_pts[idx])
                    };
                    let f = Font::new(
                        family,
                        self.d.pt(pt),
                        title || self.template != Template::Soe || idx >= 2,
                    );
                    let lh = self.d.pt((pt * 1.5).max(s.line_pt));
                    let start = if !title && self.template == Template::Soe {
                        2 * self.body.size
                    } else {
                        0
                    };
                    let lines = self.d.lines(spans, f, width, start)?;
                    // Formal reports use a continuous 28-point baseline grid.
                    let formal = self.template == Template::Soe;
                    let before = if title || formal { 0 } else { gap * 2 };
                    let after = if title {
                        gap * 3
                    } else if formal {
                        0
                    } else {
                        gap
                    };
                    let keep = match blocks.get(i + 1) {
                        None => 0,
                        Some(MdBlock::Image { line, .. } | MdBlock::Mermaid { line, .. }) => {
                            self.media.get(line).map_or(self.lh * 2, |pic| {
                                self.image_size(pic, width).map_or(self.lh * 2, |(_, h)| h)
                            })
                        }
                        Some(MdBlock::Table { .. }) => self.lh * 3,
                        Some(MdBlock::Heading { .. }) => self.lh * 4,
                        _ => self.lh * 2,
                    };
                    self.room(lines.len() as i32 * lh + before + after + keep)?;
                    if self.y != self.top {
                        self.y += before;
                    }
                    for l in &lines {
                        self.room(lh)?;
                        self.d.draw_line(
                            l,
                            if title { x + (width - l.width) / 2 } else { x },
                            self.y,
                            lh,
                            s.accent,
                        )?;
                        self.y += lh;
                    }
                    self.y += after;
                }
                MdBlock::Paragraph { spans, .. } => {
                    let m = marker.take();
                    let mut offset = 0;
                    let marker_font = if m.as_deref() == Some("•") {
                        Font::new("Segoe UI", self.body.size, false)
                    } else {
                        self.body
                    };
                    if let Some(ref mark) = m {
                        offset = self
                            .d
                            .width(marker_font, &mark.encode_utf16().collect::<Vec<_>>())?
                            + self.body.size / 2;
                    }
                    let first = if self.style.indent && !quote && indent == 0 && m.is_none() {
                        self.body.size * 2
                    } else {
                        0
                    };
                    let lines = self.d.lines(spans, self.body, width - offset, first)?;
                    if lines.len() > 1 {
                        self.room(self.lh * 2)?;
                    }
                    for (n, line) in lines.iter().enumerate() {
                        self.room(if lines.len() - n == 2 {
                            self.lh * 2
                        } else {
                            self.lh
                        })?;
                        if n == 0 {
                            if let Some(ref mark) = m {
                                self.d.text(
                                    marker_font,
                                    x,
                                    self.y + (self.lh - self.body.size * 6 / 5) / 2,
                                    self.ink,
                                    &mark.encode_utf16().collect::<Vec<_>>(),
                                )?;
                            }
                        }
                        if quote {
                            self.d.fill(
                                x - gap,
                                self.y,
                                self.rule * 3,
                                self.lh,
                                self.style.accent,
                            )?;
                        }
                        self.d
                            .draw_line(line, x + offset, self.y, self.lh, self.ink)?;
                        self.y += self.lh;
                    }
                    if self.template != Template::Soe {
                        self.y += gap;
                    }
                }
                MdBlock::List {
                    ordered_start,
                    items,
                    ..
                } => {
                    for (j, item) in items.iter().enumerate() {
                        let mark = match (item.checked, ordered_start) {
                            (Some(true), _) => "[x]".to_string(),
                            (Some(false), _) => "[ ]".to_string(),
                            (_, Some(n)) => format!("{}.", n.saturating_add(j as u64)),
                            _ => "•".into(),
                        };
                        self.blocks(
                            &item.blocks,
                            indent + self.body.size,
                            quote,
                            Some(mark),
                            false,
                        )?;
                    }
                }
                MdBlock::BlockQuote { alert, blocks, .. } => {
                    if let Some(a) = alert {
                        self.room(self.lh * 2)?;
                        self.d.text(
                            Font {
                                bold: true,
                                ..self.body
                            },
                            x + gap,
                            self.y,
                            self.style.accent,
                            &a.title().encode_utf16().collect::<Vec<_>>(),
                        )?;
                        self.y += self.lh;
                    }
                    self.blocks(blocks, indent + self.body.size, true, None, false)?;
                }
                MdBlock::CodeBlock { code, .. } => {
                    let f = Font::new("Consolas", self.d.pt(10.), false);
                    let lh = self.d.pt(15.);
                    for part in code.lines() {
                        for l in self
                            .d
                            .lines(&[InlineSpan::plain(part)], f, width - gap * 2, 0)?
                        {
                            self.room(lh)?;
                            self.d.fill(x, self.y, width, lh, 0xF4F5F6)?;
                            self.d.draw_line(&l, x + gap, self.y, lh, self.ink)?;
                            self.y += lh;
                        }
                    }
                    self.y += gap;
                }
                MdBlock::Rule { .. } => {
                    self.room(gap * 2)?;
                    self.d
                        .fill(x, self.y + gap, width, self.rule, self.style.accent)?;
                    self.y += gap * 2;
                }
                MdBlock::Image { line, .. } | MdBlock::Mermaid { line, .. } => {
                    let pic = self
                        .media
                        .get(line)
                        .ok_or_else(|| format!("第 {line} 行缺少图片数据"))?;
                    let (w, h) = self.image_size(pic, width)?;
                    self.room(h)?;
                    self.d.image(pic, x + (width - w) / 2, self.y, w, h)?;
                    self.y += h + gap;
                }
                MdBlock::Table {
                    alignments,
                    headers,
                    rows,
                    ..
                } => {
                    self.table(x, width, alignments, headers, rows)?;
                    self.y += gap;
                }
            }
        }
        Ok(())
    }
}

mod table;
pub(super) fn write(path: &Path, doc: &ParsedDoc, template: Template, media: &Media) -> Result {
    let d = Device::begin(path)?;
    let style = template.style();
    let [mt, mr, mb, ml] = style.margins_mm;
    let top = d.mm(mt) - d.offset_y;
    let left = d.mm(ml) - d.offset_x;
    let width = d.page_w - d.mm(ml + mr);
    let end = d.page_h - d.mm(mb) - d.offset_y;
    let mut report = Report {
        body: Font::new(style.body_font, d.pt(style.body_pt), false),
        lh: d.pt(style.line_pt),
        rule: d.pt(0.5).max(1),
        ink: if template == Template::Soe {
            0
        } else {
            0x20272F
        },
        d,
        template,
        style,
        media,
        width,
        left,
        top,
        end,
        y: top,
        page: 0,
    };
    report.next_page()?;
    report.blocks(&doc.blocks, 0, false, None, true)?;
    report.d.end_page()?;
    report.d.finish(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "需要 Microsoft Print to PDF；仅手动验证本地虚拟驱动"]
    fn print_a4_reports() {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join("pdf-smoke");
        std::fs::create_dir_all(&root).unwrap();
        let mut source=String::from("# 采购数字化平台建设方案\n\n## 一、建设目标\n\n本次调研覆盖集团12家子公司，**重点关注** 采购需求归集、招标文件编制、评标记录归档三个环节。首批计划将试点准备时间从 5 个工作日缩短至 3 个工作日，并分阶段推广至全集团。\n\n### （一）流程说明\n\n```mermaid\nflowchart LR\nA[业务提交] --> B[部门审核] --> C[集团审批]\n```\n\n- 审批结果自动归档。\n- 支持导出 PDF 与 Word。\n\n## 二、试点计划\n\n| 序号 | 责任部门 | 验收目标 |\n|---:|:---|:---|\n");
        for i in 1..=60 {
            source.push_str(&format!(
                "| {i} | 采购管理中心 | 每月核对采购档案和审批记录 |\n"
            ));
        }
        source.push_str("\n## 三、验收标准\n\nArchive 2026 / Project status: Passed.\n");
        for template in [Template::Soe, Template::Standard, Template::Business] {
            let path = root.join(format!("{}.pdf", template.name()));
            let warnings =
                crate::export::write(&source, None, &path, crate::export::Format::Pdf, template)
                    .unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(std::fs::metadata(path).unwrap().len() > 1024);
        }
    }
    #[test]
    fn punctuation_and_pairs() {
        for (s, n, want) in [
            ("文档，测试", 2, 1),
            ("文件😀汉字", 3, 2),
            ("abc defgh", 6, 4),
            ("（甲）", 3, 3),
        ] {
            assert_eq!(breakpoint(&s.encode_utf16().collect::<Vec<_>>(), n), want);
        }
    }
}
