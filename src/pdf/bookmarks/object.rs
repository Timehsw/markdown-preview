//! A small, bounded reader for the direct objects used by PDF outlines.
//! Streams are never scanned for keywords; the index reader follows their lengths.
use std::ops::Range;

#[derive(Debug)]
pub(super) enum Value {
    Ref(u32),
    Integer(u64),
    Bytes(Vec<u8>), // names and literal / hex strings
    List(Vec<Value>),
    Dict(Vec<(Vec<u8>, Value)>),
    Other,
}
impl Value {
    pub fn get(&self, key: &[u8]) -> Option<&Self> {
        let Self::Dict(entries) = self else {
            return None;
        };
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }
    pub fn list(&self) -> Option<&[Self]> {
        if let Self::List(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        if let Self::Bytes(v) = self {
            Some(v)
        } else {
            None
        }
    }
    pub fn reference(&self) -> Option<u32> {
        if let Self::Ref(v) = self {
            Some(*v)
        } else {
            None
        }
    }
    pub fn integer(&self) -> Option<u64> {
        if let Self::Integer(v) = self {
            Some(*v)
        } else {
            None
        }
    }
    pub fn size(&self) -> Option<usize> {
        self.integer()?.try_into().ok()
    }
    pub fn is(&self, key: &[u8], value: &[u8]) -> bool {
        self.get(key).and_then(Self::bytes) == Some(value)
    }
}

pub(super) fn number(bytes: &[u8]) -> Option<u64> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}
fn ws(c: u8) -> bool {
    matches!(c, 0 | 9 | 10 | 12 | 13 | 32)
}
fn delim(c: u8) -> bool {
    ws(c) || b"()<>[]{}/%".contains(&c)
}
fn digit(c: u8) -> Option<u8> {
    (c as char).to_digit(16).map(|n| n as u8)
}

pub(super) struct Parser<'a> {
    data: &'a [u8],
    pub pos: usize,
    remaining: usize,
}
impl<'a> Parser<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            remaining: 16384,
        }
    }
    fn byte(&mut self) -> Option<u8> {
        let c = *self.data.get(self.pos)?;
        self.pos += 1;
        Some(c)
    }
    fn take(&mut self, c: u8) -> bool {
        if self.data.get(self.pos) == Some(&c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn skip(&mut self) {
        loop {
            while self.data.get(self.pos).is_some_and(|c| ws(*c)) {
                self.pos += 1;
            }
            if !self.take(b'%') {
                return;
            }
            while self
                .data
                .get(self.pos)
                .is_some_and(|c| !matches!(c, b'\n' | b'\r'))
            {
                self.pos += 1;
            }
        }
    }
    fn run(&mut self) -> Range<usize> {
        let start = self.pos;
        while self.data.get(self.pos).is_some_and(|c| !delim(*c)) {
            self.pos += 1;
        }
        start..self.pos
    }
    pub fn word(&mut self) -> Option<&'a [u8]> {
        self.skip();
        let range = self.run();
        (!range.is_empty()).then(|| &self.data[range])
    }
    pub fn int(&mut self) -> Option<usize> {
        number(self.word()?)?.try_into().ok()
    }
    pub fn stream_start(&mut self) -> Option<usize> {
        if self.word()? != b"stream" {
            return None;
        }
        while self.take(b' ') || self.take(b'\t') {}
        let cr = self.take(b'\r');
        (self.take(b'\n') || cr).then_some(self.pos)
    }
    fn name(&mut self) -> Option<Vec<u8>> {
        if !self.take(b'/') {
            return None;
        }
        let range = self.run();
        let mut s = &self.data[range];
        let mut v = Vec::new();
        while !s.is_empty() {
            if s[0] == b'#' && s.len() >= 3 {
                if let (Some(a), Some(b)) = (digit(s[1]), digit(s[2])) {
                    v.push(a * 16 + b);
                    s = &s[3..];
                    continue;
                }
            }
            v.push(s[0]);
            s = &s[1..];
        }
        Some(v)
    }
    fn literal(&mut self) -> Option<Value> {
        let mut level = 1;
        let mut v = Vec::new();
        while level != 0 {
            let c = self.byte()?;
            match c {
                b'(' => {
                    level += 1;
                    v.push(c);
                }
                b')' => {
                    level -= 1;
                    if level != 0 {
                        v.push(c);
                    }
                }
                b'\r' => {
                    self.take(b'\n');
                    v.push(b'\n');
                }
                b'\\' => match self.byte()? {
                    b'n' => v.push(b'\n'),
                    b'r' => v.push(b'\r'),
                    b't' => v.push(b'\t'),
                    b'b' => v.push(8),
                    b'f' => v.push(12),
                    b'\r' => {
                        self.take(b'\n');
                    }
                    b'\n' => (),
                    ch @ b'0'..=b'7' => {
                        let mut d = ch - b'0';
                        for _ in 0..2 {
                            if let Some(&n @ b'0'..=b'7') = self.data.get(self.pos) {
                                d = d.wrapping_mul(8).wrapping_add(n - b'0');
                                self.pos += 1;
                            } else {
                                break;
                            }
                        }
                        v.push(d);
                    }
                    ch => v.push(ch),
                },
                _ => v.push(c),
            }
        }
        Some(Value::Bytes(v))
    }
    fn hex(&mut self) -> Option<Value> {
        let mut first = None;
        let mut v = Vec::new();
        loop {
            let c = self.byte()?;
            if ws(c) {
                continue;
            }
            if c == b'>' {
                break;
            }
            let n = digit(c)?;
            if let Some(hi) = first.take() {
                v.push(hi * 16 + n);
            } else {
                first = Some(n);
            }
        }
        if let Some(n) = first {
            v.push(n * 16);
        }
        Some(Value::Bytes(v))
    }
    pub fn value(&mut self) -> Option<Value> {
        self.parse(0)
    }
    fn parse(&mut self, depth: u8) -> Option<Value> {
        if depth > 24 {
            return None;
        }
        self.remaining = self.remaining.checked_sub(1)?;
        self.skip();
        match self.byte()? {
            b'[' => {
                let mut v = Vec::new();
                loop {
                    self.skip();
                    if self.take(b']') {
                        break;
                    }
                    v.push(self.parse(depth + 1)?);
                }
                Some(Value::List(v))
            }
            b'<' if self.take(b'<') => {
                let mut pairs = Vec::new();
                loop {
                    self.skip();
                    if self.take(b'>') {
                        if !self.take(b'>') {
                            return None;
                        }
                        break;
                    }
                    pairs.push((self.name()?, self.parse(depth + 1)?));
                }
                Some(Value::Dict(pairs))
            }
            b'<' => self.hex(),
            b'(' => self.literal(),
            b'/' => {
                self.pos -= 1;
                Some(Value::Bytes(self.name()?))
            }
            _ => {
                self.pos -= 1;
                let Some(n) = number(self.word()?) else {
                    return Some(Value::Other);
                };
                let here = self.pos;
                if self.int().is_some() && self.word() == Some(&b"R"[..]) {
                    return Some(Value::Ref(n.try_into().ok()?));
                }
                self.pos = here;
                Some(Value::Integer(n))
            }
        }
    }
}
