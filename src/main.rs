#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use flate2::read::GzDecoder;
use marklite::config::{webview_data_dir, AppConfig};
use marklite::installer;
use marklite::markdown::render_markdown;
use marklite::updater::{self, CURRENT_VERSION};
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, WindowBuilder};
use wry::http::{header, Request, Response, StatusCode};
use wry::{DragDropEvent, WebContext, WebViewBuilder};

const INDEX_HTML: &str = include_str!("ui/index.html");
const STYLES_CSS: &str = include_str!("ui/styles.css");
const APP_JS: &str = include_str!("ui/app.js");
const WELCOME_MD: &str = include_str!("../assets/welcome.md");
const MERMAID_JS_GZ: &[u8] = include_bytes!("../assets/mermaid.min.js.gz");
const ICON_32_RGBA: &[u8] = include_bytes!("../assets/icon_32.rgba");

static MERMAID_CACHE: OnceLock<Vec<u8>> = OnceLock::new();

fn mermaid_js_bytes() -> &'static [u8] {
    MERMAID_CACHE
        .get_or_init(|| {
            let mut decoder = GzDecoder::new(MERMAID_JS_GZ);
            let mut out = Vec::with_capacity(3_400_000);
            decoder.read_to_end(&mut out).unwrap_or_default();
            out
        })
        .as_slice()
}

#[derive(Debug, Clone)]
enum UserEvent {
    Ipc(String),
    OpenPath(PathBuf),
    InsertMarkdown(String),
    UpdateCheckFinished {
        manual: bool,
        result: Result<updater::UpdateInfo, String>,
    },
    UpdateProgress(u8),
    UpdateInstallFinished(Result<(), String>),
}

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum IpcCommand {
    Ready,
    Render {
        id: u64,
        markdown: String,
    },
    NewFile {
        dirty: bool,
    },
    OpenFile {
        dirty: bool,
    },
    OpenRecent {
        path: String,
        dirty: bool,
    },
    SaveFile {
        content: String,
    },
    SaveAs {
        content: String,
    },
    SavePastedImage {
        ext: String,
        base64: String,
    },
    SetConfig {
        theme: Option<String>,
        view_mode: Option<String>,
        toc_visible: Option<bool>,
    },
    SetDirty {
        dirty: bool,
    },
    CheckUpdate {
        manual: bool,
    },
    InstallUpdate {
        download_url: String,
        latest_version: String,
    },
    OpenExternal {
        url: String,
    },
    SmokeRendered {
        toc_count: usize,
        html_len: usize,
    },
    RestartApp,
}

#[derive(Debug, Serialize)]
struct InitPayload {
    version: &'static str,
    theme: String,
    view_mode: String,
    toc_visible: bool,
    recent_files: Vec<String>,
    file_path: Option<String>,
    file_name: String,
    content: String,
    smoke_test: bool,
}

struct AppState {
    config: AppConfig,
    current_path: Option<PathBuf>,
    dirty: bool,
    base_dir: Arc<Mutex<Option<PathBuf>>>,
}

impl AppState {
    fn set_current_path(&mut self, path: Option<PathBuf>) {
        self.current_path = path.clone();
        let dir = path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        if let Ok(mut guard) = self.base_dir.lock() {
            *guard = dir;
        }
        if let Some(p) = path {
            self.config.add_recent_file(&p.to_string_lossy());
            self.config.save();
        }
    }

    fn display_name(&self) -> String {
        self.current_path
            .as_ref()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_else(|| "欢迎使用 MarkLite.md".to_string())
    }

    fn window_title(&self) -> String {
        let mark = if self.dirty { "● " } else { "" };
        format!("{mark}{} - MarkLite", self.display_name())
    }
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let mut iter = pair.splitn(2, '=');
        let k = iter.next().unwrap_or("");
        let v = iter.next().unwrap_or("");
        let dk = percent_decode_str(&k.replace('+', " "))
            .decode_utf8_lossy()
            .to_string();
        let dv = percent_decode_str(&v.replace('+', " "))
            .decode_utf8_lossy()
            .to_string();
        map.insert(dk, dv);
    }
    map
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("avif") => "image/avif",
        Some("tif") | Some("tiff") => "image/tiff",
        _ => "application/octet-stream",
    }
}

