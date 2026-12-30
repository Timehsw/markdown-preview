//! Windows.Data.Pdf work stays on one MTA thread. No WinRT objects cross
//! the channel, and no page, reader or stream survives a render request.
use super::{Event, Tile};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use windows::{
    core::{HSTRING, PCWSTR},
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Foundation::Rect,
    Storage::{
        FileAccessMode,
        Streams::{DataReader, IRandomAccessStream, InMemoryRandomAccessStream},
    },
    Win32::System::WinRT::{
        CreateRandomAccessStreamOnFile, RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
    },
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() }
    }
}

fn load(path: &Path) -> Result<PdfDocument, String> {
    let absolute = std::path::absolute(path).map_err(|e| e.to_string())?;
    let path = HSTRING::from(absolute.as_os_str());
    // StorageFile::GetFileFromPathAsync rejects verbatim paths (\\?\), which
    // are common in the native file picker. Open a seekable, read-only stream.
    let file: IRandomAccessStream = unsafe {
        CreateRandomAccessStreamOnFile(PCWSTR(path.as_ptr()), FileAccessMode::Read.0 as u32)
    }
    .map_err(|e| format!("无法读取 PDF 文件：{e}"))?;
    PdfDocument::LoadFromStreamAsync(&file)
        .and_then(|op| op.join())
        .map_err(|e| {
            if e.code().0 as u32 == 0x8007052e {
                "此 PDF 需密码，请先用其他阅读器解锁。".to_string()
            } else {
                format!("无法打开 PDF，请检查文件是否损坏或加密：{e}")
            }
        })
}

fn source_rect(tile: Tile, width: f32, height: f32) -> Result<Rect, String> {
    if tile.w == 0
        || tile.h == 0
        || tile.w > tile.full_w
        || tile.h > tile.full_h
        || tile.x > tile.full_w - tile.w
        || tile.y > tile.full_h - tile.h
        || u64::from(tile.w) * u64::from(tile.h) > 8_388_608
    {
        return Err("PDF 渲染区域超出范围".into());
    }
    let x = |n: u32| (n as f64 * width as f64 / tile.full_w as f64) as f32;
    let y = |n: u32| (n as f64 * height as f64 / tile.full_h as f64) as f32;
    let left = x(tile.x);
    let top = y(tile.y);
    Ok(Rect {
        X: left,
        Y: top,
        Width: x(tile.x + tile.w) - left,
        Height: y(tile.y + tile.h) - top,
    })
}

#[cfg(test)]
thread_local! { static RENDERS:std::cell::Cell<usize>=const {std::cell::Cell::new(0)}; }
fn render(doc: &PdfDocument, tile: Tile, scale: f32) -> Result<Vec<u8>, String> {
    #[cfg(test)]
    RENDERS.set(RENDERS.get() + 1);
    let page = doc
        .GetPage(tile.page)
        .map_err(|e| format!("读取 PDF 页面失败：{e}"))?;
    let result = (|| {
        let size = page.Size().map_err(|e| e.to_string())?;
        let rect = source_rect(tile, size.Width, size.Height)?;
        let winrt = || -> windows::core::Result<Vec<u8>> {
            let options = PdfPageRenderOptions::new()?;
            options.SetSourceRect(rect)?;
            let dest = |px: u32| ((px as f32 / scale).round() as u32).max(1);
            options.SetDestinationWidth(dest(tile.w))?;
            options.SetDestinationHeight(dest(tile.h))?;
            let stream = InMemoryRandomAccessStream::new()?;
            page.RenderWithOptionsToStreamAsync(&stream, &options)?
                .join()?;
            let len = stream.Size()?;
            if len == 0 || len > 40 * 1024 * 1024 {
                return Ok(Vec::new());
            }
            let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
            let count = reader.LoadAsync(len as u32)?.join()?;
            let mut bytes = vec![0; count as usize];
            reader.ReadBytes(&mut bytes)?;
            let _ = reader.Close();
            let _ = stream.Close();
            if count as u64 != len {
                bytes.clear();
            }
            Ok(bytes)
        };
        let png = winrt().map_err(|e| format!("PDF 页面渲染失败：{e}"))?;
        if png.len() < 24 || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("PDF 页面输出无效".into());
        }
        Ok(png)
    })();
    let _ = page.Close();
    result
}

