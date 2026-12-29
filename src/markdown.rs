use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
use pulldown_cmark::{
    BlockQuoteKind, CodeBlockKind, CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct TocItem {
    pub level: u8,
    pub text: String,
    pub id: String,
    pub line: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RenderResult {
    pub html: String,
    pub toc: Vec<TocItem>,
    pub has_mermaid: bool,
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
        Err(idx) => idx, // idx is always >= 1 because line_starts[0] == 0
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
    first.eq_ignore_ascii_case("mermaid") || first.eq_ignore_ascii_case("flowchart")
}

/// Rewrite local/relative/file:// image URLs to same-origin custom protocol `/local-file?path=...`.
pub fn rewrite_image_url(dest: &str) -> String {
    let trimmed = dest.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("/local-file?")
        || trimmed.starts_with('#')
    {
        return trimmed.to_string();
    }

    let raw_path = if lower.starts_with("file:///") {
        let stripped = &trimmed[8..];
        percent_decode_str(stripped).decode_utf8_lossy().to_string()
    } else if lower.starts_with("file://") {
        let stripped = &trimmed[7..];
        percent_decode_str(stripped).decode_utf8_lossy().to_string()
    } else {
        // Keep raw relative or Windows absolute path; decode if markdown author percent-encoded spaces
        percent_decode_str(trimmed).decode_utf8_lossy().to_string()
    };

    let encoded = utf8_percent_encode(&raw_path, NON_ALPHANUMERIC).to_string();
    format!("/local-file?path={encoded}")
}

fn count_words(src: &str) -> usize {
    let mut cjk = 0usize;
    let mut in_ascii_word = false;
    let mut latin_words = 0usize;

    for ch in src.chars() {
        if is_cjk(ch) {
            cjk += 1;
            in_ascii_word = false;
        } else if ch.is_alphanumeric() {
            if !in_ascii_word {
                latin_words += 1;
                in_ascii_word = true;
            }
        } else {
            in_ascii_word = false;
        }
    }
    cjk + latin_words
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn blockquote_kind_meta(kind: BlockQuoteKind) -> (&'static str, &'static str) {
    match kind {
        BlockQuoteKind::Note => ("note", "NOTE"),
        BlockQuoteKind::Tip => ("tip", "TIP"),
        BlockQuoteKind::Important => ("important", "IMPORTANT"),
        BlockQuoteKind::Warning => ("warning", "WARNING"),
        BlockQuoteKind::Caution => ("caution", "CAUTION"),
    }
}

fn escape_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_inline_html(events: &[Event<'_>]) -> String {
    let mut out = String::new();
    let cloned: Vec<Event<'_>> = events.iter().cloned().collect();
    pulldown_cmark::html::push_html(&mut out, cloned.into_iter());
    out
}

fn extract_plain_text(events: &[Event<'_>]) -> String {
    let mut out = String::new();
    for ev in events {
        match ev {
            Event::Text(t) | Event::Code(t) => out.push_str(t),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out.trim().to_string()
}

pub fn render_markdown(markdown: &str) -> RenderResult {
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

    let mut html_out = String::with_capacity(markdown.len().saturating_mul(2) + 256);
    let mut toc: Vec<TocItem> = Vec::new();
    let mut has_mermaid = false;

    let mut in_heading: Option<(u8, usize, Vec<Event<'_>>)> = None;
    let mut in_mermaid: Option<(usize, String)> = None;
    let mut normal_events: Vec<Event<'_>> = Vec::new();
    let mut blockquote_depth: usize = 0;
    let mut list_depth: usize = 0;
    let mut table_open_line: Option<usize> = None;

    let flush_events = |buf: &mut Vec<Event<'_>>, out: &mut String| {
        if !buf.is_empty() {
            pulldown_cmark::html::push_html(out, buf.drain(..));
        }
    };

    for (event, range) in parser {
        let line = offset_to_line(&line_starts, range.start);

        // Handle inside Mermaid fenced block
        if let Some((start_line, ref mut code_buf)) = in_mermaid {
            match event {
                Event::Text(t) => code_buf.push_str(&t),
                Event::End(TagEnd::CodeBlock) => {
                    let src = std::mem::take(code_buf);
                    let escaped = escape_attr(&src);
                    html_out.push_str(&format!(
                        "<div class=\"mermaid-block\" data-line=\"{start_line}\"><pre class=\"mermaid-source\">{escaped}</pre></div>\n"
                    ));
                    in_mermaid = None;
                }
                _ => {}
            }
            continue;
        }

        // Handle inside Heading to capture unique ID, TOC entry, and line number
        if let Some((level, start_line, ref mut h_events)) = in_heading {
            match event {
                Event::End(TagEnd::Heading(_)) => {
                    let inner_html = render_inline_html(h_events);
                    let plain = extract_plain_text(h_events);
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
                    html_out.push_str(&format!(
                        "<h{level} id=\"{}\" data-line=\"{start_line}\">{inner_html}</h{level}>\n",
                        escape_attr(&id)
                    ));
                    in_heading = None;
                }
                other => {
                    let transformed = transform_media_event(other);
                    h_events.push(transformed);
                }
            }
            continue;
        }

        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                flush_events(&mut normal_events, &mut html_out);
                in_heading = Some((heading_level_num(level), line, Vec::new()));
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(ref lang)))
                if is_mermaid_lang(lang) =>
            {
                flush_events(&mut normal_events, &mut html_out);
                has_mermaid = true;
                in_mermaid = Some((line, String::new()));
            }
            Event::Start(Tag::CodeBlock(ref kind)) => {
                flush_events(&mut normal_events, &mut html_out);
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or(""),
                    CodeBlockKind::Indented => "",
                };
                html_out.push_str(&format!(
                    "<div class=\"code-block\" data-line=\"{line}\" data-lang=\"{}\">",
                    escape_attr(lang)
                ));
                normal_events.push(event);
            }
            Event::End(TagEnd::CodeBlock) => {
                normal_events.push(event);
                flush_events(&mut normal_events, &mut html_out);
                html_out.push_str("</div>\n");
            }
            Event::Start(Tag::Paragraph) if blockquote_depth == 0 && list_depth == 0 => {
                flush_events(&mut normal_events, &mut html_out);
                html_out.push_str(&format!("<p data-line=\"{line}\">"));
                // Track manually? Better to let pulldown-cmark render inner events and close </p>
                // Mark via raw HTML wrapper? Avoid nested <p>: push events directly with an anchor span!
                // Wait: replace open <p> directly! To keep paired cleanly, emit raw HTML open and consume End(Paragraph).
                normal_events.clear();
                // Push a marker by closing immediately below using raw event match
                html_out.push_str("<!--ML_PARA_OPEN-->");
            }
            Event::End(TagEnd::Paragraph)
                if blockquote_depth == 0 && list_depth == 0 && table_open_line.is_none() =>
            {
                flush_events(&mut normal_events, &mut html_out);
                html_out.push_str("</p>\n");
            }
            Event::Start(Tag::Table(_)) => {
                flush_events(&mut normal_events, &mut html_out);
                table_open_line = Some(line);
                html_out.push_str(&format!("<div class=\"table-wrap\" data-line=\"{line}\">"));
                normal_events.push(event);
            }
            Event::End(TagEnd::Table) => {
                normal_events.push(event);
                flush_events(&mut normal_events, &mut html_out);
                html_out.push_str("</div>\n");
                table_open_line = None;
            }
            Event::Start(Tag::BlockQuote(kind)) => {
                flush_events(&mut normal_events, &mut html_out);
                blockquote_depth += 1;
                if let Some(k) = kind {
                    let (cls, label) = blockquote_kind_meta(k);
                    html_out.push_str(&format!(
                        "<blockquote class=\"markdown-alert markdown-alert-{cls}\" data-line=\"{line}\"><p class=\"markdown-alert-title\">{label}</p>\n"
                    ));
                } else {
                    html_out.push_str(&format!("<blockquote data-line=\"{line}\">\n"));
                }
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flush_events(&mut normal_events, &mut html_out);
                blockquote_depth = blockquote_depth.saturating_sub(1);
                html_out.push_str("</blockquote>\n");
            }
            Event::Start(Tag::List(first)) => {
                if list_depth == 0 && blockquote_depth == 0 {
                    flush_events(&mut normal_events, &mut html_out);
                    html_out.push_str(&format!("<div class=\"list-wrap\" data-line=\"{line}\">"));
                }
                list_depth += 1;
                normal_events.push(Event::Start(Tag::List(first)));
            }
            Event::End(TagEnd::List(ordered)) => {
                normal_events.push(Event::End(TagEnd::List(ordered)));
                list_depth = list_depth.saturating_sub(1);
                if list_depth == 0 && blockquote_depth == 0 {
                    flush_events(&mut normal_events, &mut html_out);
                    html_out.push_str("</div>\n");
                }
            }
            other => {
                normal_events.push(transform_media_event(other));
            }
        }
    }

    flush_events(&mut normal_events, &mut html_out);

    // Strip internal paragraph marker comment
    let cleaned_html = html_out.replace("<!--ML_PARA_OPEN-->", "");

    RenderResult {
        html: cleaned_html,
        toc,
        has_mermaid,
        word_count,
        line_count,
    }
}

fn transform_media_event(event: Event<'_>) -> Event<'_> {
    match event {
        Event::Start(Tag::Image {
            link_type,
            dest_url,
            title,
            id,
        }) => {
            let rewritten = rewrite_image_url(&dest_url);
            Event::Start(Tag::Image {
                link_type,
                dest_url: CowStr::from(rewritten),
                title,
                id,
            })
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_toc_extraction_and_unique_ids() {
        let md = "# 主标题\n\n正文\n\n## 重复章节\n\n### 子章节\n\n## 重复章节\n";
        let res = render_markdown(md);
        assert_eq!(res.toc.len(), 4);
        assert_eq!(res.toc[0].level, 1);
        assert_eq!(res.toc[0].text, "主标题");
        assert_eq!(res.toc[0].line, 1);
        assert_eq!(res.toc[1].level, 2);
        assert_eq!(res.toc[1].line, 5);
        assert_eq!(res.toc[2].level, 3);
        assert_eq!(res.toc[2].line, 7);
        assert_eq!(res.toc[3].line, 9);
        assert_ne!(res.toc[1].id, res.toc[3].id);
        assert!(res.html.contains(&format!("id=\"{}\"", res.toc[0].id)));
        assert!(res.html.contains("data-line=\"5\""));
    }

    #[test]
    fn test_mermaid_and_flowchart_detection() {
        let md = "```mermaid\nflowchart TD\n  A-->B\n```\n\n```rust\nfn main(){}\n```";
        let res = render_markdown(md);
        assert!(res.has_mermaid);
        assert!(res.html.contains("class=\"mermaid-block\""));
        assert!(res.html.contains("class=\"mermaid-source\""));
        assert!(res.html.contains("data-lang=\"rust\""));
    }

    #[test]
    fn test_image_url_rewriting() {
        assert_eq!(
            rewrite_image_url("https://example.com/a.png"),
            "https://example.com/a.png"
        );
        assert_eq!(
            rewrite_image_url("data:image/png;base64,abc"),
            "data:image/png;base64,abc"
        );
        let rel = rewrite_image_url("./assets/架构图 1.png");
        assert!(rel.starts_with("/local-file?path="));
        let abs = rewrite_image_url(r"D:\docs\pic.jpg");
        assert!(abs.starts_with("/local-file?path="));
        let file_uri = rewrite_image_url("file:///D:/docs/hello%20world.png");
        assert!(file_uri.starts_with("/local-file?path="));
        assert!(!file_uri.contains("file://"));
    }

    #[test]
    fn test_gfm_alerts_tables_and_tasklists() {
        let md = "> [!TIP]\n> 提示内容\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\n- [x] 完成\n- [ ] 待办\n";
        let res = render_markdown(md);
        assert!(res.html.contains("markdown-alert-tip"));
        assert!(res.html.contains("class=\"table-wrap\""));
        assert!(res.html.contains("type=\"checkbox\""));
        assert!(!res.has_mermaid);
    }

    #[test]
    fn test_paragraph_tags_not_broken() {
        let md = "第一段文字\n\n第二段 **加粗** 文字";
        let res = render_markdown(md);
        assert!(res.html.contains("<p data-line=\"1\">第一段文字</p>"));
        assert!(res.html.contains("<p data-line=\"3\">第二段 <strong>加粗</strong> 文字</p>"));
        assert!(!res.html.contains("ML_PARA_OPEN"));
    }
}
