use marklite::config::app_data_dir;
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::{
    Foundation::GENERIC_WRITE,
    Graphics::{Gdi::HBITMAP, Imaging::*},
    System::{
        Com::{CoCreateGuid, CoCreateInstance, CLSCTX_INPROC_SERVER},
        DataExchange::{
            CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        },
    },
};

/// Keep references portable when an image is inside the document folder.
pub fn reference(path: &Path, doc: Option<&Path>) -> String {
    let path = doc
        .and_then(Path::parent)
        .and_then(|dir| path.strip_prefix(dir).ok())
        .unwrap_or(path);
    let mut url = String::new();
    for c in path.to_string_lossy().chars() {
        match c {
            '\\' => url.push('/'),
            '%' | ' ' | '(' | ')' | '#' | '&' | '[' | ']' | '<' | '>' | '?' => {
                url.push_str(&format!("%{:02X}", c as u8));
            }
            _ => url.push(c),
        }
    }
    format!("![]({url})")
}

// Windows synthesizes CF_BITMAP from CF_DIB and CF_DIBV5 when needed.
const CF_BITMAP: u32 = 2;

struct Clipboard;
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn copy_bitmap(factory: &IWICImagingFactory, bitmap: HBITMAP) -> windows::core::Result<IWICBitmap> {
    // GDI bitmap alpha is undefined (often all zero for screenshots).
    unsafe { factory.CreateBitmapFromHBITMAP(bitmap, Default::default(), WICBitmapIgnoreAlpha) }
}

fn save_png(
    factory: &IWICImagingFactory,
    bitmap: &IWICBitmap,
    path: &Path,
) -> windows::core::Result<()> {
    unsafe {
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or_else(windows::core::Error::empty)?;
        frame.Initialize(None)?;
        frame.WriteSource(bitmap, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()
    }
}

/// Call on the COM-initialized UI thread. None means normal text paste can proceed.
pub fn paste(doc: Option<&Path>) -> Result<Option<String>, String> {
    let (factory, bitmap, id) = unsafe {
        if IsClipboardFormatAvailable(CF_BITMAP).is_err() {
            return Ok(None);
        }
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("无法启动图像编码器：{e}"))?;
        let id = CoCreateGuid().map_err(|e| e.to_string())?;
        OpenClipboard(None).map_err(|e| format!("无法打开剪贴板：{e}"))?;
        let _clipboard = Clipboard;
        let handle = GetClipboardData(CF_BITMAP).map_err(|e| format!("无法读取剪贴板图片：{e}"))?;
        let bitmap =
            copy_bitmap(&factory, HBITMAP(handle.0)).map_err(|e| format!("无法复制图片：{e}"))?;
        (factory, bitmap, id)
    }; // Release the clipboard before file I/O and compression.
    let dir = doc
        .and_then(Path::parent)
        .map(|d| d.join("assets"))
        .unwrap_or_else(|| app_data_dir().join("pasted"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("无法创建图片目录：{e}"))?;
    let path = dir.join(format!("paste-{id:?}.png"));
    if let Err(e) = save_png(&factory, &bitmap, &path) {
        let _ = std::fs::remove_file(&path);
        return Err(format!("保存图片失败：{e}"));
    }
    Ok(Some(reference(&path, doc)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_escape_markdown() {
        let doc = Some(Path::new(r"D:\文档\a.md"));
        assert_eq!(
            reference(Path::new(r"D:\文档\图\方案 (1)%20#.png"), doc),
            "![](图/方案%20%281%29%2520%23.png)"
        );
        assert_eq!(
            reference(Path::new(r"E:\外部.png"), doc),
            "![](E:/外部.png)"
        );
        assert_eq!(
            reference(Path::new(r"D:\文档\图.png"), None),
            "![](D:/文档/图.png)"
        );
    }
}
