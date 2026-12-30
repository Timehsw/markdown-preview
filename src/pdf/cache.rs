//! A small compressed second tier. The display keeps only visible decoded
//! bitmaps, while revisiting a page need not invoke Windows.Data.Pdf again.
use super::Tile;
use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
    time::SystemTime,
};
pub(super) type Shared = Arc<Mutex<Archive>>;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_TILES: usize = 96;

#[derive(Default)]
pub(super) struct Archive {
    version: Option<(SystemTime, u64)>,
    entries: VecDeque<(Tile, Vec<u8>)>,
    bytes: usize,
}
impl Archive {
    pub(super) fn validate(&mut self, path: &Path) {
        let version = path
            .metadata()
            .ok()
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        if version.is_none() || self.version != version {
            *self = Self {
                version,
                ..Default::default()
            };
        }
    }
    pub(super) fn get(&mut self, key: Tile) -> Option<Vec<u8>> {
        let i = self.entries.iter().position(|(tile, _)| *tile == key)?;
        let item = self.entries.remove(i)?;
        let bytes = item.1.clone();
        self.entries.push_front(item);
        Some(bytes)
    }
    pub(super) fn insert(&mut self, key: Tile, bytes: &[u8]) {
        if bytes.len() > MAX_BYTES {
            return;
        }
        while self.bytes + bytes.len() > MAX_BYTES || self.entries.len() >= MAX_TILES {
            if let Some((_, data)) = self.entries.pop_back() {
                self.bytes -= data.len();
            } else {
                break;
            }
        }
        self.bytes += bytes.len();
        self.entries.push_front((key, bytes.to_vec()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_scale_sensitive() {
        let mut a = Archive::default();
        let key = Tile::thumb(0, (800., 1200.));
        let data = vec![0; MAX_BYTES / 2];
        a.insert(key, &data);
        a.insert(Tile { page: 1, ..key }, &data);
        assert!(a.get(key).is_some());
        a.insert(Tile { page: 2, ..key }, &data);
        assert!(a.get(Tile { page: 1, ..key }).is_none());
        assert!(a
            .get(Tile {
                full_w: 1000,
                ..key
            })
            .is_none());
        assert!(a.get(key).is_some());
        assert!(a.bytes <= MAX_BYTES);
        a.validate(Path::new("Cargo.toml"));
        assert!(a.entries.is_empty());
    }
}
