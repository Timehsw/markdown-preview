# DuoLeaf 双叶

**在一个 Windows 窗口里读 PDF、写 Markdown、导出交付稿。** 把招标文件和自己的方案一起拖进窗口，在 PDF 中按书签核对条款，切回 Markdown 编辑，再导出可编辑的 Word 或便于传阅的 PDF。

DuoLeaf 双叶是 MarkLite 的新名称。图标的两片叶子也像两张翻开的书页，分别代表 Markdown 和 PDF。升级沿用原有配置、最近文件和更新通道，程序文件名和安装目录仍使用 `MarkLite`，不需要手动改名。

面向 Windows 10/11。使用 Rust、Win32、Direct2D、DirectWrite 和 WIC，无需 WebView2 或浏览器运行时。正常使用时只有一个常驻进程；再次打开文档会把文件交给已有窗口，然后退出。PDF 按需加载，阅读时优先渲染可见页面。

## 使用

- **绿色版**：直接运行 `dist/DuoLeaf.exe`，也可以把一个或多个文件拖到窗口中。同一文档再次打开时选中已有标签。
- **安装版**：运行 `dist/DuoLeaf-Setup.exe`。按当前用户安装到 `%LOCALAPPDATA%\Programs\MarkLite`，创建快捷方式，向 `.md`、`.markdown` 和 `.pdf` 的“打开方式”添加双叶，不更改默认阅读器。可在 Windows 设置中卸载。为兼容原有更新通道，构建还会保留内容相同的 `MarkLite.exe` 和 `MarkLite-Setup.exe`，无需重复安装。
- **混合标签**：用「打开」多选文件，或把 Markdown 和 PDF 一起拖入窗口。`Ctrl+Tab` 切换到下一个标签，工具栏随文件类型切换。新建文档始终创建 Markdown。
- **更新**：已安装版本启动后后台检查 GitHub Releases，绿色版可点击工具栏手动检查。经用户确认后下载并替换；选择重启时仍会提示保存修改。更新和卸载过程中可能短暂启动辅助进程。

## 阅读 PDF

- 点击左侧目录中的书签可跳转到对应页。支持展开、折叠多级书签。没有可读取的书签时，左侧改用页面缩略图。印刷在正文里的目录不等于 PDF 书签。
- 滚轮连续阅读，`Ctrl+滚轮` 缩放。点击顶部页码或按 `Ctrl+G`，输入 PDF 页序号并按 `Enter` 跳转，`Esc` 取消。页序号从 1 开始，不一定等于书上印刷的页码。选「适宽」看清文字，选「整页」核对表格、版面和页脚。再次打开同一路径的文档可恢复阅读进度。
- 页面先显示预览，可见区域的高清图块就绪后一起显示。近期图块按页码、缩放和区域在内存中复用；当前 PDF 和最近切出的一个 PDF 各保留最多 4 MiB 压缩图块，关闭标签即释放对应缓存。此上限不含可见位图和系统 PDF 引擎本身。
- 原生阅读依赖 Windows 的 PDF 渲染能力，无需额外安装阅读器。PDF 标签只读，不提供编辑、批注或 OCR，也不会改写原文件。阅读已有 PDF 不需要启用虚拟打印机。

## 编写 Markdown

- **编辑和阅读**：可切换同屏、预览、编辑模式。拖动分隔条调节比例，点击目录跳转。支持 GitHub 和纸质两种配色、表格、任务列表、提示框和代码复制。源码使用原生多行控件，长行横向滚动。文件按 UTF-8 读写，可保留 BOM 和常规 CRLF 或 LF 换行。
- **图片**：支持相对路径、绝对路径、`file:///` 和网络图片。网络图片进入可视区域时可能发起请求。拖图插入引用；粘贴剪贴板位图时保存为 PNG，透明度可能丢失。已保存文档使用同级 `assets` 文件夹，未保存文档使用 `%LOCALAPPDATA%\MarkLite\pasted`。点击图片或图表后可用滚轮缩放、拖拽平移。
- **离线 Mermaid**：Rust 实现常用 `flowchart` / `graph`、基础 `sequenceDiagram` 和 `stateDiagram`，并非官方 JS 引擎。复杂语法、样式、类图、甘特图等不保证支持。

## 导出与传阅

