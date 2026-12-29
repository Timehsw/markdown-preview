//! Export-only graphics. No UI window, screen capture, or persistent image cache.
//! All callers get an opaque white RGBA8 PNG, including for indexed input PNGs.
use super::*;
use windows::Win32::{
    Foundation::RECT,
    Graphics::{
        Direct2D::D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
        Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, SelectObject,
            BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
        },
        Imaging::{
            GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, WICBitmapInterpolationModeFant,
        },
    },
};

/// Reused on the export thread, which must initialize COM before creating this object.
pub struct ImageRenderer(NativeRenderer);
type Png = (Vec<u8>, u32, u32);

// 2400×3200 is approximately a full A4 page at 280 dpi. Limit both area and
// dimension so even very wide diagrams are scaled whole rather than clipped.
const MAX_PIXELS: f32 = 7_680_000.;
const MAX_SIDE: f32 = 4096.;
fn scale_for(w: f32, h: f32, desired: f32) -> f32 {
    desired
        .min(MAX_SIDE / w.max(h))
        .min((MAX_PIXELS / (w * h)).sqrt())
}

impl ImageRenderer {
    pub fn new() -> Result<Self, String> {
        NativeRenderer::new(HWND::default(), 0).map(Self)
    }

    pub fn diagram(&self, code: &str) -> Result<Png, String> {
        let scene = layout_mermaid(code);
        if scene.fallback_source.is_some() {
            return Err("暂不支持该 Mermaid 图表类型".into());
        }
        let (left, top, width, height) = bounds(&scene);
        let s = scale_for(width, height, 3.);
        if !s.is_finite() || s <= 0. {
            return Err("图表尺寸无效".into());
        }
        let (w, h) = ((width * s).ceil() as u32, (height * s).ceil() as u32);
        let mut canvas = Canvas::new(w, h)?;
        {
            let (rt, brush) = self.0.new_surface(96.)?;
            unsafe {
                rt.BindDC(
                    canvas.dc,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: w as i32,
                        bottom: h as i32,
                    },
                )
                .map_err(|e| e.to_string())?;
                rt.BeginDraw();
                rt.Clear(Some(&rgb(0xffffff)));
                // Avoid LCD subpixel fringes on printed text.
                rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
                rt.SetTransform(&(Matrix3x2::translation(-left, -top) * Matrix3x2::scale(s, s)));
                self.0
                    .draw_mermaid_scene_primitives(&rt, &brush, &Palette::github(), &scene);
                rt.EndDraw(None, None)
                    .map_err(|e| format!("图表渲染失败：{e}"))?;
            }
        }
        let pixels = canvas.pixels()?;
        for px in pixels.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        Ok((encode_rgba_to_png(w, h, pixels)?, w, h))
    }

    pub fn image(&self, path: Option<&Path>, url: &str) -> Result<Png, String> {
        let bytes = if let Some(p) = path {
            use std::io::Read;
            const LIMIT: u64 = 48 * 1024 * 1024;
            let file = std::fs::File::open(p).map_err(|e| format!("无法读取图片：{e}"))?;
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() || meta.len() > LIMIT {
                return Err("无效的本地图片或文件超过 48 MiB".into());
            }
            let mut data = Vec::with_capacity(meta.len() as usize);
            file.take(LIMIT + 1)
                .read_to_end(&mut data)
                .map_err(|e| e.to_string())?;
            if data.len() as u64 > LIMIT {
                return Err("图片超过 48 MiB".into());
            }
            data
        } else if url.starts_with("http://") || url.starts_with("https://") {
            // Reuse preview's 15 s global timeout and 12 MiB hard read limit.
            let data = fetch_remote_bytes(url).map_err(|_| "网络图片下载失败")?;
            if data.len() >= 12 * 1024 * 1024 {
                return Err("网络图片需小于 12 MiB".into());
            }
            data
        } else {
            return Err("无法定位图片".into());
        };
        self.decode(&bytes)
    }

    fn decode(&self, bytes: &[u8]) -> Result<Png, String> {
        let wic = self
            .0
            .imaging_factory()
            .ok_or("无法初始化 Windows 图像解码器")?;
        if bytes.is_empty() {
            return Err("图片文件为空".into());
        }
        let (mut rgba, w, h) = unsafe {
            // Stream / decoder / frame lifetimes are strictly inside the bytes borrow.
            let stream = wic.CreateStream().map_err(|e| e.to_string())?;
            stream
                .InitializeFromMemory(bytes)
                .map_err(|e| e.to_string())?;
            let decoder = wic
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .map_err(|e| format!("无法解码图片：{e}"))?;
            let frame = decoder.GetFrame(0).map_err(|e| e.to_string())?;
            let (mut orig_w, mut orig_h) = (0, 0);
            frame
                .GetSize(&mut orig_w, &mut orig_h)
                .map_err(|e| e.to_string())?;
            if orig_w == 0
                || orig_h == 0
                || orig_w.max(orig_h) > 65535
                || u64::from(orig_w) * u64::from(orig_h) > 64_000_000
            {
                return Err("图片尺寸无效或超过 6400 万像素".into());
            }
            let s = scale_for(orig_w as f32, orig_h as f32, 1.);
            let w = (orig_w as f32 * s).round().max(1.) as u32;
            let h = (orig_h as f32 * s).round().max(1.) as u32;
            let source: IWICBitmapSource = if s < 1. {
                let scaler = wic.CreateBitmapScaler().map_err(|e| e.to_string())?;
                scaler
                    .Initialize(&frame, w, h, WICBitmapInterpolationModeFant)
                    .map_err(|e| e.to_string())?;
                scaler.into()
            } else {
                frame.into()
            };
            let conv = wic.CreateFormatConverter().map_err(|e| e.to_string())?;
            conv.Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.,
                WICBitmapPaletteTypeMedianCut,
            )
            .map_err(|e| e.to_string())?;
            let mut data = vec![0u8; (4 * w * h) as usize];
            conv.CopyPixels(std::ptr::null(), w * 4, &mut data)
                .map_err(|e| e.to_string())?;
            (data, w, h)
        };
        drop(wic);
        // WIC returns premultiplied BGRA. Composite white in place, without
        // allocating a second full-size buffer or leaving a black alpha matte.
        for px in rgba.chunks_exact_mut(4) {
            let white = 255 - px[3];
            px.swap(0, 2);
            for c in &mut px[..3] {
                *c = c.saturating_add(white);
            }
            px[3] = 255;
        }
        Ok((encode_rgba_to_png(w, h, &rgba)?, w, h))
    }
}

