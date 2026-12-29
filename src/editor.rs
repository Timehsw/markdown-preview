//! A tab holds its original UTF-8 snapshot until first edit. Once created, the
//! native control owns the text, selection, viewport and undo history.
use std::borrow::Cow;
use windows::core::{w, PCWSTR};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Gdi::*,
    UI::{Controls::*, WindowsAndMessaging::*},
};

pub struct Editor {
    pub hwnd: HWND,
    font: HFONT,
    line_height: f32,
}

pub enum Source {
    Snapshot(String),
    Editing(Editor),
}

impl Source {
    pub fn editor(&self) -> Option<&Editor> {
        match self {
            Self::Snapshot(_) => None,
            Self::Editing(ed) => Some(ed),
        }
    }

    pub fn mount(&mut self, parent: HWND, dpi: u32) -> Result<&Editor, String> {
        if let Self::Snapshot(text) = self {
            // Don't discard the only copy until the control has accepted all text.
            let ed = Editor::new(parent, text, dpi)?;
            *self = Self::Editing(ed);
        }
        Ok(self.editor().unwrap())
    }

    pub fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Snapshot(text) => Cow::Borrowed(text),
            Self::Editing(ed) => Cow::Owned(ed.text()),
        }
    }
}

// EDIT counts UTF-16 code units including CRLF, not UTF-8 bytes or Unicode scalars.
fn native_text(s: &str) -> Vec<u16> {
    let mut result = Vec::with_capacity(s.len() + 1);
    let mut units = s.encode_utf16().peekable();
    while let Some(unit) = units.next() {
        match unit {
            13 if units.peek() == Some(&10) => continue,
            13 | 10 => result.extend([13, 10]),
            0 => result.push(0xfffd),
            _ => result.push(unit),
        }
    }
    result.push(0);
    result
}

