//! OOXML paragraph/character styles and A4 section properties. Dimensions in
//! paragraph properties are twips, whereas font sizes are half-points.
use super::{Style, Template, R, W};
use std::fmt::Write;

pub(super) fn twips(pt: f32) -> u32 {
    (20. * pt).round() as u32
}
pub(super) fn mm(mm: f32) -> u32 {
    (1440. * mm / 25.4).round() as u32
}
fn half(pt: f32) -> u32 {
    (2. * pt).round() as u32
}
fn run(east: &str, latin: &str, size: f32, color: u32, bold: bool) -> String {
    let bold = if bold { "<w:b/>" } else { "" };
    let size = half(size);
    format!(
        r#"<w:rPr><w:rFonts w:ascii="{latin}" w:hAnsi="{latin}" w:eastAsia="{east}" w:cs="{latin}"/>{bold}<w:color w:val="{color:06X}"/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/><w:lang w:val="en-US" w:eastAsia="zh-CN"/></w:rPr>"#
    )
}
fn para(id: &str, name: &str, fmt: &str, font: &str) -> String {
    let base = if id == "Normal" {
        ""
    } else {
        r#"<w:basedOn w:val="Normal"/><w:next w:val="Normal"/>"#
    };
    let default = if id == "Normal" {
        r#" w:default="1""#
    } else {
        ""
    };
    format!(
        r#"<w:style w:type="paragraph"{default} w:styleId="{id}"><w:name w:val="{name}"/>{base}<w:qFormat/><w:pPr>{fmt}</w:pPr>{font}</w:style>"#
    )
}
pub(super) fn styles(template: Template, shift: usize) -> String {
    let s = template.style();
    let soe = template == Template::Soe;
    let accent = s.accent;
    let latin = if template == Template::Standard {
        "Arial"
    } else {
        "Times New Roman"
    };
    let font = run(s.body_font, latin, s.body_pt, 0x000000, false);
    let mut out = format!(
        r#"<w:styles xmlns:w="{W}"><w:docDefaults><w:rPrDefault>{font}</w:rPrDefault><w:pPrDefault><w:pPr/></w:pPrDefault></w:docDefaults>"#
    );
    let base = format!(
        r#"<w:widowControl/><w:wordWrap/><w:snapToGrid w:val="0"/><w:spacing w:before="0" w:after="{}" w:line="{}" w:lineRule="exact"/><w:jc w:val="both"/>"#,
        if soe { 0 } else { 100 },
        twips(s.line_pt)
    );
    out += &para("Normal", "Normal", &base, &font);
    let indent = if s.indent {
        format!(
            r#"<w:ind w:firstLine="{}" w:firstLineChars="200"/>"#,
            twips(2. * s.body_pt)
        )
    } else {
        String::new()
    };
    out += &para("BodyText", "Body Text", &indent, "");
    let title = format!(
        r#"<w:keepNext/><w:keepLines/><w:spacing w:before="0" w:after="{}" w:line="{}" w:lineRule="exact"/><w:jc w:val="center"/>"#,
        if soe { 400 } else { 260 },
        twips(s.title_pt * 1.55)
    );
    out += &para(
        "Title",
        "Title",
        &title,
        &run(s.title_font, latin, s.title_pt, accent, true),
    );
    for i in 0..6 {
        let k = (i + shift).min(5);
        let pt = s.heading_pts[k];
        let n = i + 1;
        let line = twips(s.line_pt.max(pt * 1.4));
        let hanging = if soe { &indent[..] } else { "" };
        let fmt = format!(
            r#"<w:keepNext/><w:keepLines/><w:spacing w:before="{}" w:after="{}" w:line="{line}" w:lineRule="exact"/>{hanging}<w:jc w:val="left"/><w:outlineLvl w:val="{i}"/>"#,
            if soe {
                0
            } else if i == 0 {
                220
            } else {
                140
            },
            if soe { 0 } else { 80 }
        );
        out += &para(
            &format!("Heading{n}"),
            &format!("heading {n}"),
            &fmt,
            &run(s.heading_fonts[k], latin, pt, accent, true),
        );
    }
    let size = if soe { 12. } else { 10.5 };
    let cell = format!(
        r#"<w:spacing w:before="0" w:after="0" w:line="{}" w:lineRule="atLeast"/><w:jc w:val="left"/>"#,
        twips(size * 1.42)
    );
    out += &para(
        "CellText",
        "表格正文",
        &cell,
        &run(
            if soe { "宋体" } else { s.body_font },
            latin,
            size,
            0,
            false,
        ),
    );
    out += &para(
        "CellHeader",
        "表格标题",
        &cell,
        &run(
            if soe { "黑体" } else { s.body_font },
            latin,
            size,
            accent,
            true,
        ),
    );
    let quote = format!(
        r#"<w:pBdr><w:left w:val="single" w:sz="16" w:space="6" w:color="{accent:06X}"/></w:pBdr><w:ind w:left="300" w:right="100"/>"#
    );
    out += &para("Quote", "Quote", &quote, "");
    out += &para(
        "Code",
        "代码",
        r#"<w:shd w:val="clear" w:fill="F4F5F6"/><w:spacing w:before="80" w:after="80" w:line="300" w:lineRule="atLeast"/><w:ind w:left="100" w:right="100"/><w:jc w:val="left"/>"#,
        &run("宋体", "Consolas", 10., 0x20282E, false),
    );
    out += &para(
        "Figure",
        "插图",
        r#"<w:spacing w:before="100" w:after="100" w:line="240" w:lineRule="auto"/><w:jc w:val="center"/>"#,
        "",
    );
    out += &para(
        "Footer",
        "footer",
        r#"<w:spacing w:before="0" w:after="0" w:line="320" w:lineRule="atLeast"/><w:jc w:val="center"/>"#,
        &run(
            "宋体",
            "Times New Roman",
            if soe { 14. } else { 10. },
            if soe { 0 } else { 0x555555 },
            false,
        ),
    );
    write!(out,r#"<w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="{accent:06X}"/><w:u w:val="single"/></w:rPr></w:style></w:styles>"#).unwrap();
    out
}

pub(super) fn footer(t: Template) -> String {
    let (left, right) = if t == Template::Soe {
        ("— ", " —")
    } else {
        ("", "")
    };
    format!(
        r#"<w:ftr xmlns:w="{W}"><w:p><w:pPr><w:pStyle w:val="Footer"/></w:pPr><w:r><w:t xml:space="preserve">{left}</w:t></w:r><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple><w:r><w:t xml:space="preserve">{right}</w:t></w:r></w:p></w:ftr>"#
    )
}
pub(super) fn section(s: Style) -> String {
    let [t, r, b, l] = s.margins_mm.map(mm);
    let h = mm(297.);
    let w = mm(210.);
    let footer = mm(if s.body_pt >= 16. { 19. } else { 12.7 });
    format!(
        r#"<w:sectPr xmlns:r="{R}"><w:footerReference w:type="default" r:id="footer"/><w:pgSz w:w="{w}" w:h="{h}"/><w:pgMar w:top="{t}" w:right="{r}" w:bottom="{b}" w:left="{l}" w:header="720" w:footer="{footer}" w:gutter="0"/></w:sectPr>"#
    )
}
