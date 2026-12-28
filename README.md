<h1 align="center">Otter</h1>

<p align="center">
  <b>A fast, quiet, local notes app.</b><br>
  Drawn natively with Rust + GPUI. Your notes stay on your computer, stored in the Feishu (Lark) DocxXML format.
</p>

<p align="center">
  English · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a> · <a href="README.ko.md">한국어</a> · <a href="README.es.md">Español</a> · <a href="README.fr.md">Français</a>
</p>

<p align="center">
  <a href="https://github.com/iuxt/otter/releases"><img src="https://img.shields.io/github/v/release/iuxt/otter?label=release&color=2f6feb" alt="Latest release"></a>
  <a href="https://github.com/iuxt/otter/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/iuxt/otter/ci.yml?branch=main&label=CI" alt="CI status"></a>
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-lightgrey" alt="macOS, Windows and Linux">
  <img src="https://img.shields.io/badge/built%20with-Rust%20%2B%20GPUI-dea584?logo=rust" alt="Built with Rust and GPUI">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/iuxt/otter?color=green" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/status-stable-green" alt="Stable">
</p>

<p align="center">
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-macos.svg" height="56" alt="Download for macOS"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-windows.svg" height="56" alt="Download for Windows"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-linux.svg" height="56" alt="Download for Linux"></a>
</p>

<p align="center">
  <a href="https://otter.babudiu.com">Website</a> ·
  <a href="#download"><b>Download</b></a> ·
  <a href="#performance">Performance</a> ·
  <a href="#features">Features</a> ·
  <a href="CONTRIBUTING.md">Contributing</a>
</p>

<p align="center">
  <img src="docs/images/home.png" width="100%" alt="The Otter home screen: a document tree on the left and a list of documents on the right.">
</p>