// Layout bounds can omit loop-back routes or long edge labels. Include the
// control points as well: a Bézier curve stays within their convex hull.
fn bounds(scene: &DiagramScene) -> (f32, f32, f32, f32) {
    let (mut l, mut t, mut r, mut b) = (0f32, 0f32, scene.width, scene.height);
    let mut include = |x: f32, y: f32| {
        l = l.min(x);
        t = t.min(y);
        r = r.max(x);
        b = b.max(y);
    };
    for rect in scene
        .nodes
        .iter()
        .map(|n| n.rect)
        .chain(scene.subgraphs.iter().map(|g| g.rect))
    {
        include(rect.x, rect.y);
        include(rect.x + rect.w, rect.y + rect.h);
    }
    for edge in &scene.edges {
        for &(x, y) in &edge.points {
            include(x, y);
        }
        if let Some((x, y, w, h, _)) = edge.label {
            include(x - w * 0.5, y - h * 0.5);
            include(x + w * 0.5, y + h * 0.5);
        }
    }
    for &(x, y1, y2) in &scene.lifelines {
        include(x, y1);
        include(x, y2);
    }
    (l - 8., t - 8., r - l + 16., b - t + 16.)
}

struct Canvas {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    ptr: *mut u8,
    len: usize,
}
impl Canvas {
    fn new(w: u32, h: u32) -> Result<Self, String> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut canvas = Self {
                dc: CreateCompatibleDC(None),
                bmp: HBITMAP::default(),
                old: HGDIOBJ::default(),
                ptr: std::ptr::null_mut(),
                len: (w * h * 4) as usize,
            };
            if canvas.dc.is_invalid() {
                return Err("无法创建图表设备上下文".into());
            }
            let mut ptr = std::ptr::null_mut();
            canvas.bmp =
                CreateDIBSection(Some(canvas.dc), &info, DIB_RGB_COLORS, &mut ptr, None, 0)
                    .map_err(|e| e.to_string())?;
            canvas.ptr = ptr.cast();
            canvas.old = SelectObject(canvas.dc, canvas.bmp.into());
            if ptr.is_null() || canvas.old.is_invalid() {
                return Err("无法创建图表位图".into());
            }
            Ok(canvas)
        }
    }
    fn pixels(&mut self) -> Result<&mut [u8], String> {
        unsafe {
            if !GdiFlush().as_bool() {
                return Err("图表位图同步失败".into());
            }
            Ok(std::slice::from_raw_parts_mut(self.ptr, self.len))
        }
    }
}
impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_invalid() {
                SelectObject(self.dc, self.old);
            }
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp.into());
            }
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    fn pixels(png: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut raw = vec![];
        flate2::read::ZlibDecoder::new(&png[41..])
            .read_to_end(&mut raw)
            .unwrap();
        raw
    }
    #[test]
    fn graphics_are_opaque_and_reusable() {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        }
        {
            let renderer = ImageRenderer::new().unwrap();
            let png =
                encode_rgba_to_png(3, 1, &[0, 0, 0, 0, 255, 0, 0, 128, 0, 0, 255, 255]).unwrap();
            let (out, w, h) = renderer.decode(&png).unwrap();
            assert_eq!((w, h), (3, 1));
            assert_eq!(
                pixels(&out),
                [0, 255, 255, 255, 255, 255, 127, 127, 255, 0, 0, 255, 255]
            );
            let wide = encode_rgba_to_png(8192, 4, &vec![255; 8192 * 4 * 4]).unwrap();
            let (_, w, h) = renderer.decode(&wide).unwrap();
            assert_eq!((w, h), (4096, 2));
            let (out, w, h) = renderer
                .diagram("flowchart LR\n甲[项目立项] --> 乙{审核}\n乙 --> 甲")
                .unwrap();
            let raw = pixels(&out);
            assert!(w > 400 && h > 100);
            let stride = 4 * w as usize + 1;
            assert_eq!(raw.len(), stride * h as usize);
            assert!(raw
                .chunks_exact(stride)
                .all(|row| { row[1..5] == [255; 4] && row[stride - 4..] == [255; 4] }));
            assert!(raw
                .chunks_exact(stride)
                .all(|row| row[1..].chunks_exact(4).all(|p| p[3] == 255)));
            assert!(raw
                .chunks_exact(stride)
                .any(|row| row[1..].chunks_exact(4).any(|p| p[0] < 100 && p[2] > 180)));
            assert!(renderer.diagram("pie\n\"甲\": 100").is_err());
            assert!(renderer.decode(&[0, 1, 2]).is_err());
        }
        unsafe {
            CoUninitialize();
        }
    }
}
