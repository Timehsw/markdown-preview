//! Optional outline navigation, independent from the Windows page renderer.
//! Only local destinations are followed. Unsupported/malformed/encrypted PDFs
//! deliberately fall back to thumbnail navigation, never to shell execution.
mod index;
mod object;
#[cfg(test)]
mod tests;
use super::Bookmark;
use index::Index;
use object::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

const LIMIT: usize = 8192;

fn title(data: &[u8]) -> String {
    let s = if data.starts_with(&[0xfe, 0xff]) || data.starts_with(&[0xff, 0xfe]) {
        let units = data[2..].chunks_exact(2).take(512).map(|b| {
            if data[0] == 0xfe {
                u16::from_be_bytes([b[0], b[1]])
            } else {
                u16::from_le_bytes([b[0], b[1]])
            }
        });
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    } else if let Ok(s) = std::str::from_utf8(data) {
        s.trim_start_matches('\u{feff}').chars().take(512).collect()
    } else {
        // PDFDocEncoding differs from Latin-1 primarily in these two ranges.
        data.iter()
            .take(512)
            .map(|&b| match b {
                24..=31 => "˘ˇˆ˙˝˛˚˜".chars().nth((b - 24) as usize).unwrap_or('�'),
                128..=160 => "•†‡…—–ƒ⁄‹›−‰„“”‘’‚™ﬁﬂŁŒŠŸŽıłœšž�€"
                    .chars()
                    .nth((b - 128) as usize)
                    .unwrap_or('�'),
                _ => b as char,
            })
            .collect()
    };
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('\0', "")
}