> [!NOTE]
> If you hit a bug or have an idea, please [open an issue](https://github.com/iuxt/otter/issues) — or better, send a pull request.

## Why Otter

**⚡ Fast, the native kind of fast.** The whole interface is drawn on the GPU by Rust and [GPUI](https://www.gpui.rs/). No WebView, no Electron. In a one-million-character document, typing, deleting and scrolling all stay under 6 ms per frame at P95.

**🔒 Local-first. Your files are yours.** No account, no cloud, and nothing goes over the network by default. Your library is an ordinary folder on your computer: `metadata.json` stores document hierarchy and display titles, while document bodies stay at fixed `Notes/<UUID>.xml` paths. Images, attachments and drawing sources are stored in `Images/`, `Files/` and `Drawings/` at the library root. Moving, renaming or trashing an entry only changes metadata. Manage it with Git, iCloud or any sync tool you like; if you ever stop using Otter, your files are still there.

**📝 A full rich-text editor that speaks Feishu (Lark) DocxXML.** Notes are saved in the DocxXML format used by Feishu (Lark) Docs, so copy-paste, import and export keep their structure. Headings, to-dos, tables, columns, callouts, code, math, images and attachments — the blocks you reach for when writing documents are all there.

## Download

<p align="center">
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-macos.svg" height="56" alt="Download for macOS"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-windows.svg" height="56" alt="Download for Windows"></a>
  &nbsp;
  <a href="https://github.com/iuxt/otter/releases"><img src="docs/images/download-linux.svg" height="56" alt="Download for Linux"></a>
</p>

| Platform | Package | Requirements |
|---|---|---|
| **macOS** (Apple Silicon) | [otter-macos-arm64.zip](https://github.com/iuxt/otter/releases) | macOS 13 or later |
| **Windows** (x64) | [otter-windows-x64-setup.exe](https://github.com/iuxt/otter/releases) | Windows 10 version 1809 or later |
| **Linux** (x86_64, experimental) | [otter-x86_64.AppImage](https://github.com/iuxt/otter/releases) | glibc 2.35 or later (Ubuntu 22.04 and newer) |
| **macOS** (Intel) | [otter-macos-x86_64.zip](https://github.com/iuxt/otter/releases) | macOS 13 or later |

- **macOS**: unzip and drag `Otter.app` into Applications. The app is not notarized by Apple.
- **Windows**: run the installer. By default it installs for the current user only, and uninstalling never deletes your notes. If SmartScreen appears on first launch, click **More info → Run anyway**.
- **Linux** (experimental): `chmod +x otter-*.AppImage` and run it; without FUSE, add `--appimage-extract-and-run`. Install new versions manually. Interactive testing so far covers Omarchy on Wayland; see the [Linux notes](CONTRIBUTING.md#linux-experimental).

Current downloads are **stable releases** from [Otter Releases](https://github.com/iuxt/otter/releases). The Release workflow signs Otter.app with Apple Development and skips notarization. The Windows installer is unsigned. In **Settings → About**, select **Check for updates** to find a newer release. On macOS, choose **Update and restart** when a signed Sparkle update is available. Manual downloads on all platforms are verified against the SHA-256 checksum before installation. See [the release guide](docs/RELEASES.md).

> Otter creates new libraries in `~/Documents/Otter` by default. Select a local version 5 library and confirm the [upgrade to version 6](docs/FORMAT.md) to keep using it in place. Otter backs up the original `quiet.json` before you start editing.

On first launch, Otter asks for the interface language, where to keep your library and the quick-note shortcut. You can also choose a folder to import Markdown notes as DocxXML documents.

The interface is available in English, Simplified Chinese, Japanese, Korean, Spanish, French and Arabic.

### Local macOS builds

Run `scripts/build.sh` to build, install and launch `/Applications/Otter.app`. To build without installing, run `SIGNING_IDENTITY=local scripts/release.sh`. Both commands and `scripts/preview.sh` use the sole valid **Apple Development** identity in your keychain. Local builds skip notarization.

Run `security find-identity -v -p codesigning` to list identities. If several match, set `MACOS_SIGN_IDENTITY` to the desired fingerprint or exact name. If no identity matches, signing stops. Use `MACOS_SIGN_IDENTITY=- scripts/build.sh` to explicitly request ad hoc signing.

macOS may ask for access again when you switch from an ad hoc or self-signed build. Keep using the same development identity so the app's designated requirement stays stable across rebuilds. See [macOS build details](CONTRIBUTING.md#macos).

## Performance

Frame processing time over 100 consecutive operations in a mixed document of **1 million characters** and 549 chapters:

| Operation | P50 | P95 |
|---|---:|---:|
| ⌨️ Typing | **5.06 ms** | 5.78 ms |
| ⌫ Backspace | **4.99 ms** | 5.55 ms |
| 🖱️ Scrolling | **2.08 ms** | 4.14 ms |

A 120 Hz display gives each frame 8.3 ms. Even at P95 on a million-character document, there is headroom left.

| | |
|---|---|
| macOS download | ~18 MB |
| Windows installer | ~14 MB |
| Runtime | No WebView, no Electron, no background services |

<sub>Apple M5 Pro / 48 GiB, macOS 26.5, release build. Methodology and scripts to reproduce: [docs/PERFORMANCE.md](docs/PERFORMANCE.md).</sub>

## Features

- **Editing**: headings, ordered and bulleted lists, to-dos, quotes, code blocks with syntax highlighting, LaTeX math, tables (with merged cells), callouts, columns, images, attachments and covers. Markdown shortcuts such as `#`, `-`, `[]` and `>`, plus a `/` slash menu.
- Insert a **Drawing** from the slash menu in a DocxXML note. Draw shapes, arrows, freehand strokes and text, or import an `.excalidraw` file. Save inserts a preview. Click it to select the drawing or double-click it to edit. Export from the drawing editor to get the editable `.excalidraw` file.
- **Version history**: each note keeps snapshots of its previous contents as it saves (20 by default, 1–30 under Settings › Documents). A drawer lists them by day; clicking one shows that version in place, read-only, with the blocks it added or rewrote tinted and a one-click restore. Important versions can be named.
- **Git backup**: Otter initializes a local Git repository when opening a library that needs one. Set your commit identity and any remote under Settings › Git. Commit locally, sync over HTTPS or SSH, and browse commits from version history. Images, attachments and drawings use built-in Git LFS. See [the Git guide](docs/GIT.md).
- **Organizing**: a document tree, pinning, favorites, full-text search and a trash. Organize related documents under any editable document. Deleting a parent sends all its descendants to Trash. Open deleted documents read-only, browse their children and version history, or restore the branch to edit it again. Choose **Delete permanently** in Trash to remove the document, the descendants moved to Trash with it, their assets and local snapshots from disk. Git backups retain earlier commits.
- **Import and export**: import Markdown folders (Obsidian picture embeds and callouts included) and Feishu (Lark) DocxXML; export Markdown and PDF, or print directly. Drag files from Finder onto Home or onto a document in the sidebar to import under it. Pasting from Feishu or a web page keeps the structure.
- **Shortcuts**: press `⌘ /` (`Ctrl+/` on Windows) to see them all. Every one can be rebound. On Windows, Ctrl stands in for ⌘ and Alt for ⌥. The app shows the keys for your system.
- **Themes**: four built-in styles — Craft, Feishu, Notion and Obsidian — each with a dark variant, or write your own in CSS; see [docs/THEMES.md](docs/THEMES.md).

## Maintainer

[iuxt](https://github.com/iuxt)

## Recent updates

- **0.1.12** (Nov 14): drag files from Finder, or a file from Files on this computer, straight into a sidebar folder or between rows; the whole page lights up as a drop target. Redesigned Home cards with squircle corners, an Open in Finder menu, breadcrumbs that start at My documents, a minimum window width that keeps room for the note, and a solid sidebar in full screen. Fixes a hang when creating a document in a folder.
- **0.1.11** (Nov 13): the library is now real folders, with files named by title; older libraries move over automatically, with a backup. A new first launch that sets the language, library location and quick-note shortcut and imports notes from Obsidian and other Markdown apps. Japanese, Spanish and Korean interfaces; display math in Markdown; documents reopen where you left off; faster launch and lower memory use.
- **0.1.10** (Nov 10): choose a document type from the New menu, scroll wide tables horizontally, preserve Markdown column alignment, and keep the caret visible in long fields.
- **0.1.9** (Nov 8): fix Cmd+Q on macOS, unresponsive window controls on Windows, and text selection hidden by highlight colors.
- **0.1.8** (Nov 9): edit local Markdown files in place, import folders while keeping `.md`, and organize notes in nested folders with drag and undo. Lower image and preview memory use; steadier table resizing and refined menus. First launch chooses a supported system language. Experimental Linux AppImage packaging.
- **0.1.7** (Nov 6): safer multi-window saving, conflict recovery and disk writes; restricted export file access; Markdown exports keep inline attachments. Fixed Chinese input deletion with Weasel on Windows.
- **0.1.6** (Nov 6): smoother window switching and typing, wider tables, regular saves during continuous typing, and Option+Space for global quick notes on macOS. Windows adds image paste, PDF export and printing, with corrected word deletion.
- **0.1.5** (Nov 5):
  - Manage several documents at once from Home: duplicate, move or delete them together.
  - Empty the Trash in one step; arrow keys move through the insert menu's icons; deleting every document no longer creates an empty one.
  - Windows: shortcuts and the built-in guide read Ctrl / Alt, and a failed launch explains itself and leaves a log.
- **0.1.4** (Nov 5):
  - Dark mode: choose System, Light or Dark in **Settings › Appearance**. Built-in and custom themes all have a dark look; export and printing stay light.
- **0.1.3** (Nov 4): sidebar text is readable again when macOS is in dark mode.
- **0.1.2** (Nov 4): the standard macOS menus and shortcuts (Hide, Minimize, Zoom, Full Screen); clicking the Dock icon reopens a window after the last one was closed. Fixed some Chinese characters rendering with the wrong glyphs.
- **0.1.1** (Nov 3): first Windows x64 release, installed per user, keeping your notes on uninstall. Polished the Chinese and English interface and the built-in guide.

Full notes for each version are on [Releases](https://github.com/iuxt/otter/releases).

## License

The code is licensed under [MIT](LICENSE). Third-party code, fonts and assets are listed in [THIRD_PARTY.md](THIRD_PARTY.md).

The following are not covered by the MIT license and should be replaced in forks:

- The 67 Nucleo icons in `assets/icons/` are under a commercial Nucleo license. Do not extract or redistribute them on their own.
- The name "Otter" and the app icon.
