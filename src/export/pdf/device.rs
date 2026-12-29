//! Native print surface. The queue and its driver both have to match; never
//! fall back to whichever (possibly physical) printer is marked as default.
use super::{Picture, Result};
use crate::theme::colorref;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom},
    mem::size_of,
    os::windows::fs::OpenOptionsExt,
    path::Path,
    time::{Duration, Instant},
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{RECT, SIZE},
        Graphics::{Gdi::*, Imaging::*, Printing::*},
        Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW},
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    },
};

const PRINTER: PCWSTR = w!("Microsoft Print to PDF");

#[derive(Clone, Copy, Eq, PartialEq, Hash)]
pub(super) struct Font {
    pub family: &'static str,
    pub size: i32,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub link: bool,
}
impl Font {
    pub fn new(family: &'static str, size: i32, bold: bool) -> Self {
        Self {
            family,
            size,
            bold,
            italic: false,
            strike: false,
            link: false,
        }
    }
}

struct Queue(PRINTER_HANDLE);
impl Drop for Queue {
    fn drop(&mut self) {
        unsafe {
            let _ = ClosePrinter(self.0);
        }
    }
}
fn pdf_device() -> Result<HDC> {
    unsafe {
        let mut h = PRINTER_HANDLE::default();
        OpenPrinterW(PRINTER,&mut h,None).map_err(|_|"无法打开 Microsoft Print to PDF。请在“启用或关闭 Windows 功能”中开启该组件，并确认打印服务正在运行。")?;
        let queue = Queue(h);
        let mut size = 0;
        let _ = GetPrinterW(queue.0, 2, None, &mut size);
        if (size as usize) < size_of::<PRINTER_INFO_2W>() || size > 16 * 1024 * 1024 {
            return Err("无法读取 PDF 打印配置".into());
        }
        let mut buf = vec![0; size as usize];
        GetPrinterW(queue.0, 2, Some(&mut buf), &mut size).map_err(|e| e.to_string())?;
        let info = buf.as_ptr().cast::<PRINTER_INFO_2W>().read_unaligned();
        if info.pDriverName.is_null()
            || !info
                .pDriverName
                .to_string()
                .unwrap_or_default()
                .eq_ignore_ascii_case("Microsoft Print To PDF")
            || info.pPortName.is_null()
            || !info
                .pPortName
                .to_string()
                .unwrap_or_default()
                .eq_ignore_ascii_case("PORTPROMPT:")
        {
            return Err(
                "未找到使用标准端口的 Microsoft Print to PDF 虚拟打印机，已停止输出。".into(),
            );
        }
        if info.Status & (PRINTER_STATUS_PAUSED | PRINTER_STATUS_OFFLINE | PRINTER_STATUS_ERROR)
            != 0
        {
            return Err("Microsoft Print to PDF 已暂停、脱机或发生错误。".into());
        }
        // Explicit job-local settings; never change the user's global print preferences.
        let dm = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            dmSpecVersion: 0x401,
            dmFields: DM_PAPERSIZE | DM_ORIENTATION | DM_COPIES | DM_SCALE | DM_COLOR,
            Anonymous1: DEVMODEW_0 {
                Anonymous1: DEVMODEW_0_0 {
                    dmOrientation: DMORIENT_PORTRAIT as i16,
                    dmPaperSize: DMPAPER_A4 as i16,
                    dmScale: 100,
                    dmCopies: 1,
                    ..Default::default()
                },
            },
            dmColor: DMCOLOR_COLOR,
            ..Default::default()
        };
        let dc = CreateDCW(w!("WINSPOOL"), PRINTER, PCWSTR::null(), Some(&dm));
        if dc.is_invalid() {
            return Err("Microsoft Print to PDF 初始化失败".into());
        }
        Ok(dc)
    }
}

