//! Random access to conventional and compressed PDF objects. Only xref and
//! object streams can be inflated. In particular, do not decode page content,
//! image streams, fonts or attachments while reading a navigation tree.
use super::object::{number, Parser, Value};
use flate2::read::ZlibDecoder;
use std::{
    collections::{HashSet, VecDeque},
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    path::Path,
    time::{Duration, Instant},
};

const MIB: usize = 1024 * 1024;
const MAX_OBJECTS: usize = 262144;
const MAX_DICT: usize = 256 * 1024;
const PACKED: u64 = 1 << 63;
const FREE: u64 = u64::MAX;

struct Stream {
    id: u32,
    data: Vec<u8>,
    offsets: Vec<(u32, usize)>,
}

pub(super) struct Index {
    file: File,
    len: u64,
    // 0: absent; FREE: deleted; otherwise an offset or a packed stream/index pair.
    locations: Vec<u64>,
    streams: VecDeque<Stream>,
    pub catalog: u32,
    reads: usize,
    inflated: usize,
    visits: usize,
    xref_entries: usize,
    deadline: Instant,
}
impl Index {
    pub fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let len = file.metadata().ok()?.len();
        let mut db = Self {
            file,
            len,
            locations: Vec::new(),
            streams: VecDeque::new(),
            catalog: 0,
            reads: 80 * MIB,
            inflated: 64 * MIB,
            visits: 32000,
            xref_entries: MAX_OBJECTS * 2,
            deadline: Instant::now() + Duration::from_secs(5),
        };
        let tail = db.chunk(len.saturating_sub(16384), 16384)?;
        let start = tail.windows(9).rposition(|s| s == b"startxref")? + 9;
        let offset = number(Parser::new(&tail[start..]).word()?)?;
        let mut todo = vec![(offset, false)];
        let mut seen = HashSet::new();
        while let Some((pos, hybrid)) = todo.pop() {
            if pos == 0 || !seen.insert(pos) {
                continue;
            }
            if seen.len() > 64 {
                return None;
            }
            let preview = db.chunk(pos, 8)?;
            let trailer = if preview.starts_with(b"xref") {
                db.classic(pos + 4)?
            } else {
                db.compact(pos, hybrid)?
            };
            if trailer.get(b"Encrypt").is_some() {
                return None;
            }
            if db.catalog == 0 {
                db.catalog = trailer.get(b"Root").and_then(Value::reference).unwrap_or(0);
            }
            if let Some(prev) = trailer.get(b"Prev").and_then(Value::integer) {
                todo.push((prev, false));
            }
            if let Some(stm) = trailer.get(b"XRefStm").and_then(Value::integer) {
                todo.push((stm, true));
            }
        }
        (db.catalog != 0).then_some(db)
    }
    fn chunk(&mut self, pos: u64, cap: usize) -> Option<Vec<u8>> {
        if pos >= self.len || Instant::now() > self.deadline {
            return None;
        }
        let n = (self.len - pos).min(cap as u64) as usize;
        self.reads = self.reads.checked_sub(n)?;
        self.file.seek(SeekFrom::Start(pos)).ok()?;
        let mut buf = vec![0; n];
        self.file.read_exact(&mut buf).ok()?;
        Some(buf)
    }
    fn reserve(&mut self, start: usize, n: usize) -> Option<()> {
        let end = start.checked_add(n)?;
        if end > MAX_OBJECTS {
            return None;
        }
        self.xref_entries = self.xref_entries.checked_sub(n)?;
        if self.locations.len() < end {
            self.locations.resize(end, 0);
        }
        Some(())
    }
    fn classic(&mut self, pos: u64) -> Option<Value> {
        // Read xref tokens from a bounded buffered reader instead of reading the
        // whole file up to the trailer (incrementally updated PDFs may be huge).
        self.file.seek(SeekFrom::Start(pos)).ok()?;
        let mut reader = BufReader::new((&mut self.file).take((self.reads.min(8 * MIB)) as u64));
        let mut consumed = 0;
        let mut buf = Vec::with_capacity(24);
        let mut token = || -> Option<u64> {
            buf.clear();
            loop {
                let mut b = [0];
                reader.read_exact(&mut b).ok()?;
                consumed += 1;
                if b[0].is_ascii_whitespace() {
                    if !buf.is_empty() {
                        break;
                    }
                } else if b[0] == b'<' && buf == b"trailer" {
                    return Some(FREE - 1);
                } else if buf.len() < 24 {
                    buf.push(b[0]);
                } else {
                    return None;
                }
            }
            match &buf[..] {
                b"trailer" => Some(FREE),
                b"n" => Some(1),
                b"f" => Some(0),
                _ => number(&buf),
            }
        };
        let trailer = loop {
            let first = token()?;
            if first == FREE || first == FREE - 1 {
                break pos + consumed - u64::from(first != FREE);
            }
            let start = usize::try_from(first).ok()?;
            let n = usize::try_from(token()?).ok()?;
            let end = start.checked_add(n)?;
            if end > MAX_OBJECTS {
                return None;
            }
            self.xref_entries = self.xref_entries.checked_sub(n)?;
            if self.locations.len() < end {
                self.locations.resize(end, 0);
            }
            for dest in &mut self.locations[start..end] {
                let offset = token()?;
                token()?;
                let active = token()?;
                if *dest == 0 {
                    *dest = if active == 1 && offset < self.len {
                        offset
                    } else {
                        FREE
                    };
                }
            }
        };
        self.reads = self.reads.checked_sub(consumed as usize)?;
        let raw = self.chunk(trailer, MAX_DICT)?;
        Parser::new(&raw).value()
    }
    fn object(&mut self, pos: u64, want: Option<u32>) -> Option<(Value, Option<u64>)> {
        let mut cap = 1024;
        loop {
            let raw = self.chunk(pos, cap)?;
            let mut p = Parser::new(&raw);
            let id = p.int()?;
            if want.is_some_and(|w| id != w as usize) {
                return None;
            }
            p.int()?;
            if p.word()? != b"obj" {
                return None;
            }
            if let Some(v) = p.value() {
                if let Some(j) = p.stream_start() {
                    return Some((v, Some(pos + j as u64)));
                }
                if p.pos + 10 < raw.len() || raw.len() < cap || cap >= MAX_DICT {
                    return Some((v, None));
                }
            }
            if raw.len() < cap || cap >= MAX_DICT {
                return None;
            }
            cap *= 2;
        }
    }
    fn stream(&mut self, dict: &Value, at: u64) -> Option<Vec<u8>> {
        let len = dict.get(b"Length")?.size()?;
        if len == 0 || len > 4 * MIB {
            return None;
        }
        let encoded = self.chunk(at, len)?;
        fn only(v: &Value) -> Option<&Value> {
            if let Value::List(a) = v {
                if a.len() == 1 {
                    a.first()
                } else {
                    None
                }
            } else {
                Some(v)
            }
        }
        let Some(filter) = dict.get(b"Filter") else {
            return Some(encoded);
        };
        if !matches!(only(filter)?.bytes()?, b"FlateDecode" | b"Fl") {
            return None;
        }
        let cap = self.inflated.min(4 * MIB);
        let mut data = Vec::new();
        ZlibDecoder::new(&encoded[..])
            .take(cap as u64 + 1)
            .read_to_end(&mut data)
            .ok()?;
        if data.len() > cap {
            return None;
        }
        self.inflated -= data.len();
        if let Some(opts) = dict.get(b"DecodeParms").and_then(only) {
            let pred = opts.get(b"Predictor").and_then(Value::size).unwrap_or(1);
            if pred != 1 {
                let cols = opts.get(b"Columns")?.size()?;
                if !(10..=15).contains(&pred) || !(1..=128).contains(&cols) {
                    return None;
                }
                unfilter(&mut data, cols)?;
            }
        }
        Some(data)
    }
    fn compact(&mut self, pos: u64, hybrid: bool) -> Option<Value> {
        let (dict, at) = self.object(pos, None)?;
        let widths = dict.get(b"W")?.list()?;
        if widths.len() != 3 {
            return None;
        }
        let w = [widths[0].size()?, widths[1].size()?, widths[2].size()?];
        if w.iter().any(|n| *n > 8) || w[1] == 0 {
            return None;
        }
        let decoded = self.stream(&dict, at?)?;
        let mut bytes = &decoded[..];
        let mut field = |len: usize| -> Option<u64> {
            let d = bytes.get(..len)?;
            bytes = &bytes[len..];
            Some(d.iter().fold(0, |v, x| (v << 8) | *x as u64))
        };
        let default = [
            Value::Integer(0),
            Value::Integer(dict.get(b"Size")?.integer()?),
        ];
        let entries = dict.get(b"Index").and_then(Value::list).unwrap_or(&default);
        if entries.len() % 2 != 0 {
            return None;
        }
        for pair in entries.chunks_exact(2) {
            let start = pair[0].size()?;
            let n = pair[1].size()?;
            self.reserve(start, n)?;
            for slot in &mut self.locations[start..start + n] {
                let kind = if w[0] == 0 { 1 } else { field(w[0])? };
                let loc = field(w[1])?;
                let index = field(w[2])?;
                if *slot != 0 && !(hybrid && *slot == FREE) {
                    continue;
                }
                *slot = match kind {
                    1 if loc < self.len => loc,
                    2 if loc < MAX_OBJECTS as u64 && index < 16384 => PACKED | (loc << 32) | index,
                    _ => FREE,
                };
            }
        }
        Some(dict)
    }
    pub fn get(&mut self, id: u32) -> Option<Value> {
        self.visits = self.visits.checked_sub(1)?;
        if Instant::now() > self.deadline {
            return None;
        }
        let pos = *self.locations.get(id as usize)?;
        if pos == 0 || pos == FREE {
            return None;
        }
        if pos & PACKED == 0 {
            return self.object(pos, Some(id)).map(|o| o.0);
        }
        let sid = ((pos & !PACKED) >> 32) as u32;
        if !self.streams.iter().any(|s| s.id == sid) {
            let raw = *self.locations.get(sid as usize)?;
            if raw == 0 || raw & PACKED != 0 {
                return None;
            }
            let (meta, start) = self.object(raw, Some(sid))?;
            if !meta.is(b"Type", b"ObjStm") {
                return None;
            }
            let n = meta.get(b"N")?.size()?;
            let first = meta.get(b"First")?.size()?;
            if n > 16384 {
                return None;
            }
            let data = self.stream(&meta, start?)?;
            let mut header = Parser::new(data.get(..first)?);
            let mut offsets = Vec::with_capacity(n);
            for _ in 0..n {
                offsets.push((
                    header.int()?.try_into().ok()?,
                    first.checked_add(header.int()?)?,
                ));
            }
            while self.streams.len() >= 4
                || (!self.streams.is_empty()
                    && self.streams.iter().map(|s| s.data.len()).sum::<usize>() + data.len()
                        > 2 * MIB)
            {
                self.streams.pop_front();
            }
            self.streams.push_back(Stream {
                id: sid,
                data,
                offsets,
            });
        }
        let stream = self.streams.iter().find(|s| s.id == sid)?;
        let i = (pos as u32) as usize;
        let (actual, from) = *stream.offsets.get(i)?;
        if actual != id {
            return None;
        }
        let end = stream
            .offsets
            .get(i + 1)
            .map(|p| p.1)
            .unwrap_or(stream.data.len());
        if end.checked_sub(from)? > MAX_DICT {
            return None;
        }
        Parser::new(stream.data.get(from..end)?).value()
    }
}
// PDF cross-reference streams often encode 1-byte PNG Up deltas before deflation.
fn unfilter(data: &mut Vec<u8>, cols: usize) -> Option<()> {
    if data.len() % (cols + 1) != 0 {
        return None;
    }
    let rows = data.len() / (cols + 1);
    for row in 0..rows {
        let filter = data[row * (cols + 1)];
        for col in 0..cols {
            let at = row * cols + col;
            let byte = data[at + row + 1];
            let a = if col == 0 { 0 } else { data[at - 1] };
            let b = if row == 0 { 0 } else { data[at - cols] };
            let c = if row == 0 || col == 0 {
                0
            } else {
                data[at - cols - 1]
            };
            let delta = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((a as u16 + b as u16) / 2) as u8,
                4 => {
                    let p = a as i32 + b as i32 - c as i32;
                    [a, b, c]
                        .into_iter()
                        .min_by_key(|&x| (p - x as i32).abs())?
                }
                _ => return None,
            };
            data[at] = byte.wrapping_add(delta);
        }
    }
    data.truncate(rows * cols);
    Some(())
}
