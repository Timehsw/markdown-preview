//! Keep the Windows resize frame, system menu and caption dragging. Only the
//! title strip is client-drawn, so the file tools share one row with the caption.
use super::*;

pub unsafe fn frame(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_NCCALCSIZE if wp.0 != 0 => {
            let params = lp.0 as *mut NCCALCSIZE_PARAMS;
            let original = (*params).rgrc[0];
            DefWindowProcW(hwnd, msg, wp, lp);
            let client = &mut (*params).rgrc[0];
            let inset = if IsZoomed(hwnd).as_bool() {
                client.left - original.left
            } else {
                0
            };
            client.top = original.top + inset;
            Some(LRESULT(0))
        }
        WM_NCHITTEST => {
            let mut pos = POINT {
                x: lp.0 as i16 as i32,
                y: (lp.0 >> 16) as i16 as i32,
            };
            let _ = ScreenToClient(hwnd, &mut pos);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            if !PtInRect(&rc, pos).as_bool() {
                return None;
            }
            let scale = GetDpiForWindow(hwnd).max(1) as f32 / 96.;
            let (x, y) = (pos.x as f32 / scale, pos.y as f32 / scale);
            let width = rc.right as f32 / scale;
            let hit = if y < 4. && !IsZoomed(hwnd).as_bool() {
                if x < 8. {
                    HTTOPLEFT
                } else if x > width - 8. {
                    HTTOPRIGHT
                } else {
                    HTTOP
                }
            } else if y < TOP_CHROME_H {
                APP.with(|c| {
                    let Ok(state) = c.try_borrow() else {
                        return HTCLIENT;
                    };
                    let Some(app) = state.as_ref() else {
                        return HTCLIENT;
                    };
                    if app.light.is_some() || app.drag.is_some() || app.update.is_some() {
                        return HTCLIENT;
                    }
                    match app.renderer.hit_test(x, y) {
                        Some(UiHit::Maximize) => HTMAXBUTTON,
                        Some(_) => HTCLIENT,
                        None if x < 40. && y < TOOLBAR_H => HTSYSMENU,
                        None if y >= TOOLBAR_H && app.renderer.max_tab_scroll > 0. => HTCLIENT,
                        None => HTCAPTION,
                    }
                })
            } else {
                HTCLIENT
            };
            Some(LRESULT(hit as isize))
        }
        WM_NCMOUSEMOVE if wp.0 == HTMAXBUTTON as usize => {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                dwFlags: TME_LEAVE | TME_NONCLIENT,
                hwndTrack: hwnd,
                ..Default::default()
            };
            let _ = TrackMouseEvent(&mut t);
            APP.with(|c| {
                if let Ok(mut state) = c.try_borrow_mut() {
                    if let Some(app) = state.as_mut() {
                        let x = app.width as f32 / app.scale() - 1.5 * CAPTION_W;
                        if app.hover != Some((x, 20.)) {
                            app.hover = Some((x, 20.));
                            app.redraw();
                        }
                    }
                }
            });
            None
        }
        WM_NCLBUTTONDOWN if wp.0 == HTMAXBUTTON as usize => {
            let cmd = if IsZoomed(hwnd).as_bool() {
                SC_RESTORE
            } else {
                SC_MAXIMIZE
            };
            let _ = PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
            Some(LRESULT(0))
        }
        _ => None,
    }
}