在 Markdown 标签中点击标题栏的「导出」，在 PDF 或 Word 分组下选择模板。`Ctrl+P` 直接打开 PDF 模板菜单。默认使用源文档所在目录和同名文件，导出的是当前编辑内容（包括未保存修改）。导出在后台完成，不会把改动写回 Markdown。覆盖已有文件时先生成临时文件，完成后再替换。

| A4 模板 | 用途 | 排版 |
| --- | --- | --- |
| 国企风格 | 客户实施方案、项目汇报、审议材料 | 二号宋体加粗居中标题，三号仿宋正文，首行缩进两字，固定 28 磅行距，黑体、楷体、仿宋分层标题，灰底表头及页码 |
| 商务正式 | 商务方案、会议纪要 | 黑体标题、宋体正文、深蓝灰表头 |
| 简洁标准 | 产品需求、技术说明 | 微软雅黑、蓝色标题、紧凑正文 |

国企模板的 A4 页边距上、右、下、左分别为 37、26、35、28 毫米。第一个文档块为 `#` 标题时居中显示，建议配合 `## 一、项目背景`、`### （一）现状` 使用。保留原文编号，不自动生成红头、文号或签章；单位有指定模板时以其要求为准。

- **Word**：直接写入 `.docx`，无需安装 Office。标题、列表、正文、超链接和表格可编辑，图片与流程图以内嵌 PNG 交付。字体缺失时，阅读端可能替换字体、改变分页。
- **PDF**：使用系统的 Microsoft Print to PDF 虚拟打印机，不会使用默认实体打印机。须启用该 Windows 可选功能；正文以文本绘制，链接仅保留显示样式，不保证可点击。PDF 与 Word 按各自字体度量分页，页数可能不同。
- 本地内容不需要上传。外链图片在导出时需要连接图片地址，无法载入的图片显示占位文字，不支持的 Mermaid 保留源码，并在完成时提醒检查。

## 快捷键

| 操作 | 快捷键 |
| --- | --- |
| 新建 / 打开 / 关闭标签 | `Ctrl+N` / `Ctrl+O` / `Ctrl+W` |
| 下一标签 / 上一标签 | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| PDF 跳转到指定页 / 缩放 | `Ctrl+G` / `Ctrl+滚轮` |
| Markdown 保存 / 另存为 | `Ctrl+S` / `Ctrl+Shift+S` |
| Markdown 选择 PDF 导出模板 | `Ctrl+P` |
| 加粗 / 斜体 | `Ctrl+B` / `Ctrl+I` |
| 增加 / 减少缩进 | `Tab` / `Shift+Tab` |
| 关闭图片或图表灯箱 | `Esc` |

## 构建和测试

Windows x64，安装 Rust stable 和支持 Windows MSVC 目标的链接工具。使用 PowerShell 在仓库根目录运行：

```powershell
cargo test --locked
./scripts/build-release.ps1
```

先构建主程序，再压缩并嵌入安装器。两个交付文件输出至 `dist/`。发版前在 `releases/v版本号.md` 写明 3～5 条中文更新要点，并确保标签与 Cargo 版本一致。推送 `v*` 标签会触发 GitHub Actions 发布，发布后请核对 Release 正文与中文更新说明一致，应用内检查更新从 Release 正文读取这些要点。在线更新的真实联网测试默认忽略，离线测试不会替换已安装程序。

图标资源已随仓库提交，普通构建不需要 Python。仅重新设计图标时使用 Python 和 Pillow 运行 `python scripts/make-icon.py`，可选 `--preview target/duoleaf-icon.png` 仅输出多尺寸校样。

## 代码结构

- `src/main.rs`、`src/interaction.rs`：原生窗口、文档标签、消息分发与交互。
- `src/editor.rs`、`src/images.rs`、`src/instance.rs`：编辑控件、剪贴板图片和单实例文件转交。
- `src/markdown.rs`、`src/mermaid.rs`、`src/render.rs`、`src/theme.rs`：解析、图表布局、原生排版与主题。
- `src/pdf/`：PDF 阅读与导航；`src/export/`：从 Markdown 生成 Word 和 PDF。
- `src/config.rs`、`src/maintenance.rs`、`src/updater.rs`、`src/installer.rs`、`src/bin/setup.rs`：配置、更新及安装卸载。

## 开源协议

MIT License
