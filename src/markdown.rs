use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocItem {
    pub level: u8,
    pub text: String,
    pub id: String,
    pub line: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl AlertKind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Note => "NOTE · 备注",
            Self::Tip => "TIP · 提示",
            Self::Important => "IMPORTANT · 重要",
            Self::Warning => "WARNING · 注意",
            Self::Caution => "CAUTION · 警告",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub text: String,
    pub style: InlineStyle,
}

impl InlineSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: InlineStyle::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<MdBlock>,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum MdBlock {
    Heading {
        level: u8,
        id: String,
        spans: Vec<InlineSpan>,
        line: usize,
    },
    Paragraph {
        spans: Vec<InlineSpan>,
        line: usize,
    },
    CodeBlock {
        lang: String,
        code: String,
        line: usize,
    },
    Mermaid {
        code: String,
        line: usize,
    },
    BlockQuote {
        alert: Option<AlertKind>,
        blocks: Vec<MdBlock>,
        line: usize,
    },
    List {
        ordered_start: Option<u64>,
        items: Vec<ListItem>,
        line: usize,
    },
    Table {
        alignments: Vec<ColAlign>,
        headers: Vec<Vec<InlineSpan>>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
        line: usize,
    },
    Image {
        alt: String,
        raw_url: String,
        resolved_path: Option<PathBuf>,
        line: usize,
    },
    Rule {
        line: usize,
    },
}