pub(super) struct Device {
    dc: HDC,
    active: bool,
    fonts: HashMap<Font, HFONT>,
    pub dpi: i32,
    pub page_w: i32,
    pub page_h: i32,
    pub offset_x: i32,
    pub offset_y: i32,
}
impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            if self.active {
                AbortDoc(self.dc);
            }
            let _ = DeleteDC(self.dc);
            for f in self.fonts.values() {
                let _ = DeleteObject((*f).into());
            }
        }
    }
}
impl Device {
    pub fn begin(path: &Path) -> Result<Self> {
        if !path.is_absolute() || path.try_exists().unwrap_or(true) {
            return Err("PDF 输出路径必须是尚不存在的绝对文件路径".into());
        }
        let dc = pdf_device()?;
        let caps = |index| unsafe { GetDeviceCaps(Some(dc), index) };
        let mut d = Self {
            dc,
            active: false,
            fonts: HashMap::new(),
            dpi: caps(LOGPIXELSY),
            page_w: caps(PHYSICALWIDTH),
            page_h: caps(PHYSICALHEIGHT),
            offset_x: caps(PHYSICALOFFSETX),
            offset_y: caps(PHYSICALOFFSETY),
        };
        if d.dpi <= 0
            || d.dpi != caps(LOGPIXELSX)
            || (d.page_w - d.mm(210.)).abs() > d.mm(1.)
            || (d.page_h - d.mm(297.)).abs() > d.mm(1.)
        {
            return Err("PDF 打印机未提供标准 A4 纵向页面".into());
        }
        let filename = HSTRING::from(path.as_os_str());
        let info = DOCINFOW {
            cbSize: size_of::<DOCINFOW>() as i32,
            lpszDocName: w!("MarkLite PDF"),
            lpszOutput: PCWSTR(filename.as_ptr()),
            ..Default::default()
        };
        if unsafe { StartDocW(dc, &info) } <= 0 {
            return Err("无法创建 PDF，请检查保存目录及打印服务。".into());
        }
        d.active = true;
        Ok(d)
    }
    pub fn mm(&self, n: f32) -> i32 {
        (n * self.dpi as f32 / 25.4).round() as i32
    }
    pub fn pt(&self, n: f32) -> i32 {
        (n * self.dpi as f32 / 72.).round() as i32
    }
    pub fn start_page(&self) -> Result<()> {
        unsafe {
            if StartPage(self.dc) <= 0 {
                return Err("无法开始 PDF 页面".into());
            }
            SetBkMode(self.dc, TRANSPARENT);
            Ok(())
        }
    }
    pub fn end_page(&self) -> Result<()> {
        if unsafe { EndPage(self.dc) } <= 0 {
            Err("写入 PDF 页面失败".into())
        } else {
            Ok(())
        }
    }
    pub fn finish(mut self, path: &Path) -> Result<()> {
        if unsafe { EndDoc(self.dc) } <= 0 {
            return Err("提交 PDF 输出失败".into());
        }
        self.active = false;
        drop(self);
        // EndDoc may return before the local spooler has finished writing. An
        // exclusive open plus the trailer guard prevents publishing partial data.
        let now = Instant::now();
        loop {
            if let Ok(mut f) = fs::OpenOptions::new().read(true).share_mode(0).open(path) {
                let mut header = [0; 5];
                let mut tail = [0; 32];
                if f.read_exact(&mut header).is_ok()
                    && &header == b"%PDF-"
                    && f.seek(SeekFrom::End(-32)).is_ok()
                    && f.read_exact(&mut tail).is_ok()
                    && tail.windows(5).any(|s| s == b"%%EOF")
                {
                    return Ok(());
                }
            }
            if now.elapsed() > Duration::from_secs(90) {
                return Err("PDF 输出未完成，请检查 Microsoft Print to PDF 队列。".into());
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    fn select(&mut self, f: Font) -> Result<()> {
        unsafe {
            let font = *self.fonts.entry(f).or_insert_with(|| {
                CreateFontW(
                    -f.size,
                    0,
                    0,
                    0,
                    if f.bold { 700 } else { 400 },
                    f.italic as u32,
                    f.link as u32,
                    f.strike as u32,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    DEFAULT_QUALITY,
                    0,
                    &HSTRING::from(f.family),
                )
            });
            if font.is_invalid() || SelectObject(self.dc, font.into()).is_invalid() {
                return Err(format!("PDF 字体不可用：{}", f.family));
            }
            Ok(())
        }
    }
    pub fn fit(&mut self, f: Font, text: &[u16], width: i32) -> Result<usize> {
        self.select(f)?;
        let mut n = 0;
        let mut size = SIZE::default();
        if !unsafe {
            GetTextExtentExPointW(
                self.dc,
                PCWSTR(text.as_ptr()),
                text.len().min(2048) as i32,
                width.max(1),
                Some(&mut n),
                None,
                &mut size,
            )
        }
        .as_bool()
        {
            return Err("PDF 字宽测量失败".into());
        }
        Ok(n.max(0) as usize)
    }
    pub fn width(&mut self, f: Font, text: &[u16]) -> Result<i32> {
        self.select(f)?;
        let mut s = SIZE::default();
        if !unsafe { GetTextExtentPoint32W(self.dc, text, &mut s) }.as_bool() {
            return Err("PDF 文本测量失败".into());
        }
        Ok(s.cx)
    }
    pub fn text(&mut self, f: Font, x: i32, y: i32, color: u32, text: &[u16]) -> Result<()> {
        self.select(f)?;
        unsafe {
            SetTextColor(self.dc, colorref(color));
            if !TextOutW(self.dc, x, y, text).as_bool() {
                return Err("PDF 文字绘制失败".into());
            }
        }
        Ok(())
    }
    pub fn fill(&self, x: i32, y: i32, w: i32, h: i32, color: u32) -> Result<()> {
        unsafe {
            let rect = RECT {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            };
            let brush = CreateSolidBrush(colorref(color));
            let ok = FillRect(self.dc, &rect, brush);
            let _ = DeleteObject(brush.into());
            if ok == 0 {
                return Err("PDF 背景绘制失败".into());
            }
            Ok(())
        }
    }
    pub fn image(&self, p: &Picture, x: i32, y: i32, w: i32, h: i32) -> Result<()> {
        unsafe {
            let pixels = decode(p).map_err(|e| format!("PDF 图片解码失败：{e}"))?;
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: p.width as i32,
                    biHeight: -(p.height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            SetStretchBltMode(self.dc, HALFTONE);
            let _ = SetBrushOrgEx(self.dc, 0, 0, None);
            let result = StretchDIBits(
                self.dc,
                x,
                y,
                w,
                h,
                0,
                0,
                p.width as i32,
                p.height as i32,
                Some(pixels.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            if result == 0 || result == -1 {
                return Err("PDF 图片写入失败".into());
            }
            Ok(())
        }
    }
}
unsafe fn decode(p: &Picture) -> windows::core::Result<Vec<u8>> {
    let wic: IWICImagingFactory =
        CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
    let stream = wic.CreateStream()?;
    stream.InitializeFromMemory(&p.png)?;
    let decoder =
        wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
    let frame = decoder.GetFrame(0)?;
    let bitmap = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &frame)?;
    let mut data = vec![0; p.width as usize * p.height as usize * 4];
    bitmap.CopyPixels(std::ptr::null(), p.width * 4, &mut data)?;
    for rgba in data.chunks_exact_mut(4) {
        let a = rgba[3] as u32;
        if a < 255 {
            for c in &mut rgba[..3] {
                *c = ((*c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
            }
            rgba[3] = 255;
        }
    }
    Ok(data)
}
