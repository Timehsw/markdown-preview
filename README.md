# MarkLite

小巧、低内存、启动快、预览快的原生 Windows Markdown 编辑器（Rust + WebView2）。

> 单文件绿色版无外部 DLL 依赖，复用 Windows 10/11 系统自带的 WebView2 Runtime；另提供原生免提权安装程序与基于 GitHub Releases 的在线热更新能力。

## 核心功能

- **同屏实时编辑与预览**：默认左编辑、右实时预览，支持拖拽分隔条调整比例与基于源码行号（`data-line`）的双向滚动同步；可随时切换为 `同屏` / `预览` / `编辑` 模式。
- **目录（TOC）查看与跳转**：左侧可折叠目录栏自动提取 `H1`～`H6` 标题并随滚动高亮当前章节，点击任意标题即可同步跳转预览与编辑区对应行。
- **流程图离线预览**：内置 GZip 压缩的离线单文件 UMD 版 Mermaid（按需懒加载 + 主题配色自适应 + SVG 哈希缓存防闪烁），支持点击流程图放大查看。
- **图片高清预览**：支持相对路径、Windows 绝对路径、`file:///` 与网络图片；支持拖入图片或直接粘贴剪贴板图片自动插入 Markdown 引用；点击任意图片可弹出可缩放、可拖拽平移的高清灯箱。
- **双渲染主题**：
  - **GitHub 风格（默认）**：清晰无衬线排版、表格斑马纹、代码块一键复制、任务列表与 GFM `[!NOTE]` / `[!TIP]` / `[!IMPORTANT]` / `[!WARNING]` / `[!CAUTION]` 提示框。
  - **纸质预览风格**：暖色桌面衬底 + 微阴影米白纸页、人文衬线字体与舒朗行高。
- **安装、文件关联与干净卸载**：`MarkLite-Setup.exe` 安装至 `%LOCALAPPDATA%\Programs\MarkLite`（无需管理员权限），创建桌面/开始菜单快捷方式，注册 `.md` / `.markdown` 右键“打开方式”，并写入 Windows 卸载注册表项（支持 `MarkLite.exe --uninstall`）。
- **安装后在线更新**：内置 GitHub Releases 检测与一键热更新模块，兼容 Windows 系统代理与直连回退，下载后校验 PE 头并通过 NTFS 原子重命名原地替换重启。

## 快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Ctrl + N` | 新建文档 |
| `Ctrl + O` | 打开文档 |
| `Ctrl + S` | 保存文档 |
| `Ctrl + Shift + S` | 另存为 |
| `Ctrl + B` | 加粗选中文本 |
| `Ctrl + I` | 斜体选中文本 |
| `Tab` / `Shift + Tab` | 增加 / 减少缩进 |
| `Esc` | 关闭灯箱或弹窗 |

## 本地构建

```powershell
# 运行单元测试
cargo test

# 编译 MarkLite.exe 与 MarkLite-Setup.exe 至 dist/
./scripts/build-release.ps1
```

## 发版与自动更新

本项目配置了 `.github/workflows/release.yml`：推送 `v*` 标签后自动在 GitHub Actions `windows-latest` 环境编译 `MarkLite.exe` 与 `MarkLite-Setup.exe` 并发布到 GitHub Releases。已安装的客户端会自动检测到新版本并支持一键下载替换更新。

## 目录结构

```text
├── .github/workflows/release.yml   # GitHub Actions 自动发版流水线
├── assets/
│   ├── icon.ico                    # 多尺寸原生 Windows 图标
│   ├── icon_32.rgba                # 运行期窗口图标
│   ├── mermaid.min.js.gz           # 离线单文件 Mermaid 引擎
│   └── welcome.md                  # 首次启动示例文档
├── scripts/
│   └── build-release.ps1           # 双 exe 一键构建脚本
└── src/
    ├── main.rs                     # 原生窗口、自定义协议与 IPC 调度
    ├── lib.rs                      # 模块导出
    ├── markdown.rs                 # pulldown-cmark 解析、TOC、行号锚点、图片重写
    ├── config.rs                   # 配置与最近文件持久化
    ├── updater.rs                  # GitHub Releases 检测、校验与原子热更新
    ├── installer.rs                # 安装/卸载与系统关联逻辑
    ├── bin/setup.rs                # MarkLite-Setup.exe 安装器入口
    └── ui/                         # 极简前端壳层与双主题样式
```

## 开源协议

MIT License
