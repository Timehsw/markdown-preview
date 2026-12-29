use super::*;

type Row = Vec<Vec<Line>>;
struct Grid<'a> {
    x: i32,
    width: i32,
    edges: Vec<i32>,
    lh: i32,
    pad: i32,
    align: &'a [ColAlign],
    font: Font,
}
impl Grid<'_> {
    fn row(&self, d: &mut Device, cells: &[Vec<InlineSpan>], header: bool) -> Result<Row> {
        let f = Font {
            bold: header,
            ..self.font
        };
        self.edges
            .windows(2)
            .enumerate()
            .map(|(i, e)| {
                d.lines(
                    cells.get(i).map_or(&[], Vec::as_slice),
                    f,
                    e[1] - e[0] - self.pad * 2,
                    0,
                )
            })
            .collect()
    }
    fn lines(row: &Row) -> usize {
        row.iter().map(Vec::len).max().unwrap_or(1)
    }
    fn height(&self, n: usize) -> i32 {
        n as i32 * self.lh + 2 * self.pad
    }
}
impl Report<'_> {
    fn table_row(
        &mut self,
        g: &Grid,
        row: &Row,
        header: bool,
        from: usize,
        count: usize,
    ) -> Result {
        let h = g.height(count);
        let edge = if self.template == Template::Soe {
            0x333333
        } else {
            0x9EAFBF
        };
        if header {
            self.d.fill(g.x, self.y, g.width, h, self.style.head_fill)?;
        }
        for (i, cell) in row.iter().enumerate() {
            let x = g.edges[i];
            let end = g.edges[i + 1];
            self.d.fill(x, self.y, self.rule, h, edge)?;
            let alg = if header {
                ColAlign::Center
            } else {
                g.align.get(i).copied().unwrap_or(ColAlign::Left)
            };
            for (j, l) in cell.iter().skip(from).take(count).enumerate() {
                let start = match alg {
                    ColAlign::Left => x + g.pad,
                    ColAlign::Center => (x + end - l.width) / 2,
                    ColAlign::Right => end - g.pad - l.width,
                };
                self.d.draw_line(
                    l,
                    start,
                    self.y + g.pad + j as i32 * g.lh,
                    g.lh,
                    if header { self.style.accent } else { self.ink },
                )?;
            }
        }
        self.d.fill(g.x + g.width, self.y, self.rule, h, edge)?;
        self.d.fill(g.x, self.y, g.width, self.rule, edge)?;
        self.y += h;
        self.d
            .fill(g.x, self.y, g.width + self.rule, self.rule, edge)
    }
    pub(super) fn table(
        &mut self,
        x: i32,
        width: i32,
        align: &[ColAlign],
        headers: &[Vec<InlineSpan>],
        rows: &[Vec<Vec<InlineSpan>>],
    ) -> Result {
        let n = headers
            .len()
            .max(align.len())
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        if n == 0 {
            return Ok(());
        }
        let pad = self.d.pt(4.);
        let font_size = self
            .d
            .pt(if self.template == Template::Soe {
                12.
            } else {
                10.
            })
            .min(width / n as i32 - pad * 2);
        if font_size < self.d.pt(6.) {
            return Err("表格列数过多，无法在 A4 纵向页面中清晰排版，请先拆分表格。".into());
        }
        // Reserve a readable minimum, then distribute the remaining space by
        // capped content width. Sequence numbers must not crowd out long notes.
        let mut weights = vec![2; n];
        for row in std::iter::once(headers).chain(rows.iter().map(Vec::as_slice)) {
            for (w, cell) in weights.iter_mut().zip(row) {
                let units = cell
                    .iter()
                    .flat_map(|s| s.text.chars())
                    .take(48)
                    .map(|c| if c.is_ascii() { 1 } else { 2 })
                    .sum::<i32>();
                *w = (*w).max(units.min(48));
            }
        }
        let min = (font_size * 2 + pad * 2).min(width / n as i32);
        let free = width - min * n as i32;
        let total: i32 = weights.iter().sum();
        let mut used = 0;
        let mut edges = vec![x];
        for (i, w) in weights.iter().enumerate() {
            used += w;
            edges.push(x + min * (i + 1) as i32 + free * used / total);
        }
        let grid = Grid {
            x,
            width,
            edges,
            lh: font_size * 3 / 2,
            pad,
            align,
            font: Font::new(
                if self.template == Template::Standard {
                    "微软雅黑"
                } else {
                    "宋体"
                },
                font_size,
                false,
            ),
        };
        let head = grid.row(&mut self.d, headers, true)?;
        let hn = Grid::lines(&head);
        let hh = grid.height(hn);
        let available = self.end - self.top - hh;
        if available < grid.height(1) {
            return Err("表头过长，无法在 A4 页面中重复排版。请缩短表头或拆分表格。".into());
        }
        let mut need_header = true;
        if rows.is_empty() {
            self.room(hh)?;
            self.table_row(&grid, &head, true, 0, hn)?;
        }
        for cells in rows {
            let row = grid.row(&mut self.d, cells, false)?;
            let total = Grid::lines(&row);
            let mut from = 0;
            while from < total {
                let desired =
                    grid.height(total - from).min(available) + if need_header { hh } else { 0 };
                if self.y + desired > self.end {
                    self.next_page()?;
                    need_header = true;
                }
                if need_header {
                    self.table_row(&grid, &head, true, 0, hn)?;
                    need_header = false;
                }
                let count =
                    (((self.end - self.y - 2 * pad) / grid.lh).max(1) as usize).min(total - from);
                self.table_row(&grid, &row, false, from, count)?;
                from += count;
            }
        }
        Ok(())
    }
}