#[derive(Clone)]
enum Target {
    Page(u32),
    Number(u32),
    Name(Vec<u8>),
}
fn target(db: &mut Index, v: &Value, depth: usize) -> Option<Target> {
    if depth > 6 {
        return None;
    }
    match v {
        Value::Ref(i) => {
            let obj = db.get(*i)?;
            target(db, &obj, depth + 1)
        }
        Value::List(a) => match a.first()? {
            Value::Ref(i) => Some(Target::Page(*i)),
            Value::Integer(n) => Some(Target::Number((*n).try_into().ok()?)),
            _ => None,
        },
        Value::Dict(_) => {
            if v.get(b"S").is_some() && !v.is(b"S", b"GoTo") {
                return None;
            }
            target(db, v.get(b"D")?, depth + 1)
        }
        Value::Bytes(s) if s.len() <= 512 => Some(Target::Name(s.clone())),
        _ => None,
    }
}
fn visit(
    db: &mut Index,
    value: &Value,
    f: impl FnOnce(&mut Index, &Value) -> Option<()>,
) -> Option<()> {
    if let Value::Ref(id) = value {
        let obj = db.get(*id)?;
        f(db, &obj)
    } else {
        f(db, value)
    }
}
fn destinations(
    db: &mut Index,
    root: &Value,
    wanted: &HashSet<Vec<u8>>,
) -> HashMap<Vec<u8>, Target> {
    let mut names = HashMap::new();
    let mut insert = |db: &mut Index, key: &[u8], v: &Value| {
        if wanted.contains(key) {
            if let Some(t) = target(db, v, 0) {
                names.insert(key.to_owned(), t);
            }
        }
    };
    if let Some(legacy) = root.get(b"Dests") {
        visit(db, legacy, |db, node| {
            if let Value::Dict(items) = node {
                for (k, v) in items {
                    insert(db, k, v);
                }
            }
            Some(())
        });
    }
    if let Some(tree) = root.get(b"Names") {
        visit(db, tree, |db, tree| {
            visit(db, tree.get(b"Dests")?, |db, node| {
                let mut pending = Vec::new();
                let mut seen = HashSet::new();
                let mut add = |db: &mut Index, d: &Value, pending: &mut Vec<u32>| {
                    if let Some(a) = d.get(b"Names").and_then(Value::list) {
                        for pair in a.chunks_exact(2) {
                            if let Some(k) = pair[0].bytes() {
                                insert(db, k, &pair[1]);
                            }
                        }
                    }
                    if let Some(a) = d.get(b"Kids").and_then(Value::list) {
                        pending.extend(
                            a.iter()
                                .filter_map(Value::reference)
                                .take(LIMIT.saturating_sub(pending.len())),
                        );
                    }
                };
                add(db, node, &mut pending);
                while let Some(id) = pending.pop() {
                    if seen.len() >= LIMIT {
                        break;
                    }
                    if seen.insert(id) {
                        if let Some(d) = db.get(id) {
                            add(db, &d, &mut pending);
                        }
                    }
                }
                Some(())
            })
        });
    }
    names
}
fn pages(db: &mut Index, first: u32) -> Option<(HashMap<u32, u32>, u32)> {
    let mut seen = HashSet::new();
    let mut map = HashMap::new();
    let mut pending = vec![first];
    let mut count = 0;
    while let Some(id) = pending.pop() {
        if !seen.insert(id) || seen.len() > 32000 {
            return None;
        }
        let obj = db.get(id)?;
        if obj.is(b"Type", b"Page") {
            map.insert(id, count);
            count += 1;
            continue;
        }
        visit(db, obj.get(b"Kids")?, |_, kids| {
            let kids = kids.list()?;
            if pending.len() + kids.len() > 32000 {
                return None;
            }
            for child in kids.iter().rev() {
                pending.push(child.reference()?);
            }
            Some(())
        })?;
    }
    Some((map, count))
}
fn read_inner(path: &Path) -> Option<Vec<Bookmark>> {
    let mut db = Index::open(path)?;
    let root = db.get(db.catalog)?;
    let mut first = None;
    visit(&mut db, root.get(b"Outlines")?, |_, d| {
        first = d.get(b"First")?.reference();
        Some(())
    })?;
    let mut pending = vec![(first?, 0usize)];
    let mut seen = HashSet::new();
    let mut list = Vec::new();
    let mut wanted = HashSet::new();
    while let Some((id, depth)) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        if seen.len() > LIMIT {
            break;
        }
        let Some(obj) = db.get(id) else {
            continue;
        };
        if let Some(next) = obj.get(b"Next").and_then(Value::reference) {
            pending.push((next, depth));
        }
        let mut text = String::new();
        if let Some(v) = obj.get(b"Title") {
            visit(&mut db, v, |_, v| {
                text = title(v.bytes()?);
                Some(())
            });
        }
        let dest = obj
            .get(b"Dest")
            .or_else(|| obj.get(b"A"))
            .and_then(|v| target(&mut db, v, 0));
        if let Some(Target::Name(k)) = &dest {
            wanted.insert(k.clone());
        }
        let keep = !text.is_empty() && (dest.is_some() || obj.get(b"First").is_some());
        if keep {
            list.push((text, depth, dest));
        }
        if depth < 32 {
            if let Some(child) = obj.get(b"First").and_then(Value::reference) {
                pending.push((child, depth + usize::from(keep)));
            }
        }
    }
    if list.is_empty() {
        return None;
    }
    let names = if wanted.is_empty() {
        HashMap::new()
    } else {
        destinations(&mut db, &root, &wanted)
    };
    let (refs, count) = pages(&mut db, root.get(b"Pages")?.reference()?)?;
    let mut result: Vec<Bookmark> = Vec::new();
    // Some outline parents are containers without a destination. Use the first
    // navigable descendant; never manufacture a jump to page one for a broken link.
    for (title, depth, dest) in list.into_iter().rev() {
        let page = match dest.as_ref().and_then(|d| match d {
            Target::Name(k) => names.get(k),
            _ => Some(d),
        }) {
            Some(Target::Page(id)) => refs.get(id).copied(),
            Some(Target::Number(n)) if *n < count => Some(*n),
            _ => None,
        }
        .or_else(|| result.last().filter(|b| b.depth > depth).map(|b| b.page));
        if let Some(page) = page {
            result.push(Bookmark { title, page, depth });
        }
    }
    result.reverse();
    Some(result)
}
pub fn read(path: &Path) -> Vec<Bookmark> {
    read_inner(path).unwrap_or_default()
}