// WinRT interprets destination dimensions as DIPs and may apply a legacy
// resolution scale (e.g. 180% on a 200% desktop). Measure it exactly once on
// a small corner of the first requested page, never on a full-size bitmap.
fn output_scale(doc: &PdfDocument, page: u32) -> f32 {
    let probe = Tile {
        page,
        full_w: 1000,
        full_h: 1000,
        x: 0,
        y: 0,
        w: 100,
        h: 100,
        thumb: true,
    };
    render(doc, probe, 1.)
        .ok()
        .map(|png| {
            let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
            (width as f32 / 100.).clamp(1., 5.)
        })
        .unwrap_or(1.)
}

// Each message replaces, rather than extends, the viewport's pending work.
fn newest(requests: &Receiver<Vec<Tile>>, pending: &mut Vec<Tile>) -> Option<bool> {
    let mut changed = false;
    loop {
        match requests.try_recv() {
            Ok(mut tiles) => {
                tiles.reverse();
                *pending = tiles;
                changed = true;
            }
            Err(TryRecvError::Empty) => return Some(changed),
            Err(TryRecvError::Disconnected) => return None,
        }
    }
}

pub(super) fn run(
    path: PathBuf,
    requests: Receiver<Vec<Tile>>,
    emit: impl Fn(Event) -> bool,
    archive: super::cache::Shared,
) {
    if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
        emit(Event::Error(format!("初始化 PDF 预览失败：{e}")));
        return;
    }
    let _apartment = Apartment;
    let mut pending = Vec::new();
    if newest(&requests, &mut pending).is_none() {
        return;
    }
    let doc = match load(&path) {
        Ok(doc) => doc,
        Err(e) => {
            emit(Event::Error(e));
            return;
        }
    };
    archive.lock().unwrap().validate(&path);
    let count = match doc.PageCount() {
        Ok(n) if n > 0 && n <= 1_000_000 => n,
        _ => {
            emit(Event::Error("PDF 页数无效".into()));
            return;
        }
    };
    let mut sizes = Vec::with_capacity(count as usize);
    for n in 0..count {
        if newest(&requests, &mut pending).is_none() {
            return;
        }
        let size = doc.GetPage(n).and_then(|p| {
            let size = p.Size();
            let _ = p.Close();
            size
        });
        match size {
            Ok(s)
                if s.Width.is_finite() && s.Height.is_finite() && s.Width > 0. && s.Height > 0. =>
            {
                sizes.push((s.Width, s.Height))
            }
            _ => {
                emit(Event::Error(format!("PDF 第 {} 页尺寸无效", n + 1)));
                return;
            }
        }
    }
    if !emit(Event::Ready(sizes)) {
        return;
    }
    let mut scale = None;
    loop {
        if pending.is_empty() {
            let Ok(mut next) = requests.recv() else {
                return;
            };
            next.reverse();
            pending = next;
        }
        if newest(&requests, &mut pending).is_none() {
            return;
        }
        if let Some(&tile) = pending.last() {
            let hit = archive.lock().unwrap().get(tile);
            if let Some(bytes) = hit {
                pending.pop();
                if !emit(Event::Rendered(tile, Ok(bytes))) {
                    return;
                }
                continue;
            }
        }
        if scale.is_none() {
            if let Some(tile) = pending.last() {
                scale = Some(output_scale(&doc, tile.page));
            }
            if newest(&requests, &mut pending).is_none() {
                return;
            }
        }
        let Some(tile) = pending.pop() else {
            continue;
        };
        let result = render(&doc, tile, scale.unwrap_or(1.));
        if let Ok(bytes) = &result {
            archive.lock().unwrap().insert(tile, bytes);
        }
        match newest(&requests, &mut pending) {
            None => return,
            Some(true) if !pending.contains(&tile) => continue,
            _ => {}
        }
        if !emit(Event::Rendered(tile, result)) {
            return;
        }
        if newest(&requests, &mut pending).is_none() {
            return;
        }
        pending.retain(|t| *t != tile);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    const BASE: Tile = Tile {
        page: 0,
        full_w: 1400,
        full_h: 1979,
        x: 0,
        y: 0,
        w: 700,
        h: 989,
        thumb: false,
    };

    #[test]
    fn source_edges_meet_and_stale_work_is_replaced() {
        let sibling = Tile { x: 700, ..BASE };
        let left = source_rect(BASE, 793.76, 1122.56).unwrap();
        let right = source_rect(sibling, 793.76, 1122.56).unwrap();
        assert_eq!(left.X + left.Width, right.X);
        assert_eq!(right.X + right.Width, 793.76);
        assert!(source_rect(
            Tile {
                x: u32::MAX,
                ..BASE
            },
            793.76,
            1122.56
        )
        .is_err());
        let (tx, rx) = mpsc::channel();
        let mut pending = vec![];
        tx.send(vec![BASE]).unwrap();
        tx.send(vec![sibling, BASE]).unwrap();
        assert_eq!(newest(&rx, &mut pending), Some(true));
        assert_eq!(pending.pop(), Some(sibling));
        tx.send(vec![]).unwrap();
        assert_eq!(newest(&rx, &mut pending), Some(true));
        assert!(pending.is_empty());
        drop(tx);
        assert_eq!(newest(&rx, &mut pending), None);
    }

    #[test]
    #[ignore = "需要至少两页的本机 PDF；使用 MARKLITE_TEST_PDF"]
    fn winrt_return_to_recent_pages_without_rerender() {
        let path = PathBuf::from(std::env::var_os("MARKLITE_TEST_PDF").unwrap());
        let archive = super::super::cache::Shared::default();
        let order = [BASE, Tile { page: 1, ..BASE }, BASE];
        for warm in [false, true] {
            let (tx, rx) = mpsc::channel();
            let n = std::cell::Cell::new(0);
            RENDERS.set(0);
            run(
                path.clone(),
                rx,
                |event| {
                    match event {
                        Event::Ready(sizes) => {
                            assert!(sizes.len() >= 2);
                            tx.send(vec![order[0]]).unwrap();
                        }
                        Event::Rendered(tile, result) => {
                            assert_eq!(tile, order[n.get()]);
                            assert!(!result.unwrap().is_empty());
                            n.set(n.get() + 1);
                            if n.get() == order.len() {
                                return false;
                            }
                            tx.send(vec![order[n.get()]]).unwrap();
                        }
                        Event::Error(e) => panic!("{e}"),
                        _ => {}
                    }
                    true
                },
                archive.clone(),
            );
            assert_eq!(n.get(), 3);
            println!(
                "warm={warm}, three requests, WinRT renders including DPI probe: {}",
                RENDERS.get()
            );
            assert_eq!(RENDERS.get(), if warm { 0 } else { 3 });
        }
    }
    #[test]
    #[ignore = "需要本机 PDF；MARKLITE_TEST_PDF 可指定验收文件"]
    fn winrt_tiles_on_current_display() {
        let path = std::env::var_os("MARKLITE_TEST_PDF")
            .map(PathBuf::from)
            .unwrap_or_else(|| "target/reports/input-soe.pdf".into());
        let start = std::time::Instant::now();
        let (tx, rx) = mpsc::channel();
        let results = std::cell::Cell::new(0);
        run(
            path,
            rx,
            |event| match event {
                Event::Ready(sizes) => {
                    println!(
                        "PDF {} pages in {:?}, first page {:?}",
                        sizes.len(),
                        start.elapsed(),
                        sizes[0]
                    );
                    tx.send(vec![
                        BASE,
                        Tile {
                            x: 700,
                            y: 989,
                            h: 990,
                            ..BASE
                        },
                        Tile {
                            full_w: 5600,
                            full_h: 7916,
                            x: 1400,
                            y: 1000,
                            w: 1024,
                            h: 1024,
                            ..BASE
                        },
                        Tile {
                            page: sizes.len() as u32 - 1,
                            full_w: 160,
                            full_h: 226,
                            w: 160,
                            h: 226,
                            thumb: true,
                            ..BASE
                        },
                    ])
                    .unwrap();
                    true
                }
                Event::Rendered(t, r) => {
                    let png = r.unwrap();
                    let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
                    let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
                    println!("{:?}: {w}x{h} bytes {} {:?}", t, png.len(), start.elapsed());
                    assert!(w.abs_diff(t.w) <= 3 && h.abs_diff(t.h) <= 3);
                    results.set(results.get() + 1);
                    !t.thumb
                }
                Event::Error(reason) => panic!("{reason}"),
                _ => true,
            },
            Default::default(),
        );
        assert_eq!(results.get(), 4);
    }
}
