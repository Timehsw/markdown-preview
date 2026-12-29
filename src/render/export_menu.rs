//! Export is a one-click choice of both output format and layout. Ctrl+P shows
//! the same list restricted to PDF so both entry points keep the same ordering.
use super::{recent::MenuRow, NativeRenderer, ThemeKind, UiHit};
use crate::export::{Format, Template};

type Choice = (Format, Template);

fn options(pdf_only: bool) -> Vec<(MenuRow, Option<Choice>)> {
    let mut entries = Vec::with_capacity(if pdf_only { 4 } else { 8 });
    for (format, header, badge) in [
        (Format::Pdf, "导出为 PDF    ·    固定版式，便于传阅", "PDF"),
        (Format::Word, "导出为 Word    ·    可继续编辑与批注", "DOCX"),
    ] {
        if pdf_only && format != Format::Pdf {
            continue;
        }
        entries.push((MenuRow::Header(header), None));
        for (template, detail) in [
            (Template::Soe, "三号仿宋，28 磅行距 · 汇报与呈报材料"),
            (
                Template::Business,
                "黑体标题，宋体正文 · 项目方案与会议纪要",
            ),
            (
                Template::Standard,
                "微软雅黑，蓝色标题 · 产品需求与技术文档",
            ),
        ] {
            entries.push((
                MenuRow::Item {
                    name: template.name().into(),
                    detail: detail.into(),
                    badge: Some(badge),
                },
                Some((format, template)),
            ));
        }
    }
    entries
}

impl NativeRenderer {
    pub fn export_menu(
        &self,
        theme: ThemeKind,
        dpi: u32,
        pdf_only: bool,
    ) -> Result<Option<Choice>, String> {
        let anchor = self
            .ui_hits
            .iter()
            .find(|z| matches!(z.hit, UiHit::BtnExport))
            .ok_or("无法定位导出按钮")?
            .rect;
        let (rows, choices): (Vec<_>, Vec<_>) = options(pdf_only).into_iter().unzip();
        let selected = self.file_popup(anchor, theme, dpi, 310., rows)?;
        Ok(selected.and_then(|i| choices.get(i).copied().flatten()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn template_rows_never_shift_across_disabled_headers() {
        let choices = |pdf_only| {
            options(pdf_only)
                .into_iter()
                .map(|(_, choice)| choice)
                .collect::<Vec<_>>()
        };
        let mut expected = vec![
            None,
            Some((Format::Pdf, Template::Soe)),
            Some((Format::Pdf, Template::Business)),
            Some((Format::Pdf, Template::Standard)),
        ];
        assert_eq!(choices(true), expected);
        expected.extend([
            None,
            Some((Format::Word, Template::Soe)),
            Some((Format::Word, Template::Business)),
            Some((Format::Word, Template::Standard)),
        ]);
        assert_eq!(choices(false), expected);
    }
}
