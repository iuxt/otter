<h1 align="center">Otter</h1>

<p align="center">
  <b>一个又快又安静的本地笔记应用。</b><br>
  Rust + GPUI 原生绘制，笔记全部存在你的电脑上，兼容飞书文档的 DocxXML 格式。
</p>

<p align="center">
  <a href="README.md">English</a> · 简体中文 · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <a href="https://github.com/iuxt/otter/releases"><img src="https://img.shields.io/github/v/release/iuxt/otter?label=release&color=2f6feb" alt="最新版本"></a>
  <a href="https://github.com/iuxt/otter/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/iuxt/otter/ci.yml?branch=main&label=CI" alt="CI 状态"></a>
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey" alt="支持 macOS、Windows 和 Linux">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-dea584?logo=rust" alt="使用 Rust 和 GPUI 构建">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/iuxt/otter?color=green" alt="MIT 许可"></a>
  <img src="https://img.shields.io/badge/status-stable-green" alt="Stable">
</p>

<p align="center">
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-macos.svg" height="56" alt="下载 macOS 版"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-windows.svg" height="56" alt="下载 Windows 版"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-linux.svg" height="56" alt="下载 Linux 版"></a>
</p>

<p align="center">
  <a href="https://otter.babudiu.com">官网</a> ·
  <a href="#下载"><b>下载</b></a> ·
  <a href="#性能">性能</a> ·
  <a href="#功能">功能</a> ·
  <a href="CONTRIBUTING.md">参与开发</a>
</p>

<p align="center">
  <img src="docs/images/home.png" width="100%" alt="Otter 的主页：左侧是文档树，右侧列出文档。">
</p>