impl Editor {
    pub fn new(parent: HWND, text: &str, dpi: u32) -> Result<Self, String> {
        if text.contains('\0') {
            return Err("文件含有 NUL 字符，无法作为文本安全编辑".into());
        }
        let style = WS_CHILD
            | WS_VSCROLL
            | WS_HSCROLL
            | WINDOW_STYLE(
                (ES_MULTILINE | ES_AUTOVSCROLL | ES_AUTOHSCROLL | ES_WANTRETURN | ES_NOHIDESEL)
                    as u32,
            );
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                w!(""),
                style,
                0,
                0,
                320,
                240,
                Some(parent),
                None,
                None,
                None,
            )
        }
        .map_err(|e| format!("无法创建编辑区：{e}"))?;
        let mut editor = Self {
            hwnd,
            font: HFONT::default(),
            line_height: 18.0,
        };
        editor.msg(EM_SETLIMITTEXT, 0x7fff_fffe, 0);
        editor.dpi(dpi);
        let initial = native_text(text);
        unsafe { SetWindowTextW(hwnd, PCWSTR(initial.as_ptr())) }
            .map_err(|e| format!("载入编辑区失败：{e}"))?;
        if unsafe { GetWindowTextLengthW(hwnd) } as usize != initial.len() - 1 {
            return Err("编辑区未能完整载入文件".into());
        }
        Ok(editor)
    }

    fn msg(&self, id: u32, w: usize, l: isize) -> isize {
        unsafe { SendMessageW(self.hwnd, id, Some(WPARAM(w)), Some(LPARAM(l))).0 }
    }

    pub fn dpi(&mut self, dpi: u32) {
        let scale = dpi as f32 / 96.0;
        unsafe {
            let font = CreateFontW(
                -(15.0 * scale).round() as i32,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                (FIXED_PITCH.0 | FF_MODERN.0) as u32,
                w!("Consolas"),
            );
            if font.is_invalid() {
                return;
            }
            self.msg(WM_SETFONT, font.0 as usize, 1);
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
            self.font = font;
            let dc = GetDC(Some(self.hwnd));
            if !dc.is_invalid() {
                let old = SelectObject(dc, font.into());
                let mut tm = TEXTMETRICW::default();
                if GetTextMetricsW(dc, &mut tm).as_bool() {
                    self.line_height = tm.tmHeight as f32;
                }
                SelectObject(dc, old);
                ReleaseDC(Some(self.hwnd), dc);
            }
        }
        let margin = (8.0 * scale).round() as isize;
        self.msg(EM_SETMARGINS, 3, margin | (margin << 16));
        let tab = 16i32; // Four average characters, in dialog units.
        self.msg(EM_SETTABSTOPS, 1, &tab as *const _ as isize);
    }

    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    fn units(&self) -> Vec<u16> {
        unsafe {
            let mut s = vec![0; GetWindowTextLengthW(self.hwnd) as usize + 1];
            let len = GetWindowTextW(self.hwnd, &mut s);
            s.truncate(len as usize);
            s
        }
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(&self.units()).replace("\r\n", "\n")
    }

    fn selection(&self) -> (usize, usize) {
        // EM_GETSEL's packed return value overflows past the first 65535 characters.
        let (mut a, mut b) = (0u32, 0u32);
        self.msg(
            EM_GETSEL,
            &mut a as *mut _ as usize,
            &mut b as *mut _ as isize,
        );
        (a as usize, b as usize)
    }

    pub fn replace(&self, text: &str) {
        let replacement = native_text(text);
        self.msg(EM_REPLACESEL, 1, replacement.as_ptr() as isize);
        self.msg(EM_SCROLLCARET, 0, 0);
    }

    pub fn cursor(&self) -> (usize, usize) {
        let (_, end) = self.selection();
        let line = self.msg(EM_LINEFROMCHAR, end, 0).max(0) as usize;
        let start = self.msg(EM_LINEINDEX, line, 0).max(0) as usize;
        (line + 1, end.saturating_sub(start) + 1)
    }

    pub fn first(&self) -> usize {
        self.msg(EM_GETFIRSTVISIBLELINE, 0, 0).max(0) as usize + 1
    }

    pub fn scroll(&self, line: usize) {
        let delta = line.clamp(1, i32::MAX as usize) as isize - self.first() as isize;
        if delta != 0 {
            self.msg(EM_LINESCROLL, 0, delta);
        }
    }

    /// Called for Tab/Shift+Tab and Ctrl+letter keydown, before TranslateMessage.
    pub fn shortcut(&self, key: usize, shift: bool) -> bool {
        match key {
            0x41 => {
                self.msg(EM_SETSEL, 0, -1);
            }
            0x42 | 0x49 => {
                let (a, b) = self.selection();
                let marker = if key == 0x42 { "**" } else { "*" };
                let selected = String::from_utf16_lossy(&self.units()[a..b]);
                self.replace(&format!("{marker}{selected}{marker}"));
                self.msg(EM_SETSEL, a + marker.len(), (b + marker.len()) as isize);
            }
            9 => self.indent(shift),
            _ => return false,
        }
        true
    }

    fn indent(&self, outdent: bool) {
        let (a, b) = self.selection();
        if !outdent && a == b {
            return self.replace("    ");
        }
        let first = self.msg(EM_LINEFROMCHAR, a, 0) as usize;
        let last = self.msg(EM_LINEFROMCHAR, b.saturating_sub(1).max(a), 0) as usize;
        let start = self.msg(EM_LINEINDEX, first, 0) as usize;
        let final_line = self.msg(EM_LINEINDEX, last, 0) as usize;
        let end = final_line + self.msg(EM_LINELENGTH, final_line, 0) as usize;
        let original = String::from_utf16_lossy(&self.units()[start..end]);
        let changed = original
            .split("\r\n")
            .map(|s| {
                if outdent {
                    let count = s.bytes().take(4).take_while(|&c| c == b' ').count();
                    s.strip_prefix('\t').unwrap_or(&s[count..]).to_owned()
                } else {
                    format!("    {s}")
                }
            })
            .collect::<Vec<_>>()
            .join("\r\n");
        if changed == original {
            return;
        }
        let new_end = start + changed.encode_utf16().count();
        self.msg(EM_SETSEL, start, end as isize);
        self.replace(&changed);
        if a == b {
            let caret = a.saturating_sub(end - new_end).max(start);
            self.msg(EM_SETSEL, caret, caret as isize);
        } else {
            self.msg(EM_SETSEL, start, new_end as isize);
        }
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
            if !self.font.is_invalid() {
                let _ = DeleteObject(self.font.into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_tabs_keep_unicode_scroll_and_undo_separate() {
        unsafe {
            let parent = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                600,
                400,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let text = "中文😀\n".repeat(15_000);
            let mut one = Editor::new(parent, &text, 96).unwrap();
            let two = Editor::new(parent, "甲\r\n乙", 96).unwrap();
            assert_eq!(one.text(), text);
            one.msg(EM_SETSEL, 84000, 84004);
            one.shortcut(0x42, false);
            assert_eq!(one.text().lines().nth(14000), Some("**中文😀**"));
            assert_eq!(one.cursor(), (14001, 7));
            two.shortcut(0x41, false);
            two.shortcut(9, false);
            assert_eq!(two.text(), "    甲\n    乙");
            two.shortcut(9, true);
            assert_eq!(two.text(), "甲\n乙");
            one.msg(WM_UNDO, 0, 0);
            assert_eq!(one.text(), text);
            one.scroll(50);
            assert_eq!(one.first(), 50);
            let h = one.line_height();
            one.dpi(144);
            assert!(one.line_height() > h);
            drop((one, two));
            DestroyWindow(parent).unwrap();
        }
    }
}