fn resolve_local_file_path(raw: &str, base_dir: Option<&Path>) -> PathBuf {
    let candidate = Path::new(raw);
    if candidate.is_absolute() {
        return candidate.to_path_buf();
    }
    // Handle Windows drive letter paths written with leading slash like /D:/a.png
    if raw.len() >= 3
        && raw.starts_with('/')
        && raw.as_bytes()[1].is_ascii_alphabetic()
        && raw.as_bytes()[2] == b':'
    {
        return PathBuf::from(&raw[1..]);
    }
    let normalized = raw.replace('\\', "/");
    if let Some(dir) = base_dir {
        let joined = dir.join(&normalized);
        if joined.exists() {
            return joined;
        }
        return dir.join(raw);
    }
    if let Ok(cwd) = std::env::current_dir() {
        return cwd.join(&normalized);
    }
    PathBuf::from(raw)
}

fn handle_custom_protocol(
    req: Request<Vec<u8>>,
    base_dir_lock: &Arc<Mutex<Option<PathBuf>>>,
) -> Response<Cow<'static, [u8]>> {
    let uri = req.uri();
    let path = uri.path();

    match path {
        "/" | "/index.html" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Cow::Borrowed(INDEX_HTML.as_bytes()))
            .unwrap(),
        "/styles.css" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/css; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Cow::Borrowed(STYLES_CSS.as_bytes()))
            .unwrap(),
        "/app.js" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/javascript; charset=utf-8")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Cow::Borrowed(APP_JS.as_bytes()))
            .unwrap(),
        "/mermaid.min.js" => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/javascript; charset=utf-8")
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .body(Cow::Borrowed(mermaid_js_bytes()))
            .unwrap(),
        "/local-file" => {
            let query = uri.query().unwrap_or("");
            let params = parse_query_params(query);
            let raw_path = match params.get("path") {
                Some(p) if !p.trim().is_empty() => p.trim(),
                _ => {
                    return Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                        .body(Cow::Borrowed(b"missing path" as &[u8]))
                        .unwrap();
                }
            };
            let base = base_dir_lock.lock().ok().and_then(|g| g.clone());
            let resolved = resolve_local_file_path(raw_path, base.as_deref());
            match fs::read(&resolved) {
                Ok(bytes) => Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, mime_for_path(&resolved))
                    .header(header::CACHE_CONTROL, "no-cache")
                    .body(Cow::Owned(bytes))
                    .unwrap(),
                Err(_) => Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                    .body(Cow::Owned(
                        format!("file not found: {}", resolved.display()).into_bytes(),
                    ))
                    .unwrap(),
            }
        }
        _ => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"not found" as &[u8]))
            .unwrap(),
    }
}

fn eval_emit(webview: &wry::WebView, event: &str, payload: &impl Serialize) {
    if let Ok(json) = serde_json::to_string(payload) {
        let js = format!("window.__marklite && window.__marklite.emit({event:?}, {json});");
        let _ = webview.evaluate_script(&js);
    }
}

fn confirm_discard_if_dirty(dirty: bool) -> bool {
    if !dirty {
        return true;
    }
    let res = rfd::MessageDialog::new()
        .set_title("未保存的修改")
        .set_description("当前文档有尚未保存的更改，确定要放弃这些更改并继续吗？")
        .set_buttons(rfd::MessageButtons::YesNo)
        .show();
    res == rfd::MessageDialogResult::Yes
}

fn is_markdown_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("md" | "markdown" | "mdown" | "mkd" | "txt")
    )
}

fn is_image_file(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif")
    )
}

fn relative_or_absolute(target: &Path, base_dir: Option<&Path>) -> String {
    if let Some(base) = base_dir {
        if let Ok(rel) = target.strip_prefix(base) {
            return rel.to_string_lossy().replace('\\', "/");
        }
    }
    target.to_string_lossy().replace('\\', "/")
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut val = 0u32;
    let mut bits = -8i32;
    for b in input.bytes() {
        let d = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return Err("无效的 Base64 字符".to_string()),
        };
        val = (val << 6) | d;
        bits += 6;
        if bits >= 0 {
            out.push(((val >> bits) & 0xFF) as u8);
            bits -= 8;
        }
    }
    Ok(out)
}

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x08000000;

