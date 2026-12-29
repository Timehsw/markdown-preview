//! Small ZIP32 writer for DOCX OPC parts. All part names are fixed ASCII names.
//! PNG is stored as-is; XML uses raw DEFLATE. Neither needs a second file copy.
use flate2::{write::DeflateEncoder, Compression, Crc};
use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::Path,
};

pub(super) struct Package {
    out: BufWriter<File>,
    offset: u32,
    directory: Vec<u8>,
    entries: u16,
}

fn limit() -> io::Error {
    io::Error::other("导出内容超出 DOCX 容量限制，请拆分文档或压缩图片")
}
impl Package {
    pub fn create(path: &Path) -> io::Result<Self> {
        Ok(Self {
            out: BufWriter::new(File::create(path)?),
            offset: 0,
            directory: vec![],
            entries: 0,
        })
    }
    pub fn xml(&mut self, name: &str, body: &str) -> io::Result<()> {
        let mut deflate = DeflateEncoder::new(Vec::new(), Compression::fast());
        deflate.write_all(body.as_bytes())?;
        self.part(name, body.as_bytes(), &deflate.finish()?, 8)
    }
    pub fn png(&mut self, id: u32, png: &[u8]) -> io::Result<()> {
        self.part(&format!("word/media/image{id}.png"), png, png, 0)
    }
    fn part(&mut self, name: &str, raw: &[u8], data: &[u8], method: u16) -> io::Result<()> {
        let next = self.entries.checked_add(1).ok_or_else(limit)?;
        let name_len = u16::try_from(name.len()).map_err(|_| limit())?;
        let size = u32::try_from(raw.len()).map_err(|_| limit())?;
        let stored = u32::try_from(data.len()).map_err(|_| limit())?;
        let end = self
            .offset
            .checked_add(30 + u32::from(name_len))
            .and_then(|pos| pos.checked_add(stored))
            .ok_or_else(limit)?;
        let mut crc = Crc::new();
        crc.update(raw);
        let mut header = Vec::with_capacity(26);
        // Version, flags, method, DOS time and date (1980-01-01).
        for field in [20, 0, method, 0, 33] {
            header.extend(field.to_le_bytes());
        }
        for field in [crc.sum(), stored, size] {
            header.extend(field.to_le_bytes());
        }
        header.extend(name_len.to_le_bytes());
        header.extend([0; 2]);
        self.out.write_all(b"PK\x03\x04")?;
        self.out.write_all(&header)?;
        self.out.write_all(name.as_bytes())?;
        self.out.write_all(data)?;
        self.directory.extend(b"PK\x01\x02\x14\x00");
        self.directory.extend(header);
        self.directory.extend([0; 10]);
        self.directory.extend(self.offset.to_le_bytes());
        self.directory.extend(name.as_bytes());
        self.entries = next;
        self.offset = end;
        Ok(())
    }
    pub fn finish(mut self) -> io::Result<()> {
        let len = u32::try_from(self.directory.len()).map_err(|_| limit())?;
        self.offset
            .checked_add(len)
            .and_then(|pos| pos.checked_add(22))
            .ok_or_else(limit)?;
        self.out.write_all(&self.directory)?;
        self.out.write_all(b"PK\x05\x06\0\0\0\0")?;
        self.out.write_all(&self.entries.to_le_bytes())?;
        self.out.write_all(&self.entries.to_le_bytes())?;
        self.out.write_all(&len.to_le_bytes())?;
        self.out.write_all(&self.offset.to_le_bytes())?;
        self.out.write_all(&[0; 2])?;
        self.out.flush()
    }
}
