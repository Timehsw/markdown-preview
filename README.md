# MarkLite

Windows 10/11 上的原生 Markdown 编辑器。使用 Rust、Win32、Direct2D、DirectWrite 和 WIC，无需 WebView2、Node.js 或浏览器运行时。正常编辑时只有一个常驻进程；再次打开文档会把文件交给已有窗口，然后退出。

## 使用

- **绿色版**：直接运行 `dist/MarkLite.exe`，也可以把一个或多个文件拖到窗口中。同一文档再次打开时选中已有标签。
- **安装版**：运行 `dist/MarkLite-Setup.exe`。按当前用户安装到 `%LOCALAPPDATA%\Programs\MarkLite`，创建快捷方式并注册 `.md`、`.markdown` 的“打开方式”。Windows 设置中可卸载。
- **编辑和阅读**：可切换同屏、预览、编辑模式。拖动分隔条调节比例，点击目录跳转。支持 GitHub 和纸质两种配色、表格、任务列表、提示框和代码复制。源码使用原生多行控件，长行横向滚动。文件按 UTF-8 读写，可保留 BOM 和常规 CRLF 或 LF 换行。
- **图片**：支持相对路径、绝对路径、`file:///` 和网络图片。网络图片进入可视区域时可能发起请求。拖图插入引用；粘贴剪贴板位图时保存为 PNG，透明度可能丢失。已保存文档使用同级 `assets` 文件夹，未保存文档使用 `%LOCALAPPDATA%\MarkLite\pasted`。点击图片或图表后可用滚轮缩放、拖拽平移。
- **离线 Mermaid**：Rust 实现常用 `flowchart` / `graph`、基础 `sequenceDiagram` 和 `stateDiagram`，并非官方 JS 引擎。复杂语法、样式、类图、甘特图等不保证支持。
- **更新**：已安装版本启动后后台检查 GitHub Releases，绿色版可点击工具栏手动检查。经用户确认后下载并替换；选择重启时仍会提示保存修改。更新和卸载过程中可能短暂启动辅助进程。

## 快捷键

| 操作 | 快捷键 |
| --- | --- |
| 新建 / 打开 / 关闭标签 | `Ctrl+N` / `Ctrl+O` / `Ctrl+W` |
| 下一标签 / 上一标签 | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| 保存 / 另存为 | `Ctrl+S` / `Ctrl+Shift+S` |
| 加粗 / 斜体 | `Ctrl+B` / `Ctrl+I` |
| 增加 / 减少缩进 | `Tab` / `Shift+Tab` |
| 关闭图片或图表灯箱 | `Esc` |

## 构建和测试

Windows x64，安装 Rust stable 和支持 Windows MSVC 目标的链接工具。使用 PowerShell 在仓库根目录运行：

```powershell
cargo test --locked
./scripts/build-release.ps1
```

先构建主程序，再压缩并嵌入安装器。两个交付文件输出至 `dist/`。推送 `v*` 标签会触发 GitHub Actions 发布流程。在线更新的真实联网测试默认忽略，离线测试不会替换已安装程序。

## 代码结构

- `src/main.rs`、`src/interaction.rs`：原生窗口、文档标签、消息分发与交互。
- `src/editor.rs`、`src/images.rs`、`src/instance.rs`：编辑控件、剪贴板图片和单实例文件转交。
- `src/markdown.rs`、`src/mermaid.rs`、`src/render.rs`、`src/theme.rs`：解析、图表布局、原生排版与主题。
- `src/config.rs`、`src/maintenance.rs`、`src/updater.rs`、`src/installer.rs`、`src/bin/setup.rs`：配置、更新及安装卸载。

## 开源协议

MIT License