fn is_internal_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("app://")
        || lower == "http://app.localhost"
        || lower.starts_with("http://app.localhost/")
        || lower == "https://app.localhost"
        || lower.starts_with("https://app.localhost/")
        || lower == "about:blank"
        || lower.starts_with("data:")
        || lower.starts_with("blob:")
}

fn is_allowed_internal_navigation(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    if lower == "about:blank" || lower.starts_with("data:") || lower.starts_with("blob:") {
        return true;
    }
    let path_part = if let Some(rest) = lower.strip_prefix("app://localhost") {
        rest
    } else if let Some(rest) = lower.strip_prefix("http://app.localhost") {
        rest
    } else if let Some(rest) = lower.strip_prefix("https://app.localhost") {
        rest
    } else {
        return false;
    };
    let clean_path = path_part
        .split('#')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("");
    clean_path.is_empty() || clean_path == "/" || clean_path == "/index.html"
}

fn open_external_url(url: &str) {
    if is_internal_url(url) {
        return;
    }
    let lower = url.trim().to_ascii_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        let mut cmd = Command::new("rundll32.exe");
        cmd.args(["url.dll,FileProtocolHandler", url.trim()]);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.spawn();
    }
}

fn parse_cli_paths(args: &[String]) -> (Option<PathBuf>, Option<PathBuf>) {
    let mut smoke_out: Option<PathBuf> = None;
    let mut initial_file: Option<PathBuf> = None;
    let mut idx = 1usize;
    while idx < args.len() {
        let a = &args[idx];
        if a == "--smoke-test" {
            if let Some(p) = args.get(idx + 1) {
                smoke_out = Some(PathBuf::from(p));
                idx += 2;
                continue;
            }
            idx += 1;
            continue;
        }
        if a == "--version-file" {
            idx += 2;
            continue;
        }
        if !a.starts_with('-') && initial_file.is_none() {
            let pb = PathBuf::from(a);
            if pb.exists() && pb.is_file() {
                initial_file = Some(fs::canonicalize(&pb).unwrap_or(pb));
            }
        }
        idx += 1;
    }
    (initial_file, smoke_out)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Handle --version
    if args.iter().any(|a| a == "--version" || a == "-V") {
        if let Some(pos) = args.iter().position(|a| a == "--version-file") {
            if let Some(path) = args.get(pos + 1) {
                let _ = fs::write(path, CURRENT_VERSION);
            }
        }
        println!("{CURRENT_VERSION}");
        return;
    }

    // Handle --uninstall
    if args.iter().any(|a| a == "--uninstall") {
        let silent = args.iter().any(|a| a == "--silent" || a == "-s" || a == "/S");
        let _ = installer::uninstall_app(silent);
        return;
    }

    // Clean up leftover binary from a previous self-update
    updater::cleanup_old_binary();

    let (initial_file, smoke_test_out) = parse_cli_paths(&args);

    let mut cfg = AppConfig::load();
    let base_dir_arc = Arc::new(Mutex::new(
        initial_file
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf)),
    ));

    let initial_content = if let Some(ref p) = initial_file {
        fs::read_to_string(p).unwrap_or_else(|e| format!("# 打开文件失败\n\n无法读取 `{}`：{e}\n", p.display()))
    } else {
        WELCOME_MD.to_string()
    };

    if let Some(ref p) = initial_file {
        cfg.add_recent_file(&p.to_string_lossy());
        cfg.save();
    }

    let mut state = AppState {
        config: cfg,
        current_path: initial_file,
        dirty: false,
        base_dir: Arc::clone(&base_dir_arc),
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_icon = Icon::from_rgba(ICON_32_RGBA.to_vec(), 32, 32).ok();
    let window = WindowBuilder::new()
        .with_title(state.window_title())
        .with_inner_size(LogicalSize::new(
            state.config.window_width as f64,
            state.config.window_height as f64,
        ))
        .with_min_inner_size(LogicalSize::new(720.0, 480.0))
        .with_window_icon(window_icon)
        .build(&event_loop)
        .expect("创建原生窗口失败");

    let data_dir = webview_data_dir();
    let _ = fs::create_dir_all(&data_dir);
    let mut web_context = WebContext::new(Some(data_dir));

    let ipc_proxy = proxy.clone();
    let drop_proxy = proxy.clone();
    let proto_base_dir = Arc::clone(&base_dir_arc);

    let webview = WebViewBuilder::new_with_web_context(&mut web_context)
        .with_custom_protocol("app".into(), move |_id, request| {
            handle_custom_protocol(request, &proto_base_dir)
        })
        .with_ipc_handler(move |request: Request<String>| {
            let _ = ipc_proxy.send_event(UserEvent::Ipc(request.body().clone()));
        })
        .with_drag_drop_handler(move |event| {
            if let DragDropEvent::Drop { paths, .. } = event {
                if let Some(first) = paths.first() {
                    if is_image_file(first) {
                        let name = first
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("图片");
                        let p = first.to_string_lossy().replace('\\', "/");
                        let snippet = format!("\n![{name}]({p})\n");
                        let _ = drop_proxy.send_event(UserEvent::InsertMarkdown(snippet));
                    } else if is_markdown_file(first) {
                        let _ = drop_proxy.send_event(UserEvent::OpenPath(first.clone()));
                    }
                }
            }
            false
        })
        .with_navigation_handler(|url| {
            if is_internal_url(&url) {
                return is_allowed_internal_navigation(&url);
            }
            let lower = url.trim().to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                open_external_url(&url);
            }
            false
        })
        .with_url("app://localhost/index.html")
        .build(&window)
        .expect("初始化 WebView2 失败（请确认系统已安装 Microsoft Edge WebView2 Runtime）");

    // Background silent update check 3 seconds after startup
    let bg_proxy = proxy.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(3));
        let res = updater::check_for_update();
        let _ = bg_proxy.send_event(UserEvent::UpdateCheckFinished {
            manual: false,
            result: res,
        });
    });

    let mut initial_content_opt = Some(initial_content);

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    if confirm_discard_if_dirty(state.dirty) {
                        let size = window.inner_size();
                        let scale = window.scale_factor();
                        let lw = (size.width as f64 / scale).round() as u32;
                        let lh = (size.height as f64 / scale).round() as u32;
                        if lw >= 640 && lh >= 480 {
                            state.config.window_width = lw;
                            state.config.window_height = lh;
                        }
                        state.config.save();
                        *control_flow = ControlFlow::Exit;
                    }
                }
                _ => {}
            },
            Event::UserEvent(user_event) => match user_event {
                UserEvent::OpenPath(path) => {
                    if !confirm_discard_if_dirty(state.dirty) {
                        return;
                    }
                    let canonical = fs::canonicalize(&path).unwrap_or(path);
                    match fs::read_to_string(&canonical) {
                        Ok(text) => {
                            state.set_current_path(Some(canonical.clone()));
                            state.dirty = false;
                            window.set_title(&state.window_title());
                            eval_emit(
                                &webview,
                                "file_loaded",
                                &serde_json::json!({
                                    "path": canonical.to_string_lossy(),
                                    "name": state.display_name(),
                                    "content": text,
                                    "recent_files": state.config.recent_files,
                                }),
                            );
                        }
                        Err(e) => {
                            eval_emit(
                                &webview,
                                "toast",
                                &serde_json::json!({ "kind": "error", "message": format!("打开文件失败：{e}") }),
                            );
                        }
                    }
                }
                UserEvent::InsertMarkdown(snippet) => {
                    eval_emit(
                        &webview,
                        "insert_text",
                        &serde_json::json!({ "text": snippet }),
                    );
                }
                UserEvent::UpdateCheckFinished { manual, result } => match result {
                    Ok(info) => {
                        eval_emit(
                            &webview,
                            "update_status",
                            &serde_json::json!({
                                "manual": manual,
                                "ok": true,
                                "info": info,
                            }),
                        );
                    }
                    Err(err) => {
                        if manual {
                            eval_emit(
                                &webview,
                                "update_status",
                                &serde_json::json!({
                                    "manual": manual,
                                    "ok": false,
                                    "error": err,
                                }),
                            );
                        }
                    }
                },
                UserEvent::UpdateProgress(pct) => {
                    eval_emit(
                        &webview,
                        "update_progress",
                        &serde_json::json!({ "percent": pct }),
                    );
                }
                UserEvent::UpdateInstallFinished(result) => match result {
                    Ok(()) => {
                        eval_emit(
                            &webview,
                            "update_done",
                            &serde_json::json!({ "ok": true }),
                        );
                    }
                    Err(err) => {
                        eval_emit(
                            &webview,
                            "update_done",
                            &serde_json::json!({ "ok": false, "error": err }),
                        );
                    }
                },
                UserEvent::Ipc(raw) => {
                    let cmd: IpcCommand = match serde_json::from_str(&raw) {
                        Ok(c) => c,
                        Err(_) => return,
                    };
                    match cmd {
                        IpcCommand::Ready => {
                            let content = initial_content_opt
                                .take()
                                .unwrap_or_else(|| WELCOME_MD.to_string());
                            let payload = InitPayload {
                                version: CURRENT_VERSION,
                                theme: state.config.theme.clone(),
                                view_mode: state.config.view_mode.clone(),
                                toc_visible: state.config.toc_visible,
                                recent_files: state.config.recent_files.clone(),
                                file_path: state
                                    .current_path
                                    .as_ref()
                                    .map(|p| p.to_string_lossy().to_string()),
                                file_name: state.display_name(),
                                content,
                                smoke_test: smoke_test_out.is_some(),
                            };
                            eval_emit(&webview, "init", &payload);
                        }
                        IpcCommand::Render { id, markdown } => {
                            let result = render_markdown(&markdown);
                            eval_emit(
                                &webview,
                                "rendered",
                                &serde_json::json!({
                                    "id": id,
                                    "html": result.html,
                                    "toc": result.toc,
                                    "has_mermaid": result.has_mermaid,
                                    "word_count": result.word_count,
                                    "line_count": result.line_count,
                                }),
                            );
                        }
                        IpcCommand::NewFile { dirty } => {
                            if !confirm_discard_if_dirty(dirty || state.dirty) {
                                return;
                            }
                            state.set_current_path(None);
                            state.dirty = false;
                            window.set_title("未命名.md - MarkLite");
                            eval_emit(
                                &webview,
                                "file_loaded",
                                &serde_json::json!({
                                    "path": serde_json::Value::Null,
                                    "name": "未命名.md",
                                    "content": "# 新文档\n\n开始写作...\n",
                                    "recent_files": state.config.recent_files,
                                }),
                            );
                        }
                        IpcCommand::OpenFile { dirty } => {
                            if !confirm_discard_if_dirty(dirty || state.dirty) {
                                return;
                            }
                            let mut dlg = rfd::FileDialog::new()
                                .set_title("打开 Markdown 文档")
                                .add_filter("Markdown 文件", &["md", "markdown", "mdown", "mkd", "txt"])
                                .add_filter("所有文件", &["*"]);
                            if let Some(ref cur) = state.current_path {
                                if let Some(parent) = cur.parent() {
                                    dlg = dlg.set_directory(parent);
                                }
                            }
                            if let Some(picked) = dlg.pick_file() {
                                let _ = proxy.send_event(UserEvent::OpenPath(picked));
                            }
                        }
                        IpcCommand::OpenRecent { path, dirty } => {
                            if !confirm_discard_if_dirty(dirty || state.dirty) {
                                return;
                            }
                            let pb = PathBuf::from(&path);
                            if pb.exists() {
                                let _ = proxy.send_event(UserEvent::OpenPath(pb));
                            } else {
                                state.config.recent_files.retain(|p| p != &path);
                                state.config.save();
                                eval_emit(
                                    &webview,
                                    "toast",
                                    &serde_json::json!({ "kind": "error", "message": "文件已不存在或已被移动" }),
                                );
                            }
                        }
                        IpcCommand::SaveFile { content } => {
                            let target = match state.current_path.clone() {
                                Some(p) => Some(p),
                                None => rfd::FileDialog::new()
                                    .set_title("保存 Markdown 文档")
                                    .set_file_name("untitled.md")
                                    .add_filter("Markdown 文件", &["md", "markdown"])
                                    .save_file(),
                            };
                            if let Some(path) = target {
                                match fs::write(&path, &content) {
                                    Ok(()) => {
                                        let canonical = fs::canonicalize(&path).unwrap_or(path);
                                        state.set_current_path(Some(canonical.clone()));
                                        state.dirty = false;
                                        window.set_title(&state.window_title());
                                        eval_emit(
                                            &webview,
                                            "file_saved",
                                            &serde_json::json!({
                                                "path": canonical.to_string_lossy(),
                                                "name": state.display_name(),
                                                "recent_files": state.config.recent_files,
                                            }),
                                        );
                                    }
                                    Err(e) => {
                                        eval_emit(
                                            &webview,
                                            "toast",
                                            &serde_json::json!({ "kind": "error", "message": format!("保存失败：{e}") }),
                                        );
                                    }
                                }
                            }
                        }
                        IpcCommand::SaveAs { content } => {
                            let mut dlg = rfd::FileDialog::new()
                                .set_title("另存为 Markdown 文档")
                                .add_filter("Markdown 文件", &["md", "markdown"])
                                .add_filter("所有文件", &["*"]);
                            if let Some(ref cur) = state.current_path {
                                if let Some(parent) = cur.parent() {
                                    dlg = dlg.set_directory(parent);
                                }
                                if let Some(name) = cur.file_name().and_then(|s| s.to_str()) {
                                    dlg = dlg.set_file_name(name);
                                }
                            } else {
                                dlg = dlg.set_file_name("untitled.md");
                            }
                            if let Some(path) = dlg.save_file() {
                                match fs::write(&path, &content) {
                                    Ok(()) => {
                                        let canonical = fs::canonicalize(&path).unwrap_or(path);
                                        state.set_current_path(Some(canonical.clone()));
                                        state.dirty = false;
                                        window.set_title(&state.window_title());
                                        eval_emit(
                                            &webview,
                                            "file_saved",
                                            &serde_json::json!({
                                                "path": canonical.to_string_lossy(),
                                                "name": state.display_name(),
                                                "recent_files": state.config.recent_files,
                                            }),
                                        );
                                    }
                                    Err(e) => {
                                        eval_emit(
                                            &webview,
                                            "toast",
                                            &serde_json::json!({ "kind": "error", "message": format!("另存失败：{e}") }),
                                        );
                                    }
                                }
                            }
                        }
                        IpcCommand::SavePastedImage { ext, base64 } => {
                            let safe_ext = match ext.to_ascii_lowercase().as_str() {
                                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" => ext.to_ascii_lowercase(),
                                _ => "png".to_string(),
                            };
                            let bytes = match decode_base64(&base64) {
                                Ok(b) => b,
                                Err(e) => {
                                    eval_emit(
                                        &webview,
                                        "toast",
                                        &serde_json::json!({ "kind": "error", "message": format!("图片解码失败：{e}") }),
                                    );
                                    return;
                                }
                            };
                            let ts = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis())
                                .unwrap_or(0);
                            let file_name = format!("paste-{ts}.{safe_ext}");
                            let base_opt = state
                                .current_path
                                .as_ref()
                                .and_then(|p| p.parent().map(Path::to_path_buf));
                            let (save_dir, is_relative) = match base_opt {
                                Some(ref d) => (d.join("assets"), true),
                                None => (marklite::config::app_data_dir().join("pasted"), false),
                            };
                            if let Err(e) = fs::create_dir_all(&save_dir) {
                                eval_emit(
                                    &webview,
                                    "toast",
                                    &serde_json::json!({ "kind": "error", "message": format!("创建图片目录失败：{e}") }),
                                );
                                return;
                            }
                            let target = save_dir.join(&file_name);
                            match fs::write(&target, bytes) {
                                Ok(()) => {
                                    let md_path = if is_relative {
                                        relative_or_absolute(&target, base_opt.as_deref())
                                    } else {
                                        target.to_string_lossy().replace('\\', "/")
                                    };
                                    eval_emit(
                                        &webview,
                                        "insert_text",
                                        &serde_json::json!({ "text": format!("![]({md_path})") }),
                                    );
                                    eval_emit(
                                        &webview,
                                        "toast",
                                        &serde_json::json!({ "kind": "info", "message": "已保存粘贴图片并插入引用" }),
                                    );
                                }
                                Err(e) => {
                                    eval_emit(
                                        &webview,
                                        "toast",
                                        &serde_json::json!({ "kind": "error", "message": format!("保存图片失败：{e}") }),
                                    );
                                }
                            }
                        }
                        IpcCommand::SetConfig {
                            theme,
                            view_mode,
                            toc_visible,
                        } => {
                            if let Some(t) = theme {
                                state.config.theme = t;
                            }
                            if let Some(v) = view_mode {
                                state.config.view_mode = v;
                            }
                            if let Some(tv) = toc_visible {
                                state.config.toc_visible = tv;
                            }
                            state.config.sanitize();
                            state.config.save();
                        }
                        IpcCommand::SetDirty { dirty } => {
                            if state.dirty != dirty {
                                state.dirty = dirty;
                                window.set_title(&state.window_title());
                            }
                        }
                        IpcCommand::CheckUpdate { manual } => {
                            let p = proxy.clone();
                            thread::spawn(move || {
                                let res = updater::check_for_update();
                                let _ = p.send_event(UserEvent::UpdateCheckFinished {
                                    manual,
                                    result: res,
                                });
                            });
                        }
                        IpcCommand::InstallUpdate {
                            download_url,
                            latest_version,
                        } => {
                            let p = proxy.clone();
                            thread::spawn(move || {
                                let p_prog = p.clone();
                                let res = updater::perform_self_update(
                                    &download_url,
                                    &latest_version,
                                    move |pct| {
                                        let _ = p_prog.send_event(UserEvent::UpdateProgress(pct));
                                    },
                                );
                                let _ = p.send_event(UserEvent::UpdateInstallFinished(res));
                            });
                        }
                        IpcCommand::OpenExternal { url } => {
                            open_external_url(&url);
                        }
                        IpcCommand::SmokeRendered {
                            toc_count,
                            html_len,
                        } => {
                            if let Some(ref out_path) = smoke_test_out {
                                let _ = fs::write(
                                    out_path,
                                    format!("OK:toc={toc_count},html={html_len}"),
                                );
                            }
                            *control_flow = ControlFlow::Exit;
                        }
                        IpcCommand::RestartApp => {
                            if let Ok(exe) = std::env::current_exe() {
                                let mut cmd = Command::new(exe);
                                if let Some(ref cur) = state.current_path {
                                    cmd.arg(cur);
                                }
                                let _ = cmd.spawn();
                                *control_flow = ControlFlow::Exit;
                            }
                        }
                    }
                }
            },
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_internal_url_detection() {
        assert!(is_internal_url("app://localhost/index.html"));
        assert!(is_internal_url("http://app.localhost/index.html"));
        assert!(is_internal_url("https://app.localhost/index.html#toc-0"));
        assert!(is_internal_url("http://app.localhost"));
        assert!(is_internal_url("about:blank"));
        assert!(is_internal_url("data:text/html,hi"));
        assert!(is_allowed_internal_navigation("http://app.localhost/index.html"));
        assert!(is_allowed_internal_navigation("https://app.localhost/index.html?v=1#top"));
        assert!(is_allowed_internal_navigation("app://localhost/"));
        assert!(!is_allowed_internal_navigation("http://app.localhost/nonexistent.md"));
        assert!(!is_internal_url("https://github.com/Timehsw/markdown-preview"));
        assert!(!is_internal_url("http://example.com"));
        assert!(!is_internal_url("http://app.localhost.evil.com/"));
    }

    #[test]
    fn test_parse_cli_paths_skips_smoke_flag_value() {
        let args = vec![
            "MarkLite.exe".to_string(),
            "--smoke-test".to_string(),
            "C:\\temp\\res.txt".to_string(),
        ];
        let (init, smoke) = parse_cli_paths(&args);
        assert!(init.is_none());
        assert_eq!(smoke.unwrap(), PathBuf::from("C:\\temp\\res.txt"));
    }
}
