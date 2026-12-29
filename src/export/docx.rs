//! Native WordprocessingML, without a template file, Office automation or HTML.
mod package;
mod styles;
use super::{Media, Style, Template};
use crate::markdown::{ColAlign, InlineSpan, MdBlock, ParsedDoc};
use package::Package;
use std::{fmt::Write, io, path::Path};
use styles::{mm, twips};

const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const TYPES: &str = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Default Extension="png" ContentType="image/png"/>
<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
<Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
<Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/>
<Override PartName="/word/footer1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml"/>
</Types>"#;

fn xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\r' | '\n' => out.push(c),
            '\0'..='\u{1f}' | '\u{fffe}' | '\u{ffff}' => out.push('\u{fffd}'),
            _ => out.push(c),
        }
    }
    out
}
fn text(out: &mut String, value: &str) {
    out.push_str(r#"<w:t xml:space="preserve">"#);
    for c in xml(value).chars() {
        match c {
            '\n' => out.push_str(r#"</w:t><w:br/><w:t xml:space="preserve">"#),
            '\t' => out.push_str(r#"</w:t><w:tab/><w:t xml:space="preserve">"#),
            '\r' => (),
            _ => out.push(c),
        }
    }
    out.push_str("</w:t>");
}
struct Document<'a> {
    body: String,
    rels: String,
    style: Style,
    shift: usize,
    media: &'a Media,
    zip: Package,
    numbering: String,
    nums: String,
    num: u32,
    pic: u32,
    link: u32,
}
impl Document<'_> {
    fn paragraph(&mut self, style: &str, props: &str, spans: &[InlineSpan]) {
        write!(
            self.body,
            r#"<w:p><w:pPr><w:pStyle w:val="{style}"/>{props}</w:pPr>"#
        )
        .unwrap();
        for span in spans {
            let f = &span.style;
            let link = f.link.as_deref().filter(|s| {
                ["http://", "https://", "mailto:"].iter().any(|scheme| {
                    s.get(..scheme.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
                })
            });
            if let Some(url) = link {
                self.link += 1;
                let id = self.link;
                write!(self.rels,r#"<Relationship Id="link{id}" Type="{R}/hyperlink" Target="{}" TargetMode="External"/>"#,xml(url)).unwrap();
                write!(self.body, r#"<w:hyperlink r:id="link{id}">"#).unwrap();
            }
            self.body += "<w:r><w:rPr>";
            if link.is_some() {
                self.body += r#"<w:rStyle w:val="Hyperlink"/>"#;
            }
            if f.code {
                self.body +=
                    r#"<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="宋体"/>"#;
            }
            if f.bold {
                self.body += "<w:b/>";
            }
            if f.italic {
                self.body += "<w:i/>";
            }
            if f.strike {
                self.body += "<w:strike/>";
            }
            if f.code {
                self.body += r#"<w:shd w:val="clear" w:fill="EEF1F4"/>"#;
            }
            self.body += "</w:rPr>";
            text(&mut self.body, &span.text);
            self.body += "</w:r>";
            if link.is_some() {
                self.body += "</w:hyperlink>";
            }
        }
        self.body += "</w:p>";
    }
    fn list(&mut self, start: Option<u64>, depth: usize) -> String {
        // A fresh numbering instance starts an independent list, including nested ones.
        self.num += 1;
        let id = self.num;
        let (kind, marker) = if start.is_some() {
            ("decimal", "%1.")
        } else {
            ("bullet", "•")
        };
        let start = start.unwrap_or(1).min(i32::MAX as u64);
        let step = twips(self.style.body_pt * 2.);
        let left = step * (depth.min(8) + 1) as u32;
        write!(self.numbering,r#"<w:abstractNum w:abstractNumId="{id}"><w:multiLevelType w:val="singleLevel"/><w:lvl w:ilvl="0"><w:start w:val="{start}"/><w:numFmt w:val="{kind}"/><w:lvlText w:val="{marker}"/><w:lvlJc w:val="left"/><w:pPr><w:tabs><w:tab w:val="num" w:pos="{left}"/></w:tabs><w:ind w:left="{left}" w:hanging="{step}"/></w:pPr></w:lvl></w:abstractNum>"#).unwrap();
        write!(
            self.nums,
            r#"<w:num w:numId="{id}"><w:abstractNumId w:val="{id}"/></w:num>"#
        )
        .unwrap();
        format!(r#"<w:numPr><w:ilvl w:val="0"/><w:numId w:val="{id}"/></w:numPr>"#)
    }
    fn width(&self) -> u32 {
        let [_, r, _, l] = self.style.margins_mm;
        mm(210.) - mm(r) - mm(l)
    }
    fn picture(&mut self, line: usize, alt: &str) -> io::Result<()> {
        let pic = self
            .media
            .get(&line)
            .ok_or_else(|| io::Error::other("缺少已解码的图片"))?;
        self.pic += 1;
        let id = self.pic;
        self.zip.png(id, &pic.png)?;
        let [t, _, b, _] = self.style.margins_mm;
        // 1 twip = 635 EMU. Fit in the printable area, leaving room for a heading.
        let scale = (self.width() as f64 / pic.width.max(1) as f64)
            .min(mm(297. - t - b - 25.) as f64 / pic.height.max(1) as f64)
            .min(15.0)
            * 635.;
        let cx = (pic.width as f64 * scale).round().max(1.) as u32;
        let cy = (pic.height as f64 * scale).round().max(1.) as u32;
        write!(
            self.rels,
            r#"<Relationship Id="image{id}" Type="{R}/image" Target="media/image{id}.png"/>"#
        )
        .unwrap();
        write!(self.body,r#"<w:p><w:pPr><w:pStyle w:val="Figure"/></w:pPr><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{id}" name="图片 {id}" descr="{}"/><wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect="1"/></wp:cNvGraphicFramePr><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="image{id}.png"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="image{id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#,xml(alt)).unwrap();
        Ok(())
    }
    fn table(
        &mut self,
        headers: &[Vec<InlineSpan>],
        rows: &[Vec<Vec<InlineSpan>>],
        alignments: &[ColAlign],
    ) {
        let width = self.width();
        let n = headers.len().max(1);
        let mut weights = vec![4u32; n];
        for row in std::iter::once(headers).chain(rows.iter().map(Vec::as_slice)) {
            for (w, c) in weights.iter_mut().zip(row) {
                let units: u32 = c
                    .iter()
                    .flat_map(|s| s.text.chars())
                    .take(30)
                    .map(|ch| if ch.is_ascii() { 1 } else { 2 })
                    .sum();
                *w = (*w).max(units.min(30));
            }
        }
        let total = weights.iter().sum::<u32>();
        let mut widths: Vec<_> = weights
            .iter()
            .map(|v| width / (2 * n as u32) + width * v / (2 * total))
            .collect();
        widths[n - 1] += width - widths.iter().sum::<u32>();
        write!(self.body,r#"<w:tbl><w:tblPr><w:tblW w:w="{width}" w:type="dxa"/><w:jc w:val="center"/><w:tblBorders>"#).unwrap();
        let color = if self.style.accent == 0 {
            "555555"
        } else {
            "ACBCCC"
        };
        for k in ["top", "left", "bottom", "right", "insideH", "insideV"] {
            write!(
                self.body,
                r#"<w:{k} w:val="single" w:sz="4" w:color="{color}"/>"#
            )
            .unwrap();
        }
        self.body += r#"</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="70" w:type="dxa"/><w:left w:w="90" w:type="dxa"/><w:bottom w:w="70" w:type="dxa"/><w:right w:w="90" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid>"#;
        for w in &widths {
            write!(self.body, r#"<w:gridCol w:w="{w}"/>"#).unwrap();
        }
        self.body += "</w:tblGrid>";
        for (i, row) in std::iter::once(headers)
            .chain(rows.iter().map(Vec::as_slice))
            .enumerate()
        {
            self.body += "<w:tr><w:trPr>";
            // Word can clip a non-splittable row taller than a page. Keep
            // short records together, but let long cells flow onto new pages.
            let compact = row.iter().zip(&widths).all(|(cell, &width)| {
                let columns = (width.saturating_sub(180) / twips(12.)).max(1) as usize;
                let mut lines = 1;
                let mut used = 0;
                for ch in cell.iter().flat_map(|s| s.text.chars()) {
                    if ch == '\n' || used >= columns {
                        lines += 1;
                        used = 0;
                    }
                    used += usize::from(ch != '\n');
                    if lines > 10 {
                        return false;
                    }
                }
                true
            });
            if compact {
                self.body += "<w:cantSplit/>";
            }
            if i == 0 {
                self.body += "<w:tblHeader/>";
            }
            self.body += "</w:trPr>";
            for (j, w) in widths.iter().enumerate() {
                write!(
                    self.body,
                    r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/>"#
                )
                .unwrap();
                if i == 0 {
                    write!(
                        self.body,
                        r#"<w:shd w:val="clear" w:fill="{:06X}"/>"#,
                        self.style.head_fill
                    )
                    .unwrap();
                }
                self.body += r#"<w:vAlign w:val="center"/></w:tcPr>"#;
                let align = match alignments.get(j) {
                    _ if i == 0 => "center",
                    Some(ColAlign::Right) => "right",
                    Some(ColAlign::Center) => "center",
                    _ => "left",
                };
                let keep = if i == 0 && !rows.is_empty() {
                    "<w:keepNext/>"
                } else {
                    ""
                };
                self.paragraph(
                    if i == 0 { "CellHeader" } else { "CellText" },
                    &format!(r#"{keep}<w:jc w:val="{align}"/>"#),
                    row.get(j).map(Vec::as_slice).unwrap_or_default(),
                );
                self.body += "</w:tc>";
            }
            self.body += "</w:tr>";
        }
        self.body += "</w:tbl>";
        // Prevent Word merging two adjacent tables.
        self.body += r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0" w:line="80" w:lineRule="exact"/></w:pPr></w:p>"#;
    }
    fn blocks(
        &mut self,
        blocks: &[MdBlock],
        depth: usize,
        quote: bool,
        first_title: bool,
    ) -> io::Result<()> {
        if depth > 80 {
            return Err(io::Error::other("文档嵌套层级过多"));
        }
        for (index, block) in blocks.iter().enumerate() {
            match block{
 MdBlock::Heading{level,spans,..}=>{if index==0&&first_title&&*level==1{self.paragraph("Title","",spans);}else{let lvl=(*level as usize).saturating_sub(self.shift).clamp(1,6);self.paragraph(&format!("Heading{lvl}"),"",spans);}}
 MdBlock::Paragraph{spans,..}=>self.paragraph(if quote{"Quote"}else{"BodyText"},"",spans),
 MdBlock::CodeBlock{code,..}=>self.paragraph("Code","",&[InlineSpan::plain(code.strip_suffix('\n').unwrap_or(code))]),
 MdBlock::Image{line,alt,..}=>self.picture(*line,alt)?,
 MdBlock::Mermaid{line,..}=>self.picture(*line,"Mermaid 图表")?,
 MdBlock::Rule{..}=>self.paragraph("Normal",r#"<w:pBdr><w:bottom w:val="single" w:sz="6" w:color="888888"/></w:pBdr><w:spacing w:after="120" w:line="100" w:lineRule="exact"/>"#,&[]),
 MdBlock::BlockQuote{alert,blocks,..}=>{if let Some(kind)=alert{self.paragraph("Quote","<w:keepNext/>",&[InlineSpan::plain(kind.title())]);}self.blocks(blocks,depth+1,true,false)?;}
 MdBlock::List{ordered_start,items,..}=>{
 let num=self.list(*ordered_start,depth);
 for item in items{
 let mut tail=&item.blocks[..];
 let first=if let Some((MdBlock::Paragraph{spans,..},rest))=tail.split_first(){tail=rest;spans.as_slice()}else{&[]};
 if let Some(done)=item.checked{
 let mut runs=vec![InlineSpan::plain(if done{"☑ "}else{"☐ "})];runs.extend_from_slice(first);
 self.paragraph("Normal",&format!(r#"<w:ind w:left="{}" w:hanging="360"/>"#,360*(depth.min(8)+1)),&runs);
 }else{self.paragraph("Normal",&num,first);}
 self.blocks(tail,depth+1,quote,false)?;
 }}
 MdBlock::Table{headers,rows,alignments,..}=>self.table(headers,rows,alignments),
 }
        }
        Ok(())
    }
}

pub(super) fn write(
    path: &Path,
    doc: &ParsedDoc,
    template: Template,
    media: &Media,
) -> Result<(), String> {
    generate(path, doc, template, media).map_err(|e| format!("生成 Word 文档失败：{e}"))
}
fn generate(path: &Path, doc: &ParsedDoc, template: Template, media: &Media) -> io::Result<()> {
    let title = matches!(doc.blocks.first(), Some(MdBlock::Heading { level: 1, .. }));
    let shift = usize::from(
        title
            && !doc
                .blocks
                .iter()
                .skip(1)
                .any(|b| matches!(b, MdBlock::Heading { level: 1, .. })),
    );
    let mut zip = Package::create(path)?;
    zip.xml("[Content_Types].xml", TYPES)?;
    zip.xml("_rels/.rels",&format!(r#"<Relationships xmlns="{REL}"><Relationship Id="main" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>"#))?;
    zip.xml("word/styles.xml", &styles::styles(template, shift))?;
    zip.xml("word/footer1.xml", &styles::footer(template))?;
    let mut d = Document {
        style: template.style(),
        shift,
        zip,
        media,
        link: 0,
        pic: 0,
        num: 0,
        nums: String::new(),
        numbering: format!(r#"<w:numbering xmlns:w="{W}">"#),
        rels: format!(
            r#"<Relationships xmlns="{REL}"><Relationship Id="styles" Type="{R}/styles" Target="styles.xml"/><Relationship Id="numbers" Type="{R}/numbering" Target="numbering.xml"/><Relationship Id="footer" Type="{R}/footer" Target="footer1.xml"/>"#
        ),
        body: format!(
            r#"<w:document xmlns:w="{W}" xmlns:r="{R}" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>"#
        ),
    };
    d.blocks(&doc.blocks, 0, false, title)?;
    if doc.blocks.is_empty() {
        d.body += "<w:p/>";
    }
    d.body += &styles::section(d.style);
    d.body += "</w:body></w:document>";
    d.rels += "</Relationships>";
    d.numbering += &d.nums;
    d.numbering += "</w:numbering>";
    d.zip.xml("word/numbering.xml", &d.numbering)?;
    d.zip.xml("word/_rels/document.xml.rels", &d.rels)?;
    d.zip.xml("word/document.xml", &d.body)?;
    d.zip.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{read::DeflateDecoder, Crc};
    use std::{collections::HashMap, fs, io::Read};

    // Read the directory, follow the corresponding local headers and verify
    // checksums. This also catches accidental ZIP offsets after changing parts.
    fn unpack(bytes: &[u8]) -> HashMap<String, String> {
        let mut parts = HashMap::new();
        let u16_at = |i: usize| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap()) as usize;
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let end = bytes.len() - 22;
        assert_eq!(&bytes[end..end + 4], b"PK\x05\x06");
        let mut pos = u32_at(end + 16);
        assert_eq!(pos + u32_at(end + 12), end);
        for _ in 0..u16_at(end + 10) {
            assert_eq!(&bytes[pos..pos + 4], b"PK\x01\x02");
            let n = u16_at(pos + 28);
            let name = std::str::from_utf8(&bytes[pos + 46..pos + 46 + n]).unwrap();
            let offset = u32_at(pos + 42);
            assert_eq!(&bytes[offset..offset + 4], b"PK\x03\x04");
            assert_eq!(&bytes[offset + 30..offset + 30 + n], name.as_bytes());
            let start = offset + 30 + n;
            let data = &bytes[start..start + u32_at(pos + 20)];
            let mut raw = Vec::new();
            match u16_at(pos + 10) {
                8 => {
                    DeflateDecoder::new(data).read_to_end(&mut raw).unwrap();
                }
                0 => raw.extend(data),
                _ => panic!("unexpected compression method"),
            }
            let mut crc = Crc::new();
            crc.update(&raw);
            assert_eq!(crc.sum() as usize, u32_at(pos + 16));
            assert_eq!(raw.len(), u32_at(pos + 24));
            parts.insert(name.to_owned(), String::from_utf8_lossy(&raw).into_owned());
            pos += 46 + n;
        }
        assert_eq!(pos, end);
        parts
    }
    #[test]
    fn tall_table_row_can_continue_on_next_page() {
        let text = format!(
            "|内容|\n|---|\n|普通记录|\n|{}行末|",
            "核验材料".repeat(500)
        );
        let doc = crate::markdown::parse_markdown(&text, None);
        let path =
            std::env::temp_dir().join(format!("marklite-{}-tall-row.docx", std::process::id()));
        write(&path, &doc, Template::Soe, &Media::new()).unwrap();
        let parts = unpack(&fs::read(&path).unwrap());
        fs::remove_file(path).unwrap();
        let body = &parts["word/document.xml"];
        let rows = body.split("<w:tr>").collect::<Vec<_>>();
        assert!(rows[2].contains("<w:cantSplit/>"));
        assert!(rows[3].contains("行末") && !rows[3].contains("<w:cantSplit/>"));
    }
    #[test]
    fn native_docx_styles_text_and_relations() {
        let source="# 方案 & 说明\n\n## 一、目标\n\n### （一）内容\n\n**重点** [示例](https://example.org/?x=1&y=2)\n\n3. 甲\n4. 乙\n\n|甲|乙|\n|---|---|\n|1|2|\n\n![图](demo.png)\n";
        let doc = crate::markdown::parse_markdown(source, None);
        let mut media = Media::new();
        let image = doc.blocks.last().unwrap();
        assert!(matches!(image, MdBlock::Image { .. }));
        media.insert(
            image.line(),
            super::super::Picture {
                width: 1,
                height: 1,
                png: crate::render::encode_rgba_to_png(1, 1, &[0, 0, 0, 255]).unwrap(),
            },
        );
        let path =
            std::env::temp_dir().join(format!("marklite-{}-docx-test.docx", std::process::id()));
        for template in [Template::Soe, Template::Standard, Template::Business] {
            write(&path, &doc, template, &media).unwrap();
            let bytes = fs::read(&path).unwrap();
            fs::remove_file(&path).unwrap();
            let parts = unpack(&bytes);
            let body = &parts["word/document.xml"];
            for item in [
                "方案 &amp; 说明",
                "w:val=\"Title\"",
                "w:val=\"Heading1\"",
                "w:val=\"Heading2\"",
                "<w:tblHeader/>",
                "<w:numPr>",
                "<w:hyperlink ",
                "<w:drawing>",
            ] {
                assert!(body.contains(item), "{item}");
            }
            assert!(parts.contains_key("word/media/image1.png"));
            assert!(parts["word/_rels/document.xml.rels"].contains("?x=1&amp;y=2"));
            assert!(parts["word/numbering.xml"].contains("<w:start w:val=\"3\"/>"));
            assert!(parts["word/footer1.xml"].contains(" PAGE "));
            let styles = &parts["word/styles.xml"];
            assert!(styles.contains("<w:outlineLvl w:val=\"0\"/>"));
            assert!(styles.contains(template.style().body_font));
            if template == Template::Soe {
                assert!(styles.contains("w:line=\"560\""));
                assert!(styles.contains("w:firstLineChars=\"200\""));
                assert!(styles.contains("w:eastAsia=\"楷体\""));
            }
        }
    }
}