> [!NOTE]
> 遇到 bug 或有想法，欢迎[提 issue](https://github.com/iuxt/otter/issues)，更欢迎直接提 PR，一起把它打磨好。

## 为什么是 Otter

**⚡ 快，原生的那种快。** 整个界面由 Rust 和 [GPUI](https://www.gpui.rs/) 直接用 GPU 绘制，没有 WebView、没有 Electron。百万字文档实测中，输入、删除和滚动的帧处理 P95 均低于 6 ms。

**🔒 本地优先，文件归你。** 没有账号，没有云端，默认不联网。文档库就是电脑上的一个普通文件夹：`metadata.json` 管理文档层级和显示标题，正文固定存放在 `Notes/<UUID>.xml`。图片、文件附件和画板源文件分别存放在库根目录的 `Images/`、`Files/` 和 `Drawings/`。移动、重命名只修改元数据。用 Git、iCloud、坚果云或任何同步工具管理都可以，哪天不用了，文件也还在。

**📝 兼容飞书 DocxXML，完整的富文本编辑器。** 笔记直接以飞书文档的 DocxXML 格式保存，从飞书复制粘贴、导入导出都能保留结构。标题、待办、表格、分栏、高亮块、代码、公式、图片和附件，写文档常用的块都有。

## 下载

<p align="center">
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-macos.svg" height="56" alt="下载 macOS 版"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-windows.svg" height="56" alt="下载 Windows 版"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-linux.svg" height="56" alt="下载 Linux 版"></a>
</p>

| 平台 | 安装包 | 系统要求 |
|---|---|---|
| **macOS**（Apple Silicon） | [otter-macos-arm64.zip](https://github.com/iuxt/otter/releases) | macOS 13 及以上 |
| **Windows**（x64） | [otter-windows-x64-setup.exe](https://github.com/iuxt/otter/releases) | Windows 10 1809 及以上 |
| **Linux**（x86_64，实验性） | [otter-x86_64.AppImage](https://github.com/iuxt/otter/releases) | glibc 2.35 及以上（Ubuntu 22.04 及更新） |
| **macOS**（Intel） | [otter-macos-x86_64.zip](https://github.com/iuxt/otter/releases) | macOS 13 及以上 |

- **macOS**：解压后把 `Otter.app` 拖进「应用程序」。应用未经 Apple 公证。
- **Windows**：运行安装程序，默认只装到当前用户目录，卸载不会删除笔记。如果首次运行出现 SmartScreen 提示，点「更多信息 → 仍要运行」即可。
- **Linux**（实验性）：`chmod +x otter-*.AppImage` 后直接运行；没有 FUSE 时加 `--appimage-extract-and-run`。新版本需手动安装。目前只在 Omarchy（Wayland）上做过交互测试，详见 [Linux 说明](CONTRIBUTING.md#linux-experimental)。

当前提供 [Otter Releases](https://github.com/iuxt/otter/releases) 上的**正式版**：Release 工作流使用 Apple Development 证书签署 Otter.app，跳过 Apple 公证。Windows 安装包未签名。在「设置 → 关于」点击「检查更新」即可查看新版说明。macOS 版本提供 Sparkle 签名更新时，可点击「更新并重启」完成安装。各平台也可以在应用内下载安装包，由 Otter 校验 SHA-256 后手动安装。详见[发布说明](docs/RELEASES.md)。

> Otter 默认在 `~/Documents/Otter` 创建新文档库。选择本地第 5 版文档库并确认后，Otter 会在原目录[升级到第 6 版](docs/FORMAT.md)，并备份原清单 `quiet.json`。

首次启动时可以选择界面语言、文档库位置和随手记快捷键，也可以手动选择文件夹，将其中的 Markdown 笔记导入为 DocxXML 文档。

界面支持简体中文、英文、日文、韩文、西班牙文、法文和阿拉伯文。

### macOS 本地构建

运行 `scripts/build.sh` 构建、安装并启动 `/Applications/Otter.app`。只打包、不安装时，运行 `SIGNING_IDENTITY=local scripts/release.sh`。这两个命令和 `scripts/preview.sh` 都会自动使用钥匙串中唯一有效的 **Apple Development** 签名身份，本地构建不需要公证。

用 `security find-identity -v -p codesigning` 查看可用身份。有多个匹配项时，将 `MACOS_SIGN_IDENTITY` 设为所选证书的指纹或完整名称。没有匹配项时脚本会报错退出。需要临时签名时，显式运行 `MACOS_SIGN_IDENTITY=- scripts/build.sh`。

从 Ad Hoc 或自签名版本切换后，macOS 可能会再次请求授权。后续构建请沿用同一开发身份，保持应用的指定要求（DR）稳定。详见[构建说明](CONTRIBUTING.md#macos)。

## 性能

在一篇 **100 万字**、549 章的混合文档里连续操作 100 次，统计每帧处理耗时：

| 操作 | P50 | P95 |
|---|---:|---:|
| ⌨️ 连续输入 | **5.06 ms** | 5.78 ms |
| ⌫ 连续退格 | **4.99 ms** | 5.55 ms |
| 🖱️ 连续滚动 | **2.08 ms** | 4.14 ms |

120 Hz 屏幕每帧的预算是 8.3 ms，百万字文档下的 P95 也留有余量。

| | |
|---|---|
| macOS 安装包 | 约 18 MB |
| Windows 安装包 | 约 14 MB |
| 运行时 | 无 WebView、无 Electron、无后台服务 |

<sub>Apple M5 Pro / 48 GiB，macOS 26.5，Release 构建。测试方法和复现脚本见 [docs/PERFORMANCE.md](docs/PERFORMANCE.md)。</sub>

## 功能

- **Git 备份**：打开尚无仓库的文档库时，Otter 会初始化本地 Git。可在「设置 › Git」中配置提交作者和远端，手动提交和同步，在版本历史中查看提交。图片、附件和画板使用内置 Git LFS。详见 [Git 指南](docs/GIT.md)。

- **编辑**：标题、有序 / 无序列表、待办、引用、代码块（语法高亮）、LaTeX 公式、表格（可合并单元格）、高亮块、分栏、图片、附件、封面。支持 `#`、`-`、`[]`、`>` 等 Markdown 快捷输入和 `/` 斜杠菜单。
- 在 DocxXML 笔记中用 `/画板` 插入**画板**。可以绘制图形、箭头、手绘笔迹和文字，也可导入 `.excalidraw`。保存后正文显示预览，单击选中画板，双击继续编辑。画板里的「导出」可以取回可编辑的 `.excalidraw` 文件。
- **版本历史**：保存时自动留下正文快照，每篇默认 20 份（设置 › 文档库里可设为 1–30 份）。右侧抽屉按天列出，点一份即在正文处只读预览那一版，新增与改写的块会着色，可一键恢复，也可以给重要的版本起名字。
- **整理**：文档树、置顶、收藏、全文搜索、回收站。每篇文档都可编辑正文并添加子文档。删除父文档会把所有后代一起移入回收站，可只读查看正文、子文档和版本历史，也可整组恢复。在回收站选择「永久删除」，会从磁盘删除正文、同次移入回收站的子文档、归属资源和本地快照。已提交的版本仍可在 Git 历史中查看。
- **导入导出**：导入 Markdown 文件夹（含 Obsidian 的图片嵌入和 callout）和飞书 DocxXML；导出 Markdown、PDF，也可以直接打印。可以把文件从访达拖到主页，或拖到侧栏的文档下。从飞书或网页粘贴时保留结构。
- **快捷键**：按 `⌘ /`（Windows 上是 `Ctrl+/`）查看全部快捷键，每一个都能改。快捷键在 Windows 上用 Ctrl 代替 ⌘、Alt 代替 ⌥，应用会按当前系统显示快捷键。
- **主题**：内置 Craft、飞书、Notion、Obsidian 四套风格，也可以用 CSS 自己写，见 [docs/THEMES.md](docs/THEMES.md)。

## 维护者

[iuxt](https://github.com/iuxt)

## 近期更新

- **0.1.12**（11 月 14 日）：可以把文件从访达、或从「本机文件」直接拖进侧栏的文件夹或两行之间，拖入时整个页面都是放置区；主页卡片改为连续圆角；新增「在访达中打开」；面包屑从「我的文档」开始；窗口最小宽度给文档区留足空间；全屏时侧栏用不透明底色。修复在文件夹里新建文档时可能卡死的问题。
- **0.1.11**（11 月 13 日）：文档库改为真实文件夹，文件以标题命名，旧文档库自动迁移并留有备份；全新的首次启动，可设置语言、文档库位置和随手记快捷键，并从 Obsidian 等 Markdown 应用导入笔记；新增日语、西班牙语和韩语界面；Markdown 支持块级公式；文档回到上次的阅读位置；启动更快、内存更省。
- **0.1.10**（11 月 10 日）：新建菜单可选择文档类型，宽表格支持横向滚动，Markdown 表格保存列对齐，长输入框跟随光标滚动。
- **0.1.9**（11 月 8 日）：修复 macOS ⌘Q 无法退出、Windows 窗口按钮无响应，以及文字背景色遮挡选区的问题。
- **0.1.8**（11 月 9 日）：支持本机 Markdown 原地编辑、保留 `.md` 的文件夹导入、多级文件夹与拖动/撤销；优化图片和预览内存占用，修复表格调宽跳页，统一菜单样式；首次启动选择系统支持的语言，新增实验性 Linux AppImage 打包。
- **0.1.7**（11 月 6 日）：加固多窗口保存、冲突恢复和写盘；限制导出读取文件的范围；Markdown 导出保留行内附件；修复 Windows 小狼毫输入法误删文字。
- **0.1.6**（11 月 6 日）：切回窗口和点击空白后可继续输入，宽表格利用页边空间，持续输入时定期保存；macOS 全局快速笔记改为 ⌥ Space。Windows 支持粘贴图片、导出 PDF 和打印，并修复按词删除。
- **0.1.5**（11 月 5 日）：
  - 首页新增批量管理：一次选中多篇文档，创建副本、移动或删除。
  - 回收站可以一键清空；插入菜单的图标可以用方向键移动；删除全部文档后不再自动新建空文档。
  - Windows：快捷键和内置指南显示为 Ctrl / Alt；启动失败时会弹出提示并记录日志。
- **0.1.4**（11 月 5 日）：
  - 深色模式：设置 › 外观 可选跟随系统、浅色或深色，内置主题和自定义主题都有对应的深色效果；导出和打印仍是浅色。
- **0.1.3**（11 月 4 日）：macOS 系统切到深色模式时，侧栏文字不再看不清。
- **0.1.2**（11 月 4 日）：补齐 macOS 的标准菜单和快捷键（隐藏、最小化、缩放、全屏）；关掉最后一个窗口后，点 Dock 图标可以重新打开。修复部分中文字显示成错误字形的问题。
- **0.1.1**（11 月 3 日）：推出 Windows x64 版，按用户安装，卸载时保留笔记；同时完善中英文界面和内置指南。

每个版本的完整说明见 [Releases](https://github.com/iuxt/otter/releases)。

## 许可

代码使用 [MIT](LICENSE) 许可。第三方代码、字体和素材见 [THIRD_PARTY.md](THIRD_PARTY.md)。

以下内容不在 MIT 范围内，fork 时请替换：

- `assets/icons/` 里的 67 个 Nucleo 图标使用 Nucleo 商业授权，请勿单独提取再分发；
- 「Otter」这个名字和应用图标。
