use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectF {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Clone, Copy)]
pub struct FRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl FRect {
    pub fn center(self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeShape {
    Rect,
    RoundRect,
    Stadium,
    Subroutine,
    Cylinder,
    Diamond,
    Circle,
    Hexagon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialNode {
    Normal,
    StartDot,
    EndBullseye,
    NoteCard,
    ActorBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeStyle {
    Solid,
    Dashed,
    Thick,
}

#[derive(Debug, Clone)]
pub struct SubgraphBox {
    pub rect: FRect,
    pub title: String,
    pub dashed: bool,
}

#[derive(Debug, Clone)]
pub struct DiagramNode {
    pub id: String,
    pub rect: FRect,
    pub shape: NodeShape,
    pub lines: Vec<String>,
    pub special: SpecialNode,
}

#[derive(Debug, Clone)]
pub struct DiagramEdge {
    pub points: Vec<(f32, f32)>,
    pub is_bezier: bool,
    pub style: EdgeStyle,
    pub arrow_end: bool,
    pub arrow_start: bool,
    pub label: Option<(f32, f32, f32, f32, String)>, // (cx, cy, w, h, text)
}

#[derive(Debug, Clone)]
pub struct DiagramScene {
    pub width: f32,
    pub height: f32,
    pub subgraphs: Vec<SubgraphBox>,
    pub lifelines: Vec<(f32, f32, f32)>, // (x, y1, y2)
    pub nodes: Vec<DiagramNode>,
    pub edges: Vec<DiagramEdge>,
    pub fallback_source: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowDir {
    TopDown,
    BottomUp,
    LeftRight,
    RightLeft,
}

fn estimate_text_width(s: &str, font_px: f32) -> f32 {
    let mut units = 0.0f32;
    for ch in s.chars() {
        if ch.is_ascii() {
            units += 0.58;
        } else {
            units += 1.04;
        }
    }
    (units * font_px).max(font_px)
}

fn split_label_lines(raw: &str) -> Vec<String> {
    let normalized = raw
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("\\n", "\n");
    let lines: Vec<String> = normalized
        .split('\n')
        .map(|l| l.trim().trim_matches('"').trim_matches('\'').to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

/// Entry point: parse Mermaid code and produce pure 2D vector geometry in DIPs.
pub fn layout_mermaid(code: &str) -> DiagramScene {
    let mut clean_lines: Vec<&str> = Vec::new();
    for raw in code.lines() {
        let t = raw.trim();
        if t.is_empty() || t.starts_with("%%") {
            continue;
        }
        clean_lines.push(t);
    }

    let Some(&first) = clean_lines.first() else {
        return empty_fallback(code);
    };
    let first_lower = first.to_ascii_lowercase();

    if first_lower.starts_with("sequencediagram") {
        return layout_sequence_diagram(&clean_lines[1..], code);
    }
    if first_lower.starts_with("statediagram") {
        return layout_state_diagram(&clean_lines[1..], code);
    }
    if first_lower.starts_with("flowchart") || first_lower.starts_with("graph") {
        let dir = parse_direction(first);
        return layout_flowchart(dir, &clean_lines[1..], code);
    }

    // If user omitted `flowchart TD` header (e.g. inside ```flowchart block), try flowchart directly
    if clean_lines
        .iter()
        .any(|l| l.contains("-->") || l.contains("---") || l.contains("-.->") || l.contains("==>"))
    {
        return layout_flowchart(FlowDir::TopDown, &clean_lines, code);
    }

    empty_fallback(code)
}

fn empty_fallback(code: &str) -> DiagramScene {
    DiagramScene {
        width: 480.0,
        height: 120.0,
        subgraphs: Vec::new(),
        lifelines: Vec::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        fallback_source: Some(code.trim().to_string()),
    }
}

fn parse_direction(header: &str) -> FlowDir {
    let tok = header
        .split_whitespace()
        .nth(1)
        .unwrap_or("TD")
        .trim_end_matches(';')
        .to_ascii_uppercase();
    match tok.as_str() {
        "LR" => FlowDir::LeftRight,
        "RL" => FlowDir::RightLeft,
        "BT" => FlowDir::BottomUp,
        _ => FlowDir::TopDown,
    }
}

// ==================== Flowchart / Graph Parser & Sugiyama Layout ====================

#[derive(Debug, Clone)]
struct RawNode {
    id: String,
    lines: Vec<String>,
    shape: NodeShape,
    special: SpecialNode,
    defined_explicitly: bool,
    subgraph_idx: Option<usize>,
}

#[derive(Debug, Clone)]
struct RawEdge {
    from: usize,
    to: usize,
    style: EdgeStyle,
    arrow_start: bool,
    arrow_end: bool,
    label: Option<String>,
}

#[derive(Debug, Clone)]
struct RawSubgraph {
    title: String,
    node_indices: Vec<usize>,
}

fn layout_flowchart(mut dir: FlowDir, lines: &[&str], raw_code: &str) -> DiagramScene {
    let mut node_map: HashMap<String, usize> = HashMap::new();
    let mut nodes: Vec<RawNode> = Vec::new();
    let mut edges: Vec<RawEdge> = Vec::new();
    let mut subgraphs: Vec<RawSubgraph> = Vec::new();
    let mut active_sg_stack: Vec<usize> = Vec::new();

    let ensure_node = |spec: &str,
                       nodes: &mut Vec<RawNode>,
                       node_map: &mut HashMap<String, usize>,
                       subgraphs: &mut Vec<RawSubgraph>,
                       sg_stack: &[usize]|
     -> Option<usize> {
        let (id, label_opt, shape) = parse_node_token(spec)?;
        if id.is_empty() {
            return None;
        }
        let sg_idx = sg_stack.last().copied();
        if let Some(&idx) = node_map.get(&id) {
            if let Some(lbl) = label_opt {
                nodes[idx].lines = split_label_lines(&lbl);
                nodes[idx].shape = shape;
                nodes[idx].defined_explicitly = true;
            }
            if nodes[idx].subgraph_idx.is_none() && sg_idx.is_some() {
                nodes[idx].subgraph_idx = sg_idx;
                if let Some(s) = sg_idx {
                    if !subgraphs[s].node_indices.contains(&idx) {
                        subgraphs[s].node_indices.push(idx);
                    }
                }
            }
            Some(idx)
        } else {
            let idx = nodes.len();
            let lines_vec = match label_opt {
                Some(ref lbl) => split_label_lines(lbl),
                None => vec![id.clone()],
            };
            nodes.push(RawNode {
                id: id.clone(),
                lines: lines_vec,
                shape,
                special: SpecialNode::Normal,
                defined_explicitly: label_opt.is_some(),
                subgraph_idx: sg_idx,
            });
            node_map.insert(id, idx);
            if let Some(s) = sg_idx {
                subgraphs[s].node_indices.push(idx);
            }
            Some(idx)
        }
    };

    for &raw_line in lines {
        for stmt in split_statements(raw_line) {
            let stmt = stmt.trim();
            if stmt.is_empty() {
                continue;
            }
            let lower = stmt.to_ascii_lowercase();
            if lower.starts_with("classdef ")
                || lower.starts_with("class ")
                || lower.starts_with("style ")
                || lower.starts_with("linkstyle ")
                || lower.starts_with("click ")
            {
                continue;
            }
            if lower.starts_with("direction ") {
                dir = parse_direction(stmt);
                continue;
            }
            if lower == "end" {
                active_sg_stack.pop();
                continue;
            }
            if lower.starts_with("subgraph ") || lower == "subgraph" {
                let rest = stmt.get(8..).unwrap_or("").trim();
                let title = parse_subgraph_title(rest);
                let sg_id = subgraphs.len();
                subgraphs.push(RawSubgraph {
                    title,
                    node_indices: Vec::new(),
                });
                active_sg_stack.push(sg_id);
                continue;
            }

            // Parse chained edges: A --> B -->|yes| C
            let (segments, ops) = split_edge_chain(stmt);
            if ops.is_empty() {
                let _ = ensure_node(
                    stmt,
                    &mut nodes,
                    &mut node_map,
                    &mut subgraphs,
                    &active_sg_stack,
                );
            } else {
                let mut group_indices: Vec<Vec<usize>> = Vec::with_capacity(segments.len());
                for seg in &segments {
                    let mut idxs = Vec::new();
                    for part in split_amp_nodes(seg) {
                        if let Some(ni) = ensure_node(
                            part,
                            &mut nodes,
                            &mut node_map,
                            &mut subgraphs,
                            &active_sg_stack,
                        ) {
                            idxs.push(ni);
                        }
                    }
                    group_indices.push(idxs);
                }
                for (i, op) in ops.iter().enumerate() {
                    if let (Some(srcs), Some(dsts)) =
                        (group_indices.get(i), group_indices.get(i + 1))
                    {
                        for &u in srcs {
                            for &v in dsts {
                                edges.push(RawEdge {
                                    from: u,
                                    to: v,
                                    style: op.style,
                                    arrow_start: op.arrow_start,
                                    arrow_end: op.arrow_end,
                                    label: op.label.clone(),
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    if nodes.is_empty() {
        return empty_fallback(raw_code);
    }

    build_sugiyama_scene(dir, &nodes, &edges, &subgraphs)
}

fn split_statements(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut bracket_depth = 0i32;
    let mut in_quotes = false;
    let bytes = line.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'"' => in_quotes = !in_quotes,
            b'[' | b'(' | b'{' if !in_quotes => bracket_depth += 1,
            b']' | b')' | b'}' if !in_quotes => bracket_depth = (bracket_depth - 1).max(0),
            b';' if !in_quotes && bracket_depth == 0 => {
                out.push(&line[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < line.len() {
        out.push(&line[start..]);
    }
    out
}

fn parse_subgraph_title(rest: &str) -> String {
    if rest.is_empty() {
        return "子流程".to_string();
    }
    if let (Some(l), Some(r)) = (rest.find('['), rest.rfind(']')) {
        if r > l {
            return rest[l + 1..r].trim().trim_matches('"').to_string();
        }
    }
    rest.trim_matches('"').to_string()
}

fn split_amp_nodes(seg: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    let mut in_q = false;
    let bytes = seg.as_bytes();
    for i in 0..bytes.len() {
        match bytes[i] {
            b'"' => in_q = !in_q,
            b'[' | b'(' | b'{' if !in_q => depth += 1,
            b']' | b')' | b'}' if !in_q => depth = (depth - 1).max(0),
            b'&' if !in_q && depth == 0 => {
                out.push(seg[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(seg[start..].trim());
    out.into_iter().filter(|s| !s.is_empty()).collect()
}

fn parse_node_token(raw: &str) -> Option<(String, Option<String>, NodeShape)> {
    // Strip trailing `:::className`
    let s = match raw.find(":::") {
        Some(idx) => raw[..idx].trim(),
        None => raw.trim(),
    };
    if s.is_empty() {
        return None;
    }

    // Find first shape delimiter outside quotes
    let mut split_pos = None;
    for (idx, ch) in s.char_indices() {
        if matches!(ch, '[' | '(' | '{' | '>') {
            split_pos = Some(idx);
            break;
        }
    }

    let Some(pos) = split_pos else {
        let id = s.trim_matches('"').trim().to_string();
        return Some((id, None, NodeShape::RoundRect));
    };

    let id = s[..pos].trim().to_string();
    let body = s[pos..].trim();

    let (shape, inner) = if body.starts_with("([") && body.ends_with("])") && body.len() >= 4 {
        (NodeShape::Stadium, &body[2..body.len() - 2])
    } else if body.starts_with("[[") && body.ends_with("]]") && body.len() >= 4 {
        (NodeShape::Subroutine, &body[2..body.len() - 2])
    } else if body.starts_with("[(") && body.ends_with(")]") && body.len() >= 4 {
        (NodeShape::Cylinder, &body[2..body.len() - 2])
    } else if body.starts_with("(((") && body.ends_with(")))") && body.len() >= 6 {
        (NodeShape::Circle, &body[3..body.len() - 3])
    } else if body.starts_with("((") && body.ends_with("))") && body.len() >= 4 {
        (NodeShape::Circle, &body[2..body.len() - 2])
    } else if body.starts_with("{{") && body.ends_with("}}") && body.len() >= 4 {
        (NodeShape::Hexagon, &body[2..body.len() - 2])
    } else if body.starts_with('[') && body.ends_with(']') && body.len() >= 2 {
        (NodeShape::Rect, &body[1..body.len() - 1])
    } else if body.starts_with('(') && body.ends_with(')') && body.len() >= 2 {
        (NodeShape::RoundRect, &body[1..body.len() - 1])
    } else if body.starts_with('{') && body.ends_with('}') && body.len() >= 2 {
        (NodeShape::Diamond, &body[1..body.len() - 1])
    } else if body.starts_with('>') && body.ends_with(']') && body.len() >= 2 {
        (NodeShape::Rect, &body[1..body.len() - 1])
    } else {
        (NodeShape::Rect, body)
    };

    let clean_label = inner.trim().trim_matches('"').to_string();
    let final_id = if id.is_empty() {
        clean_label.clone()
    } else {
        id
    };
    Some((final_id, Some(clean_label), shape))
}

#[derive(Debug, Clone)]
struct ParsedEdgeOp {
    style: EdgeStyle,
    arrow_start: bool,
    arrow_end: bool,
    label: Option<String>,
}

fn split_edge_chain(stmt: &str) -> (Vec<String>, Vec<ParsedEdgeOp>) {
    let mut nodes: Vec<String> = Vec::new();
    let mut ops: Vec<ParsedEdgeOp> = Vec::new();

    let bytes = stmt.as_bytes();
    let mut i = 0usize;
    let mut seg_start = 0usize;
    let mut bracket_depth = 0i32;
    let mut in_quotes = false;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes {
            match b {
                b'[' | b'(' | b'{' => {
                    bracket_depth += 1;
                    i += 1;
                    continue;
                }
                b']' | b')' | b'}' => {
                    bracket_depth = (bracket_depth - 1).max(0);
                    i += 1;
                    continue;
                }
                _ => {}
            }
        }

        // Only slice the UTF-8 string at ASCII operator boundaries, never inside a CJK ID.
        if !in_quotes && bracket_depth == 0 && matches!(b, b'<' | b'-' | b'=') {
            if let Some((op, next_idx)) = try_match_edge_at(stmt, i) {
                nodes.push(stmt[seg_start..i].trim().to_string());
                ops.push(op);
                seg_start = next_idx;
                i = next_idx;
                continue;
            }
        }
        i += 1;
    }

    nodes.push(stmt[seg_start..].trim().to_string());
    (nodes, ops)
}

fn try_match_edge_at(s: &str, pos: usize) -> Option<(ParsedEdgeOp, usize)> {
    let rest = &s[pos..];

    // 1. Check direct arrow operators (optionally followed by `|label|`)
    let direct_patterns: &[(&str, EdgeStyle, bool, bool)] = &[
        ("<-->", EdgeStyle::Solid, true, true),
        ("<-.->", EdgeStyle::Dashed, true, true),
        ("<==>", EdgeStyle::Thick, true, true),
        ("-.->", EdgeStyle::Dashed, false, true),
        ("-.-", EdgeStyle::Dashed, false, false),
        ("==>", EdgeStyle::Thick, false, true),
        ("===", EdgeStyle::Thick, false, false),
        ("-->", EdgeStyle::Solid, false, true),
        ("---", EdgeStyle::Solid, false, false),
    ];

    for &(pat, style, a_start, a_end) in direct_patterns {
        if rest.starts_with(pat) {
            let mut after = pos + pat.len();
            let tail = s[after..].trim_start();
            let ws_skipped = s[after..].len() - tail.len();
            let mut label = None;
            if let Some(stripped) = tail.strip_prefix('|') {
                if let Some(end_pipe) = stripped.find('|') {
                    let lbl = stripped[..end_pipe].trim();
                    if !lbl.is_empty() {
                        label = Some(lbl.to_string());
                    }
                    after += ws_skipped + 1 + end_pipe + 1;
                }
            }
            return Some((
                ParsedEdgeOp {
                    style,
                    arrow_start: a_start,
                    arrow_end: a_end,
                    label,
                },
                after,
            ));
        }
    }

    // 2. Check inline text edge syntaxes:
    //    `-- label -->`, `-- label ---`, `-. label .->`, `== label ==>`
    // Require whitespace before `--` or after `--` so node IDs with single hyphens `my-node` never misfire!
    let prev_is_space = pos > 0 && s.as_bytes()[pos - 1].is_ascii_whitespace();
    if prev_is_space {
        let inline_closing: &[(&str, &str, EdgeStyle, bool)] = &[
            ("--", "-->", EdgeStyle::Solid, true),
            ("--", "---", EdgeStyle::Solid, false),
            ("-.", ".->", EdgeStyle::Dashed, true),
            ("-.", "-.-", EdgeStyle::Dashed, false),
            ("==", "==>", EdgeStyle::Thick, true),
            ("==", "===", EdgeStyle::Thick, false),
        ];
        for &(open_pat, close_pat, style, arrow_end) in inline_closing {
            if let Some(after_open) = rest.strip_prefix(open_pat) {
                if after_open.starts_with(' ') || after_open.starts_with('\t') {
                    if let Some(close_rel) = after_open.find(close_pat) {
                        let candidate = after_open[..close_rel].trim();
                        if !candidate.is_empty() && !candidate.contains('\n') {
                            let end_idx = pos + open_pat.len() + close_rel + close_pat.len();
                            return Some((
                                ParsedEdgeOp {
                                    style,
                                    arrow_start: false,
                                    arrow_end,
                                    label: Some(candidate.trim_matches('"').to_string()),
                                },
                                end_idx,
                            ));
                        }
                    }
                }
            }
        }
    }

    None
}

fn measure_raw_node(node: &RawNode) -> (f32, f32) {
    match node.special {
        SpecialNode::StartDot => return (22.0, 22.0),
        SpecialNode::EndBullseye => return (26.0, 26.0),
        _ => {}
    }

    let font_px = 13.5f32;
    let line_h = 20.0f32;
    let max_text_w = node
        .lines
        .iter()
        .map(|l| estimate_text_width(l, font_px))
        .fold(32.0f32, f32::max);
    let text_h = (node.lines.len() as f32 * line_h).max(line_h);

    match node.shape {
        NodeShape::Diamond => {
            // Inscribed rectangle inside a rhombus needs ~1.75x width & ~1.8x height
            let w = (max_text_w * 1.65 + 42.0).max(108.0);
            let h = (text_h * 1.65 + 32.0).max(66.0);
            (w, h)
        }
        NodeShape::Circle => {
            let d = (max_text_w + 30.0).max(text_h + 28.0).max(58.0);
            (d, d)
        }
        NodeShape::Hexagon => ((max_text_w + 48.0).max(96.0), (text_h + 24.0).max(44.0)),
        NodeShape::Stadium => ((max_text_w + 38.0).max(88.0), (text_h + 22.0).max(42.0)),
        NodeShape::Cylinder => ((max_text_w + 34.0).max(86.0), (text_h + 30.0).max(50.0)),
        NodeShape::Subroutine => ((max_text_w + 42.0).max(90.0), (text_h + 22.0).max(42.0)),
        NodeShape::Rect | NodeShape::RoundRect => {
            ((max_text_w + 32.0).max(84.0), (text_h + 22.0).max(42.0))
        }
    }
}

fn build_sugiyama_scene(
    dir: FlowDir,
    raw_nodes: &[RawNode],
    raw_edges: &[RawEdge],
    raw_subgraphs: &[RawSubgraph],
) -> DiagramScene {
    let n = raw_nodes.len();
    let sizes: Vec<(f32, f32)> = raw_nodes.iter().map(measure_raw_node).collect();

    // 1. Cycle breaking via DFS
    let mut adj: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
    for (ei, e) in raw_edges.iter().enumerate() {
        if e.from != e.to {
            adj[e.from].push((e.to, ei));
        }
    }
    let mut color = vec![0u8; n]; // 0=unvisited, 1=on-stack, 2=done
    let mut back_edges: HashSet<usize> = HashSet::new();

    fn dfs(u: usize, adj: &[Vec<(usize, usize)>], color: &mut [u8], back: &mut HashSet<usize>) {
        color[u] = 1;
        for &(v, ei) in &adj[u] {
            if color[v] == 1 {
                back.insert(ei);
            } else if color[v] == 0 {
                dfs(v, adj, color, back);
            }
        }
        color[u] = 2;
    }

    for i in 0..n {
        if color[i] == 0 {
            dfs(i, &adj, &mut color, &mut back_edges);
        }
    }

    // 2. Longest-path rank assignment on DAG
    let mut rank = vec![0usize; n];
    let dag_edges: Vec<(usize, usize, bool)> = raw_edges
        .iter()
        .enumerate()
        .filter(|(_, e)| e.from != e.to)
        .map(|(ei, e)| {
            if back_edges.contains(&ei) {
                (e.to, e.from, e.label.is_some())
            } else {
                (e.from, e.to, e.label.is_some())
            }
        })
        .collect();

    for _ in 0..=n {
        let mut changed = false;
        for &(u, v, _) in &dag_edges {
            if rank[v] < rank[u] + 1 {
                rank[v] = rank[u] + 1;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_rank + 1];
    for (idx, &r) in rank.iter().enumerate() {
        layers[r].push(idx);
    }

    // 3. Barycenter crossing reduction (6 sweeps)
    let mut pos_in_layer = vec![0usize; n];
    for layer in &layers {
        for (p, &u) in layer.iter().enumerate() {
            pos_in_layer[u] = p;
        }
    }

    for sweep in 0..6 {
        if sweep % 2 == 0 {
            for r in 1..=max_rank {
                let mut scored: Vec<(f32, usize)> = layers[r]
                    .iter()
                    .enumerate()
                    .map(|(orig_p, &v)| {
                        let preds: Vec<f32> = dag_edges
                            .iter()
                            .filter(|&&(pu, pv, _)| pv == v && rank[pu] < r)
                            .map(|&(pu, _, _)| pos_in_layer[pu] as f32)
                            .collect();
                        let bc = if preds.is_empty() {
                            orig_p as f32
                        } else {
                            preds.iter().sum::<f32>() / preds.len() as f32
                        };
                        (bc, v)
                    })
                    .collect();
                scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                layers[r] = scored.into_iter().map(|(_, v)| v).collect();
                for (p, &v) in layers[r].iter().enumerate() {
                    pos_in_layer[v] = p;
                }
            }
        } else if max_rank >= 1 {
            for r in (0..max_rank).rev() {
                let mut scored: Vec<(f32, usize)> = layers[r]
                    .iter()
                    .enumerate()
                    .map(|(orig_p, &u)| {
                        let succs: Vec<f32> = dag_edges
                            .iter()
                            .filter(|&&(pu, pv, _)| pu == u && rank[pv] > r)
                            .map(|&(_, pv, _)| pos_in_layer[pv] as f32)
                            .collect();
                        let bc = if succs.is_empty() {
                            orig_p as f32
                        } else {
                            succs.iter().sum::<f32>() / succs.len() as f32
                        };
                        (bc, u)
                    })
                    .collect();
                scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                layers[r] = scored.into_iter().map(|(_, u)| u).collect();
                for (p, &u) in layers[r].iter().enumerate() {
                    pos_in_layer[u] = p;
                }
            }
        }
    }

    // 4. Coordinate assignment
    let is_horizontal = matches!(dir, FlowDir::LeftRight | FlowDir::RightLeft);
    let has_edge_labels = raw_edges.iter().any(|e| e.label.is_some());
    let has_subgraphs = !raw_subgraphs.is_empty();
    let pad = if has_subgraphs { 42.0f32 } else { 24.0f32 };
    let rank_gap = if has_edge_labels { 74.0f32 } else { 52.0f32 };
    let sibling_gap = if has_subgraphs { 38.0f32 } else { 28.0f32 };

    // Order layers according to direction reversal (BT / RL)
    let ordered_layers: Vec<&Vec<usize>> = if matches!(dir, FlowDir::BottomUp | FlowDir::RightLeft)
    {
        layers.iter().rev().collect()
    } else {
        layers.iter().collect()
    };

    let mut rects = vec![
        FRect {
            x: 0.0,
            y: 0.0,
            w: 80.0,
            h: 40.0
        };
        n
    ];

    let (canvas_w, canvas_h) = if !is_horizontal {
        // Vertical flow (TD / BT): layers stack along Y, nodes spread along X
        let layer_widths: Vec<f32> = ordered_layers
            .iter()
            .map(|layer| {
                let sum_w: f32 = layer.iter().map(|&u| sizes[u].0).sum();
                let gaps = sibling_gap * (layer.len().saturating_sub(1) as f32);
                sum_w + gaps
            })
            .collect();
        let max_layer_w = layer_widths.iter().copied().fold(120.0f32, f32::max);
        let total_w = max_layer_w + pad * 2.0;

        let mut cur_y = pad;
        for (li, layer) in ordered_layers.iter().enumerate() {
            let max_h = layer.iter().map(|&u| sizes[u].1).fold(36.0f32, f32::max);
            let lw = layer_widths[li];
            let mut cur_x = (total_w - lw) * 0.5;
            for &&u in layer.iter().collect::<Vec<_>>().iter() {
                let (nw, nh) = sizes[u];
                rects[u] = FRect {
                    x: cur_x,
                    y: cur_y + (max_h - nh) * 0.5,
                    w: nw,
                    h: nh,
                };
                cur_x += nw + sibling_gap;
            }
            cur_y += max_h + rank_gap;
        }
        (total_w, (cur_y - rank_gap + pad).max(80.0))
    } else {
        // Horizontal flow (LR / RL): layers advance along X, nodes stack along Y
        let layer_heights: Vec<f32> = ordered_layers
            .iter()
            .map(|layer| {
                let sum_h: f32 = layer.iter().map(|&u| sizes[u].1).sum();
                let gaps = sibling_gap * (layer.len().saturating_sub(1) as f32);
                sum_h + gaps
            })
            .collect();
        let max_layer_h = layer_heights.iter().copied().fold(60.0f32, f32::max);
        let total_h = max_layer_h + pad * 2.0;

        let mut cur_x = pad;
        for (li, layer) in ordered_layers.iter().enumerate() {
            let max_w = layer.iter().map(|&u| sizes[u].0).fold(80.0f32, f32::max);
            let lh = layer_heights[li];
            let mut cur_y = (total_h - lh) * 0.5;
            for &&u in layer.iter().collect::<Vec<_>>().iter() {
                let (nw, nh) = sizes[u];
                rects[u] = FRect {
                    x: cur_x + (max_w - nw) * 0.5,
                    y: cur_y,
                    w: nw,
                    h: nh,
                };
                cur_y += nh + sibling_gap;
            }
            cur_x += max_w + rank_gap;
        }
        ((cur_x - rank_gap + pad).max(160.0), total_h)
    };

    // 5. Subgraph bounding boxes
    let mut sg_boxes = Vec::new();
    let mut final_w = canvas_w;
    let mut final_h = canvas_h;
    for sg in raw_subgraphs {
        if sg.node_indices.is_empty() {
            continue;
        }
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for &ni in &sg.node_indices {
            let r = rects[ni];
            min_x = min_x.min(r.x);
            min_y = min_y.min(r.y);
            max_x = max_x.max(r.x + r.w);
            max_y = max_y.max(r.y + r.h);
        }
        let box_rect = FRect {
            x: (min_x - 16.0).max(6.0),
            y: (min_y - 30.0).max(6.0),
            w: (max_x - min_x) + 32.0,
            h: (max_y - min_y) + 44.0,
        };
        final_w = final_w.max(box_rect.x + box_rect.w + 12.0);
        final_h = final_h.max(box_rect.y + box_rect.h + 12.0);
        sg_boxes.push(SubgraphBox {
            rect: box_rect,
            title: sg.title.clone(),
            dashed: true,
        });
    }

    // 6. Route edges with smooth cubic Bezier curves & label pills
    let mut out_edges = Vec::with_capacity(raw_edges.len());
    // Track parallel edges between same pair so labels/curves offset nicely
    let mut pair_counts: HashMap<(usize, usize), usize> = HashMap::new();

    for (ei, e) in raw_edges.iter().enumerate() {
        let ru = rects[e.from];
        let rv = rects[e.to];
        let pair_key = (e.from.min(e.to), e.from.max(e.to));
        let dup_idx = *pair_counts
            .entry(pair_key)
            .and_modify(|c| *c += 1)
            .or_insert(0);
        let spread = if dup_idx == 0 {
            0.0
        } else if dup_idx % 2 == 1 {
            28.0 * ((dup_idx + 1) / 2) as f32
        } else {
            -28.0 * (dup_idx / 2) as f32
        };

        let (pts, is_bezier, mid_x, mid_y) = if e.from == e.to {
            // Self-loop on right/top corner
            let p0 = (ru.x + ru.w, ru.y + ru.h * 0.35);
            let p1 = (ru.x + ru.w + 42.0, ru.y - 12.0);
            let p2 = (ru.x + ru.w + 42.0, ru.y + ru.h + 12.0);
            let p3 = (ru.x + ru.w, ru.y + ru.h * 0.68);
            final_w = final_w.max(ru.x + ru.w + 58.0);
            (
                vec![p0, p1, p2, p3],
                true,
                ru.x + ru.w + 40.0,
                ru.y + ru.h * 0.5,
            )
        } else if back_edges.contains(&ei) {
            // Back-edge loop curves smoothly around the outer side
            if !is_horizontal {
                let side_x = ru.x.max(rv.x) + ru.w.max(rv.w) + 38.0 + spread.abs();
                final_w = final_w.max(side_x + 36.0);
                let p0 = (ru.x + ru.w, ru.y + ru.h * 0.5);
                let p1 = (side_x, ru.y + ru.h * 0.5);
                let p2 = (side_x, rv.y + rv.h * 0.5);
                let p3 = (rv.x + rv.w, rv.y + rv.h * 0.5);
                (
                    vec![p0, p1, p2, p3],
                    true,
                    side_x - 8.0,
                    (p0.1 + p3.1) * 0.5,
                )
            } else {
                let side_y = ru.y.max(rv.y) + ru.h.max(rv.h) + 36.0 + spread.abs();
                final_h = final_h.max(side_y + 32.0);
                let p0 = (ru.x + ru.w * 0.5, ru.y + ru.h);
                let p1 = (ru.x + ru.w * 0.5, side_y);
                let p2 = (rv.x + rv.w * 0.5, side_y);
                let p3 = (rv.x + rv.w * 0.5, rv.y + rv.h);
                (
                    vec![p0, p1, p2, p3],
                    true,
                    (p0.0 + p3.0) * 0.5,
                    side_y - 6.0,
                )
            }
        } else {
            let (ucx, ucy) = ru.center();
            let (vcx, vcy) = rv.center();
            if !is_horizontal {
                let going_down = vcy >= ucy;
                let p0 = (ucx, if going_down { ru.y + ru.h } else { ru.y });
                let p3 = (vcx, if going_down { rv.y } else { rv.y + rv.h });
                let dy = (p3.1 - p0.1) * 0.5;
                let p1 = (p0.0 + spread, p0.1 + dy);
                let p2 = (p3.0 + spread, p3.1 - dy);
                let mx = 0.125 * p0.0 + 0.375 * p1.0 + 0.375 * p2.0 + 0.125 * p3.0;
                let my = 0.125 * p0.1 + 0.375 * p1.1 + 0.375 * p2.1 + 0.125 * p3.1;
                (vec![p0, p1, p2, p3], true, mx, my)
            } else {
                let going_right = vcx >= ucx;
                let p0 = (if going_right { ru.x + ru.w } else { ru.x }, ucy);
                let p3 = (if going_right { rv.x } else { rv.x + rv.w }, vcy);
                let dx = (p3.0 - p0.0) * 0.5;
                let p1 = (p0.0 + dx, p0.1 + spread);
                let p2 = (p3.0 - dx, p3.1 + spread);
                let mx = 0.125 * p0.0 + 0.375 * p1.0 + 0.375 * p2.0 + 0.125 * p3.0;
                let my = 0.125 * p0.1 + 0.375 * p1.1 + 0.375 * p2.1 + 0.125 * p3.1;
                (vec![p0, p1, p2, p3], true, mx, my)
            }
        };

        let label = e.label.as_ref().map(|txt| {
            let lw = estimate_text_width(txt, 12.0) + 14.0;
            let lh = 20.0;
            (mid_x, mid_y, lw, lh, txt.clone())
        });

        out_edges.push(DiagramEdge {
            points: pts,
            is_bezier,
            style: e.style,
            arrow_end: e.arrow_end,
            arrow_start: e.arrow_start,
            label,
        });
    }

    let out_nodes: Vec<DiagramNode> = raw_nodes
        .iter()
        .enumerate()
        .map(|(i, rn)| DiagramNode {
            id: rn.id.clone(),
            rect: rects[i],
            shape: rn.shape,
            lines: rn.lines.clone(),
            special: rn.special,
        })
        .collect();

    DiagramScene {
        width: final_w,
        height: final_h,
        subgraphs: sg_boxes,
        lifelines: Vec::new(),
        nodes: out_nodes,
        edges: out_edges,
        fallback_source: None,
    }
}

// ==================== State Diagram -> Sugiyama Adapter ====================

fn layout_state_diagram(lines: &[&str], raw_code: &str) -> DiagramScene {
    let mut dir = FlowDir::TopDown;
    let mut node_map: HashMap<String, usize> = HashMap::new();
    let mut nodes: Vec<RawNode> = Vec::new();
    let mut edges: Vec<RawEdge> = Vec::new();
    let mut star_counter = 0usize;

    let get_or_add = |raw_id: &str,
                      is_target: bool,
                      nodes: &mut Vec<RawNode>,
                      map: &mut HashMap<String, usize>,
                      star_cnt: &mut usize|
     -> usize {
        let trimmed = raw_id.trim().trim_matches('"');
        if trimmed == "[*]" {
            *star_cnt += 1;
            let key = format!(
                "__star_{}_{}",
                if is_target { "end" } else { "start" },
                *star_cnt
            );
            let idx = nodes.len();
            nodes.push(RawNode {
                id: key.clone(),
                lines: Vec::new(),
                shape: NodeShape::Circle,
                special: if is_target {
                    SpecialNode::EndBullseye
                } else {
                    SpecialNode::StartDot
                },
                defined_explicitly: true,
                subgraph_idx: None,
            });
            map.insert(key, idx);
            return idx;
        }
        if let Some(&idx) = map.get(trimmed) {
            idx
        } else {
            let idx = nodes.len();
            nodes.push(RawNode {
                id: trimmed.to_string(),
                lines: vec![trimmed.to_string()],
                shape: NodeShape::RoundRect,
                special: SpecialNode::Normal,
                defined_explicitly: false,
                subgraph_idx: None,
            });
            map.insert(trimmed.to_string(), idx);
            idx
        }
    };

    for &line in lines {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("direction ") {
            dir = parse_direction(line);
            continue;
        }
        if lower.starts_with("state ") && line.contains(" as ") && !line.contains("-->") {
            // `state "描述文本" as S1`
            let rest = line[6..].trim();
            if let Some(as_pos) = rest.to_ascii_lowercase().rfind(" as ") {
                let desc = rest[..as_pos].trim().trim_matches('"').to_string();
                let id = rest[as_pos + 4..].trim().trim_end_matches('{').trim();
                let idx = get_or_add(id, false, &mut nodes, &mut node_map, &mut star_counter);
                nodes[idx].lines = split_label_lines(&desc);
            }
            continue;
        }
        if let Some(arrow_pos) = line.find("-->") {
            let left = line[..arrow_pos].trim();
            let right_all = line[arrow_pos + 3..].trim();
            let (right, lbl) = match right_all.find(':') {
                Some(c) => (
                    right_all[..c].trim(),
                    Some(right_all[c + 1..].trim().to_string()).filter(|s| !s.is_empty()),
                ),
                None => (right_all, None),
            };
            if !left.is_empty() && !right.is_empty() {
                let u = get_or_add(left, false, &mut nodes, &mut node_map, &mut star_counter);
                let v = get_or_add(right, true, &mut nodes, &mut node_map, &mut star_counter);
                edges.push(RawEdge {
                    from: u,
                    to: v,
                    style: EdgeStyle::Solid,
                    arrow_start: false,
                    arrow_end: true,
                    label: lbl,
                });
            }
        }
    }

    if nodes.is_empty() {
        return empty_fallback(raw_code);
    }
    build_sugiyama_scene(dir, &nodes, &edges, &[])
}

// ==================== Sequence Diagram Parser & Layout ====================

fn layout_sequence_diagram(lines: &[&str], raw_code: &str) -> DiagramScene {
    struct Participant {
        id: String,
        label: String,
    }
    enum SeqEvent {
        Message {
            from: usize,
            to: usize,
            dashed: bool,
            text: String,
        },
        Note {
            p1: usize,
            p2: usize,
            text: String,
        },
        FrameStart {
            kind: String,
            label: String,
        },
        FrameEnd,
    }

    let mut parts: Vec<Participant> = Vec::new();
    let mut part_map: HashMap<String, usize> = HashMap::new();
    let mut events: Vec<SeqEvent> = Vec::new();

    let ensure_part = |id: &str,
                       alias: Option<&str>,
                       parts: &mut Vec<Participant>,
                       map: &mut HashMap<String, usize>|
     -> usize {
        let key = id.trim().to_string();
        if let Some(&idx) = map.get(&key) {
            if let Some(a) = alias {
                parts[idx].label = a.trim().trim_matches('"').to_string();
            }
            idx
        } else {
            let idx = parts.len();
            let label = alias.unwrap_or(&key).trim().trim_matches('"').to_string();
            parts.push(Participant {
                id: key.clone(),
                label,
            });
            map.insert(key, idx);
            idx
        }
    };

    for &line in lines {
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("autonumber")
            || lower.starts_with("activate ")
            || lower.starts_with("deactivate ")
        {
            continue;
        }
        if lower.starts_with("participant ") || lower.starts_with("actor ") {
            let kw_len = if lower.starts_with("participant ") {
                12
            } else {
                6
            };
            let rest = line[kw_len..].trim();
            if let Some(as_pos) = rest.to_ascii_lowercase().find(" as ") {
                let id = &rest[..as_pos];
                let alias = &rest[as_pos + 4..];
                ensure_part(id, Some(alias), &mut parts, &mut part_map);
            } else {
                ensure_part(rest, None, &mut parts, &mut part_map);
            }
            continue;
        }
        if lower.starts_with("note ") {
            // Note over A,B: text  OR  Note right of A: text
            if let Some(colon) = line.find(':') {
                let head = line[5..colon].trim();
                let text = line[colon + 1..].trim().to_string();
                let head_l = head.to_ascii_lowercase();
                let target_spec = if let Some(s) = head_l.strip_prefix("over ") {
                    &head[head.len() - s.len()..]
                } else if let Some(s) = head_l.strip_prefix("right of ") {
                    &head[head.len() - s.len()..]
                } else if let Some(s) = head_l.strip_prefix("left of ") {
                    &head[head.len() - s.len()..]
                } else {
                    head
                };
                let mut sp = target_spec.split(',');
                let a = sp.next().unwrap_or("A").trim();
                let b = sp.next().unwrap_or(a).trim();
                let p1 = ensure_part(a, None, &mut parts, &mut part_map);
                let p2 = ensure_part(b, None, &mut parts, &mut part_map);
                events.push(SeqEvent::Note { p1, p2, text });
            }
            continue;
        }
        for kw in ["loop ", "alt ", "opt ", "par ", "critical "] {
            if lower.starts_with(kw) {
                let kind = kw.trim().to_ascii_uppercase();
                let label = line[kw.len()..].trim().to_string();
                events.push(SeqEvent::FrameStart { kind, label });
                break;
            }
        }
        if lower == "end" {
            events.push(SeqEvent::FrameEnd);
            continue;
        }

        // Message arrows
        let arrows = ["-->>", "->>", "-->", "->", "--x", "-x", "--)", "-)"];
        for pat in arrows {
            if let Some(pos) = line.find(pat) {
                let left = line[..pos].trim();
                let right_all = line[pos + pat.len()..]
                    .trim()
                    .trim_start_matches(['+', '-']);
                let (right, msg) = match right_all.find(':') {
                    Some(c) => (right_all[..c].trim(), right_all[c + 1..].trim().to_string()),
                    None => (right_all.trim(), String::new()),
                };
                if !left.is_empty() && !right.is_empty() {
                    let u = ensure_part(left, None, &mut parts, &mut part_map);
                    let v = ensure_part(right, None, &mut parts, &mut part_map);
                    events.push(SeqEvent::Message {
                        from: u,
                        to: v,
                        dashed: pat.starts_with("--"),
                        text: msg,
                    });
                }
                break;
            }
        }
    }

    if parts.is_empty() {
        return empty_fallback(raw_code);
    }

    // Compute horizontal participant column spacing based on participant labels and message widths
    let mut col_gap = 156.0f32;
    for ev in &events {
        if let SeqEvent::Message {
            from, to, ref text, ..
        } = *ev
        {
            if from != to {
                let span = (from as isize - to as isize).unsigned_abs() as f32;
                let needed = (estimate_text_width(text, 12.5) + 48.0) / span;
                col_gap = col_gap.max(needed);
            }
        }
    }

    let pad_x = 32.0f32;
    let pad_y = 22.0f32;
    let box_h = 38.0f32;

    let box_widths: Vec<f32> = parts
        .iter()
        .map(|p| (estimate_text_width(&p.label, 13.5) + 28.0).max(96.0))
        .collect();
    let mut centers_x = Vec::with_capacity(parts.len());
    let mut cur_cx = pad_x + box_widths[0] * 0.5;
    centers_x.push(cur_cx);
    for i in 1..parts.len() {
        let min_step = (box_widths[i - 1] + box_widths[i]) * 0.5 + 32.0;
        cur_cx += col_gap.max(min_step);
        centers_x.push(cur_cx);
    }

    let mut out_nodes = Vec::new();
    let mut out_edges = Vec::new();
    let mut out_subgraphs = Vec::new();
    let mut frame_stack: Vec<(String, String, f32)> = Vec::new();

    // Top actor boxes
    for (i, p) in parts.iter().enumerate() {
        let bw = box_widths[i];
        out_nodes.push(DiagramNode {
            id: p.id.clone(),
            rect: FRect {
                x: centers_x[i] - bw * 0.5,
                y: pad_y,
                w: bw,
                h: box_h,
            },
            shape: NodeShape::RoundRect,
            lines: vec![p.label.clone()],
            special: SpecialNode::ActorBox,
        });
    }

    let mut cur_y = pad_y + box_h + 36.0;
    let mut max_right = centers_x.last().copied().unwrap_or(160.0)
        + box_widths.last().copied().unwrap_or(96.0) * 0.5
        + pad_x;

    for ev in events {
        match ev {
            SeqEvent::Message {
                from,
                to,
                dashed,
                text,
            } => {
                let style = if dashed {
                    EdgeStyle::Dashed
                } else {
                    EdgeStyle::Solid
                };
                if from == to {
                    let x = centers_x[from];
                    let loop_w = 46.0;
                    let loop_h = 26.0;
                    let lw = estimate_text_width(&text, 12.0) + 14.0;
                    max_right = max_right.max(x + loop_w + lw + 24.0);
                    let label = if text.is_empty() {
                        None
                    } else {
                        Some((
                            x + loop_w + lw * 0.5 + 4.0,
                            cur_y + loop_h * 0.5,
                            lw,
                            20.0,
                            text,
                        ))
                    };
                    out_edges.push(DiagramEdge {
                        points: vec![
                            (x, cur_y),
                            (x + loop_w, cur_y),
                            (x + loop_w, cur_y + loop_h),
                            (x, cur_y + loop_h),
                        ],
                        is_bezier: false,
                        style,
                        arrow_end: true,
                        arrow_start: false,
                        label,
                    });
                    cur_y += loop_h + 30.0;
                } else {
                    let x1 = centers_x[from];
                    let x2 = centers_x[to];
                    let label = if text.is_empty() {
                        None
                    } else {
                        let lw = estimate_text_width(&text, 12.0) + 14.0;
                        Some(((x1 + x2) * 0.5, cur_y - 12.0, lw, 19.0, text))
                    };
                    out_edges.push(DiagramEdge {
                        points: vec![(x1, cur_y), (x2, cur_y)],
                        is_bezier: false,
                        style,
                        arrow_end: true,
                        arrow_start: false,
                        label,
                    });
                    cur_y += 42.0;
                }
            }
            SeqEvent::Note { p1, p2, text } => {
                let left_c = centers_x[p1.min(p2)];
                let right_c = centers_x[p1.max(p2)];
                let nw = (estimate_text_width(&text, 12.5) + 28.0).max(right_c - left_c + 64.0);
                let cx = (left_c + right_c) * 0.5;
                out_nodes.push(DiagramNode {
                    id: String::new(),
                    rect: FRect {
                        x: cx - nw * 0.5,
                        y: cur_y - 10.0,
                        w: nw,
                        h: 32.0,
                    },
                    shape: NodeShape::Rect,
                    lines: split_label_lines(&text),
                    special: SpecialNode::NoteCard,
                });
                cur_y += 42.0;
            }
            SeqEvent::FrameStart { kind, label } => {
                frame_stack.push((kind, label, cur_y - 18.0));
                cur_y += 18.0;
            }
            SeqEvent::FrameEnd => {
                if let Some((kind, label, start_y)) = frame_stack.pop() {
                    let fx = pad_x * 0.5;
                    let fw = max_right - pad_x;
                    out_subgraphs.push(SubgraphBox {
                        rect: FRect {
                            x: fx,
                            y: start_y,
                            w: fw,
                            h: (cur_y - start_y).max(36.0),
                        },
                        title: format!("{kind}  {label}"),
                        dashed: true,
                    });
                    cur_y += 14.0;
                }
            }
        }
    }

    let lifeline_end = cur_y + 4.0;
    let mut lifelines = Vec::with_capacity(parts.len());
    for (i, p) in parts.iter().enumerate() {
        lifelines.push((centers_x[i], pad_y + box_h, lifeline_end));
        let bw = box_widths[i];
        out_nodes.push(DiagramNode {
            id: p.id.clone(),
            rect: FRect {
                x: centers_x[i] - bw * 0.5,
                y: lifeline_end,
                w: bw,
                h: box_h,
            },
            shape: NodeShape::RoundRect,
            lines: vec![p.label.clone()],
            special: SpecialNode::ActorBox,
        });
    }

    DiagramScene {
        width: max_right,
        height: lifeline_end + box_h + pad_y,
        subgraphs: out_subgraphs,
        lifelines,
        nodes: out_nodes,
        edges: out_edges,
        fallback_source: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flowchart_accepts_unicode_ids() {
        let scene = layout_mermaid("graph LR\n开始 -->|通过| 审核 --> 完成");
        assert_eq!(scene.nodes.len(), 3);
        assert_eq!(scene.edges.len(), 2);
    }

    #[test]
    fn test_welcome_flowchart_layout() {
        let src = r#"
flowchart LR
    A[编写 Markdown] --> B[Rust pulldown-cmark 解析]
    B --> C{包含 Mermaid?}
    C -- 否 --> D[毫秒级直接刷新预览]
    C -- 是 --> E[原生矢量渲染]
    D --> F[GitHub / 纸质双风格呈现]
    E --> F
"#;
        let scene = layout_mermaid(src);
        assert!(scene.fallback_source.is_none());
        assert_eq!(scene.nodes.len(), 6);
        assert_eq!(scene.edges.len(), 6);
        assert!(scene.width > 300.0 && scene.width.is_finite());
        assert!(scene.height > 80.0 && scene.height.is_finite());
        // Check diamond shape parsed
        assert!(scene.nodes.iter().any(|n| n.shape == NodeShape::Diamond));
        // Check edge labels "否" and "是" parsed
        let labels: Vec<&str> = scene
            .edges
            .iter()
            .filter_map(|e| e.label.as_ref().map(|l| l.4.as_str()))
            .collect();
        assert!(labels.contains(&"否"));
        assert!(labels.contains(&"是"));
    }

    #[test]
    fn test_subgraph_and_cycle_flowchart() {
        let src = r#"
flowchart TD
    subgraph 招投标审核
      S1([提交标书]) --> S2{合规性审查}
      S2 -->|退回修改| S1
    end
    S2 -->|通过| S3((归档))
"#;
        let scene = layout_mermaid(src);
        assert_eq!(scene.nodes.len(), 3);
        assert_eq!(scene.subgraphs.len(), 1);
        assert_eq!(scene.subgraphs[0].title, "招投标审核");
        assert!(scene
            .edges
            .iter()
            .all(|e| e.points.iter().all(|p| p.0.is_finite() && p.1.is_finite())));
    }

    #[test]
    fn test_sequence_and_state_diagrams() {
        let seq = "sequenceDiagram\n  participant U as 评标专家\n  participant S as 评审引擎\n  U->>S: 发起打分\n  S-->>U: 返回汇总\n";
        let s1 = layout_mermaid(seq);
        assert!(s1.fallback_source.is_none());
        assert_eq!(s1.lifelines.len(), 2);
        assert_eq!(s1.edges.len(), 2);

        let st = "stateDiagram-v2\n  [*] --> 待审\n  待审 --> 已批 : 同意\n  已批 --> [*]\n";
        let s2 = layout_mermaid(st);
        assert!(s2.fallback_source.is_none());
        assert_eq!(s2.nodes.len(), 4);
        assert_eq!(s2.edges.len(), 3);
    }
}