impl MdBlock {
    pub fn line(&self) -> usize {
        match self {
            Self::Heading { line, .. }
            | Self::Paragraph { line, .. }
            | Self::CodeBlock { line, .. }
            | Self::Mermaid { line, .. }
            | Self::BlockQuote { line, .. }
            | Self::List { line, .. }
            | Self::Table { line, .. }
            | Self::Image { line, .. }
            | Self::Rule { line } => *line,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParsedDoc {
    pub blocks: Vec<MdBlock>,
    pub toc: Vec<TocItem>,
    pub word_count: usize,
    pub line_count: usize,
}

fn build_line_starts(src: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (idx, b) in src.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn offset_to_line(line_starts: &[usize], offset: usize) -> usize {
    match line_starts.binary_search(&offset) {
        Ok(idx) => idx + 1,
        Err(idx) => idx,
    }
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "section".to_string()
    } else {
        trimmed
    }
}

fn is_mermaid_lang(info: &str) -> bool {
    let first = info.split_whitespace().next().unwrap_or("");
    matches!(
        first.to_ascii_lowercase().as_str(),
        "mermaid" | "flowchart" | "mmd"
    )
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Resolve a Markdown image URL into a local `PathBuf` when it refers to disk,
/// or `None` when it is an `http(s)://` / `data:` URL.
pub fn resolve_image_path(dest: &str, base_dir: Option<&Path>) -> Option<PathBuf> {
    let trimmed = dest.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("data:") {
        return None;
    }

    let raw = if lower.starts_with("file:///") {
        percent_decode(&trimmed[8..])
    } else if lower.starts_with("file://") {
        percent_decode(&trimmed[7..])
    } else {
        percent_decode(trimmed)
    };

    // Strip leading slash on `/D:/path/img.png`
    let cleaned = if raw.len() >= 3
        && raw.starts_with('/')
        && raw.as_bytes()[1].is_ascii_alphabetic()
        && raw.as_bytes()[2] == b':'
    {
        &raw[1..]
    } else {
        raw.as_str()
    };

    let p = Path::new(cleaned);
    if p.is_absolute() {
        return Some(p.to_path_buf());
    }

    let normalized = cleaned.replace('\\', "/");
    if let Some(dir) = base_dir {
        let candidate = dir.join(&normalized);
        if candidate.exists() {
            return Some(candidate);
        }
        return Some(dir.join(cleaned));
    }
    if let Ok(cwd) = std::env::current_dir() {
        return Some(cwd.join(&normalized));
    }
    Some(PathBuf::from(cleaned))
}

fn count_words(src: &str) -> usize {
    let mut cjk = 0usize;
    let mut in_word = false;
    let mut words = 0usize;
    for ch in src.chars() {
        if is_cjk(ch) {
            cjk += 1;
            in_word = false;
        } else if ch.is_alphanumeric() {
            if !in_word {
                words += 1;
                in_word = true;
            }
        } else {
            in_word = false;
        }
    }
    cjk + words
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn map_alert_kind(k: BlockQuoteKind) -> AlertKind {
    match k {
        BlockQuoteKind::Note => AlertKind::Note,
        BlockQuoteKind::Tip => AlertKind::Tip,
        BlockQuoteKind::Important => AlertKind::Important,
        BlockQuoteKind::Warning => AlertKind::Warning,
        BlockQuoteKind::Caution => AlertKind::Caution,
    }
}

fn map_align(a: Alignment) -> ColAlign {
    match a {
        Alignment::None | Alignment::Left => ColAlign::Left,
        Alignment::Center => ColAlign::Center,
        Alignment::Right => ColAlign::Right,
    }
}

enum Container {
    Root(Vec<MdBlock>),
    BlockQuote {
        alert: Option<AlertKind>,
        line: usize,
        blocks: Vec<MdBlock>,
    },
    List {
        ordered_start: Option<u64>,
        line: usize,
        items: Vec<ListItem>,
    },
    Item {
        checked: Option<bool>,
        line: usize,
        blocks: Vec<MdBlock>,
        inline_buf: Vec<InlineSpan>,
    },
}

impl Container {
    fn push_block(&mut self, block: MdBlock) {
        match self {
            Self::Root(b) | Self::BlockQuote { blocks: b, .. } => b.push(block),
            Self::Item {
                blocks,
                inline_buf,
                line,
                ..
            } => {
                if !inline_buf.is_empty() {
                    let spans = std::mem::take(inline_buf);
                    blocks.push(MdBlock::Paragraph { spans, line: *line });
                }
                blocks.push(block);
            }
            Self::List { items, .. } => {
                if let Some(last) = items.last_mut() {
                    last.blocks.push(block);
                }
            }
        }
    }
}

fn push_span(spans: &mut Vec<InlineSpan>, text: &str, style: &InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if &last.style == style {
            last.text.push_str(text);
            return;
        }
    }
    spans.push(InlineSpan {
        text: text.to_string(),
        style: style.clone(),
    });
}

fn spans_plain_text(spans: &[InlineSpan]) -> String {
    let mut s = String::new();
    for sp in spans {
        s.push_str(&sp.text);
    }
    s.trim().to_string()
}

pub fn parse_markdown(markdown: &str, base_dir: Option<&Path>) -> ParsedDoc {
    let markdown = markdown.strip_prefix('\u{feff}').unwrap_or(markdown);

    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_FOOTNOTES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_HEADING_ATTRIBUTES);
    options.insert(Options::ENABLE_GFM);

    let line_starts = build_line_starts(markdown);
    let line_count = line_starts.len();
    let word_count = count_words(markdown);

    let parser = Parser::new_ext(markdown, options).into_offset_iter();

    let mut stack: Vec<Container> = vec![Container::Root(Vec::new())];
    let mut toc: Vec<TocItem> = Vec::new();

    // Active leaf states
    let mut in_heading: Option<(u8, usize, Vec<InlineSpan>)> = None;
    let mut in_paragraph: Option<(usize, Vec<InlineSpan>, Vec<MdBlock>)> = None;
    let mut in_code: Option<(String, usize, String)> = None;
    let mut in_image: Option<(String, usize, String)> = None; // (dest_url, line, alt_acc)

    // Table state
    struct TableAcc {
        alignments: Vec<ColAlign>,
        in_head: bool,
        headers: Vec<Vec<InlineSpan>>,
        rows: Vec<Vec<Vec<InlineSpan>>>,
        cur_row: Vec<Vec<InlineSpan>>,
        cur_cell: Vec<InlineSpan>,
        line: usize,
    }
    let mut in_table: Option<TableAcc> = None;

    let mut style = InlineStyle::default();
    let mut bold_depth = 0u32;
    let mut italic_depth = 0u32;
    let mut strike_depth = 0u32;

    for (event, range) in parser {
        let line = offset_to_line(&line_starts, range.start);

        // Inside fenced / indented code block
        if let Some((ref _lang, _start_line, ref mut buf)) = in_code {
            match event {
                Event::Text(t) => buf.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let (lang, start_line, mut code) = in_code.take().unwrap();
                    if code.ends_with('\n') {
                        code.pop();
                        if code.ends_with('\r') {
                            code.pop();
                        }
                    }
                    let block = if is_mermaid_lang(&lang) {
                        MdBlock::Mermaid {
                            code,
                            line: start_line,
                        }
                    } else {
                        let clean_lang = lang.split_whitespace().next().unwrap_or("").to_string();
                        MdBlock::CodeBlock {
                            lang: clean_lang,
                            code,
                            line: start_line,
                        }
                    };
                    if let Some(top) = stack.last_mut() {
                        top.push_block(block);
                    }
                }
                _ => {}
            }
            continue;
        }

        // Inside Image tag (collect alt text)
        if let Some((ref _url, _img_line, ref mut alt_buf)) = in_image {
            match event {
                Event::Text(t) | Event::Code(t) => alt_buf.push_str(&t),
                Event::SoftBreak | Event::HardBreak => alt_buf.push(' '),
                Event::End(TagEnd::Image) => {
                    let (raw_url, img_line, alt) = in_image.take().unwrap();
                    let resolved_path = resolve_image_path(&raw_url, base_dir);
                    let img_block = MdBlock::Image {
                        alt,
                        raw_url,
                        resolved_path,
                        line: img_line,
                    };
                    if let Some((_, _, ref mut pending_imgs)) = in_paragraph {
                        pending_imgs.push(img_block);
                    } else if let Some(top) = stack.last_mut() {
                        top.push_block(img_block);
                    }
                }
                _ => {}
            }
            continue;
        }

        match event {
            // Inline formatting modifiers
            Event::Start(Tag::Strong) => {
                bold_depth += 1;
                style.bold = true;
            }
            Event::End(TagEnd::Strong) => {
                bold_depth = bold_depth.saturating_sub(1);
                style.bold = bold_depth > 0;
            }
            Event::Start(Tag::Emphasis) => {
                italic_depth += 1;
                style.italic = true;
            }
            Event::End(TagEnd::Emphasis) => {
                italic_depth = italic_depth.saturating_sub(1);
                style.italic = italic_depth > 0;
            }
            Event::Start(Tag::Strikethrough) => {
                strike_depth += 1;
                style.strike = true;
            }
            Event::End(TagEnd::Strikethrough) => {
                strike_depth = strike_depth.saturating_sub(1);
                style.strike = strike_depth > 0;
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                style.link = Some(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => {
                style.link = None;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                in_image = Some((dest_url.to_string(), line, String::new()));
            }

            // Block tags
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading = Some((heading_level_num(level), line, Vec::new()));
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, start_line, spans)) = in_heading.take() {
                    let plain = spans_plain_text(&spans);
                    let idx = toc.len();
                    let id = format!("toc-{idx}-{}", slugify(&plain));
                    let safe_title = if plain.is_empty() {
                        format!("标题 {}", idx + 1)
                    } else {
                        plain
                    };
                    toc.push(TocItem {
                        level,
                        text: safe_title,
                        id: id.clone(),
                        line: start_line,
                    });
                    if let Some(top) = stack.last_mut() {
                        top.push_block(MdBlock::Heading {
                            level,
                            id,
                            spans,
                            line: start_line,
                        });
                    }
                }
            }

            Event::Start(Tag::Paragraph) => {
                in_paragraph = Some((line, Vec::new(), Vec::new()));
            }
            Event::End(TagEnd::Paragraph) => {
                if let Some((start_line, spans, imgs)) = in_paragraph.take() {
                    if let Some(top) = stack.last_mut() {
                        if !spans.is_empty() && !spans_plain_text(&spans).is_empty() {
                            top.push_block(MdBlock::Paragraph {
                                spans,
                                line: start_line,
                            });
                        }
                        for img in imgs {
                            top.push_block(img);
                        }
                    }
                }
            }

            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.to_string(),
                    CodeBlockKind::Indented => String::new(),
                };
                in_code = Some((lang, line, String::new()));
            }

            Event::Start(Tag::BlockQuote(kind)) => {
                stack.push(Container::BlockQuote {
                    alert: kind.map(map_alert_kind),
                    line,
                    blocks: Vec::new(),
                });
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                if let Some(Container::BlockQuote {
                    alert,
                    line: bq_line,
                    blocks,
                }) = stack.pop()
                {
                    if let Some(top) = stack.last_mut() {
                        top.push_block(MdBlock::BlockQuote {
                            alert,
                            blocks,
                            line: bq_line,
                        });
                    }
                }
            }

            Event::Start(Tag::List(ordered_start)) => {
                stack.push(Container::List {
                    ordered_start,
                    line,
                    items: Vec::new(),
                });
            }
            Event::End(TagEnd::List(_)) => {
                if let Some(Container::List {
                    ordered_start,
                    line: list_line,
                    items,
                }) = stack.pop()
                {
                    if let Some(top) = stack.last_mut() {
                        top.push_block(MdBlock::List {
                            ordered_start,
                            items,
                            line: list_line,
                        });
                    }
                }
            }

            Event::Start(Tag::Item) => {
                stack.push(Container::Item {
                    checked: None,
                    line,
                    blocks: Vec::new(),
                    inline_buf: Vec::new(),
                });
            }
            Event::TaskListMarker(done) => {
                if let Some(Container::Item { checked, .. }) = stack.last_mut() {
                    *checked = Some(done);
                }
            }
            Event::End(TagEnd::Item) => {
                if let Some(Container::Item {
                    checked,
                    line: item_line,
                    mut blocks,
                    inline_buf,
                }) = stack.pop()
                {
                    if !inline_buf.is_empty() && !spans_plain_text(&inline_buf).is_empty() {
                        blocks.insert(
                            0,
                            MdBlock::Paragraph {
                                spans: inline_buf,
                                line: item_line,
                            },
                        );
                    }
                    if let Some(Container::List { items, .. }) = stack.last_mut() {
                        items.push(ListItem {
                            checked,
                            blocks,
                            line: item_line,
                        });
                    }
                }
            }

            Event::Start(Tag::Table(aligns)) => {
                in_table = Some(TableAcc {
                    alignments: aligns.into_iter().map(map_align).collect(),
                    in_head: false,
                    headers: Vec::new(),
                    rows: Vec::new(),
                    cur_row: Vec::new(),
                    cur_cell: Vec::new(),
                    line,
                });
            }
            Event::Start(Tag::TableHead) => {
                if let Some(ref mut t) = in_table {
                    t.in_head = true;
                    t.cur_row.clear();
                }
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(ref mut t) = in_table {
                    t.headers = std::mem::take(&mut t.cur_row);
                    t.in_head = false;
                }
            }
            Event::Start(Tag::TableRow) => {
                if let Some(ref mut t) = in_table {
                    t.cur_row.clear();
                }
            }
            Event::End(TagEnd::TableRow) => {
                if let Some(ref mut t) = in_table {
                    let row = std::mem::take(&mut t.cur_row);
                    if t.in_head {
                        t.headers = row;
                    } else {
                        t.rows.push(row);
                    }
                }
            }
            Event::Start(Tag::TableCell) => {
                if let Some(ref mut t) = in_table {
                    t.cur_cell.clear();
                }
            }
            Event::End(TagEnd::TableCell) => {
                if let Some(ref mut t) = in_table {
                    let cell = std::mem::take(&mut t.cur_cell);
                    t.cur_row.push(cell);
                }
            }
            Event::End(TagEnd::Table) => {
                if let Some(t) = in_table.take() {
                    if let Some(top) = stack.last_mut() {
                        top.push_block(MdBlock::Table {
                            alignments: t.alignments,
                            headers: t.headers,
                            rows: t.rows,
                            line: t.line,
                        });
                    }
                }
            }

            Event::Rule => {
                if let Some(top) = stack.last_mut() {
                    top.push_block(MdBlock::Rule { line });
                }
            }

            // Leaf text / code / breaks
            Event::Text(text) => {
                if let Some((_, _, ref mut spans)) = in_heading {
                    push_span(spans, &text, &style);
                } else if let Some(ref mut t) = in_table {
                    push_span(&mut t.cur_cell, &text, &style);
                } else if let Some((_, ref mut spans, _)) = in_paragraph {
                    push_span(spans, &text, &style);
                } else if let Some(Container::Item { inline_buf, .. }) = stack.last_mut() {
                    push_span(inline_buf, &text, &style);
                }
            }
            Event::Code(code_txt) => {
                let mut code_style = style.clone();
                code_style.code = true;
                if let Some((_, _, ref mut spans)) = in_heading {
                    push_span(spans, &code_txt, &code_style);
                } else if let Some(ref mut t) = in_table {
                    push_span(&mut t.cur_cell, &code_txt, &code_style);
                } else if let Some((_, ref mut spans, _)) = in_paragraph {
                    push_span(spans, &code_txt, &code_style);
                } else if let Some(Container::Item { inline_buf, .. }) = stack.last_mut() {
                    push_span(inline_buf, &code_txt, &code_style);
                }
            }
            Event::SoftBreak => {
                if let Some((_, _, ref mut spans)) = in_heading {
                    push_span(spans, " ", &style);
                } else if let Some((_, ref mut spans, _)) = in_paragraph {
                    push_span(spans, "\n", &style);
                } else if let Some(Container::Item { inline_buf, .. }) = stack.last_mut() {
                    push_span(inline_buf, "\n", &style);
                }
            }
            Event::HardBreak => {
                if let Some((_, ref mut spans, _)) = in_paragraph {
                    push_span(spans, "\n", &style);
                } else if let Some(Container::Item { inline_buf, .. }) = stack.last_mut() {
                    push_span(inline_buf, "\n", &style);
                }
            }
            _ => {}
        }
    }

    let blocks = match stack.pop() {
        Some(Container::Root(b)) => b,
        _ => Vec::new(),
    };

    ParsedDoc {
        blocks,
        toc,
        word_count,
        line_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_toc_extraction_bom_and_unique_ids() {
        let md = "\u{feff}# 主标题\n\n正文\n\n## 重复章节\n\n### 子章节\n\n## 重复章节\n";
        let doc = parse_markdown(md, None);
        assert_eq!(doc.toc.len(), 4);
        assert_eq!(doc.toc[0].level, 1);
        assert_eq!(doc.toc[0].text, "主标题");
        assert_eq!(doc.toc[0].line, 1);
        assert_eq!(doc.toc[1].line, 5);
        assert_eq!(doc.toc[2].line, 7);
        assert_eq!(doc.toc[3].line, 9);
        assert_ne!(doc.toc[1].id, doc.toc[3].id);
    }

    #[test]
    fn test_mermaid_and_code_blocks() {
        let md = "```mermaid\nflowchart TD\n  A-->B\n```\n\n```rust\nfn main() {}\n```";
        let doc = parse_markdown(md, None);
        assert_eq!(doc.blocks.len(), 2);
        assert!(matches!(doc.blocks[0], MdBlock::Mermaid { .. }));
        assert!(matches!(
            doc.blocks[1],
            MdBlock::CodeBlock { ref lang, .. } if lang == "rust"
        ));
    }

    #[test]
    fn test_image_path_resolution() {
        assert!(resolve_image_path("https://example.com/a.png", None).is_none());
        assert!(resolve_image_path("data:image/png;base64,abc", None).is_none());

        let base = Path::new(r"D:\notes\bid");
        let rel = resolve_image_path("./assets/架构图%201.png", Some(base)).unwrap();
        assert!(rel.to_string_lossy().contains("架构图 1.png"));

        let abs = resolve_image_path(r"D:\pics\demo.jpg", Some(base)).unwrap();
        assert_eq!(abs, PathBuf::from(r"D:\pics\demo.jpg"));

        let file_uri = resolve_image_path("file:///D:/pics/hello%20world.png", None).unwrap();
        assert_eq!(file_uri, PathBuf::from("D:/pics/hello world.png"));
    }

    #[test]
    fn test_gfm_alerts_tables_and_tasklists() {
        let md = "> [!TIP]\n> 提示文字\n\n| 列A | 列B |\n| :- | -: |\n| 1 | 2 |\n\n- [x] 已完成\n- [ ] 待处理\n";
        let doc = parse_markdown(md, None);
        assert_eq!(doc.blocks.len(), 3);
        assert!(matches!(
            doc.blocks[0],
            MdBlock::BlockQuote {
                alert: Some(AlertKind::Tip),
                ..
            }
        ));
        assert!(matches!(doc.blocks[1], MdBlock::Table { .. }));
        if let MdBlock::List { ref items, .. } = doc.blocks[2] {
            assert_eq!(items.len(), 2);
            assert_eq!(items[0].checked, Some(true));
            assert_eq!(items[1].checked, Some(false));
        } else {
            panic!("expected list");
        }
    }
}
