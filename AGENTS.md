# 开发约定（给 AI 助手和人）

先读 README.md 和 docs/ARCHITECTURE.md。本文件与 AGENTS.md 内容相同，修改时两份一起改。

## 当前重点：准备首次开源发布

接下来一段时间，重点是把仓库整理到可以公开：代码、示例库、文档和资源都只在这一份里维护。界面细节以代码里的 `Theme` token 和现有实现为准，不再另设设计参考文档；和代码对不上时，以代码为准。

## 产品原则

- 保持现有元素、顺序、行为、快捷键和文案；视觉使用现有 Theme 语义 token。
- 唯一的结构性偏离：侧栏沉在窗口底色上（无面板、无边框、无阴影），笔记是贴齐窗口上/右/下边的白色平面（无 gutter、圆角、边框、阴影）。

## 代码

- **不跑 rustfmt。** 代码是刻意的紧凑风格，新代码照周围代码的风格写，注释密度也一样。
- **文档引擎在 `crates/core`（`fdl_core`），不依赖 GPUI。** 模型、格式、编辑内核、文档库、导入和 Markdown 导出放这里，只能引用 core 里的模块；界面代码放根 crate。见 docs/ARCHITECTURE.md。
- **改文档结构只经过 `editor::Core`。** 顺序是：`checkpoint` → Core 方法 → `Editor::changed()`。新增结构性操作时，同时在 `fuzz_tests.rs` 的 `step` 里加一种随机操作。
- 能有子级的只有 `BlockKind::nests()` 的 block 和容器（引用、高亮块、分栏、列）。代码块里没有样式和行内对象。
- **DocxXML 写出的格式要稳定。** 改了读写逻辑，`crates/core/tests/fixtures/all-blocks.xml` 必须仍能原样往返。新增 block 类型时，把它的规范写法加进这个 fixture。
- **颜色用 `Theme::*` 语义 token**，其次是 `theme::craft` 色阶（`c(craft::N300)`）。只有实测值才写十六进制并注明出处。阴影用 `theme::shadow_*`，菜单外壳用 `ui::popover` / `ui::menu_row`。
- **新图标先找 Nucleo（UI Outline 18，和现有图标同一套）**，Nucleo 里没有合适的再自己画。自己画的在 SVG 开头注释写明「本项目绘制」。增删图标时同步 THIRD_PARTY.md 里的数量和清单：Nucleo 授权允许开源项目最多用 100 个。
- 改了 `vendor/` 的代码，同步更新 vendor/PATCHES.md。
- Meta 的新字段一律 `#[serde(default)]`。

## 文档库与 Git

- **文档 UUID 是磁盘路径的归属依据。** 根目录 `metadata.json` 保存标题、层级、排序和回收站状态。正文固定为 `Notes/<UUID>.xml`。重命名、移动和移入回收站只更新清单，正文与资源路径保持稳定。
- **本地资源由引用它的文档独占。** 图片和封面存入 `Images/<文档 UUID>/`，附件存入 `Files/<文档 UUID>/`，Excalidraw 图源存入 `Drawings/<文档 UUID>/`。DocxXML 资源路径相对于库根目录。跨文档粘贴、导入和创建副本时，复制原始文件到目标文档的目录，再写入目标路径。相同的归属规则适用于行内附件、表格中的资源和历史恢复。
- **Git 管理正文与资源版本。** `metadata.json` 和正文按普通 Git 文件提交，`Images/`、`Files/` 和 `Drawings/` 中的资源按 Git LFS 提交。工作区保留可直接打开的原始文件，Git 树保存 LFS 指针。提交、克隆和同步时检查正文的本地资源归属和文件完整性。
- **历史资源从对应 Git 提交的 LFS 对象读取。** 图片、附件和画板图源按该次提交中的指针读取。本地自动快照保存正文，临时预览和下载缓存放在 Git 忽略的 `.otter/`。禁止仅为保留历史在资源目录内生成 `history-*.excalidraw` 或其他重复文件。
- **运行时只支持当前文档库格式。** 打开、保存、克隆、同步和应用内 Git 历史统一使用 `manifest::VERSION`。改动文档库布局导致格式不兼容时递增版本，并更新示例库和测试。删除旧格式的读取分支、兼容别名和自动升级代码。已有库的迁移在用户明确授权后单独执行。

## 提交前

```sh
scripts/check.sh        # cargo test --release + clippy --all-targets 零警告
```

改了编辑内核时，多跑一些随机种子：`FDL_FUZZ_SEEDS=2000 cargo test --release random_edits`。

只移动代码、不改外观的重构，用 `tools/harness/compare.py` 对比改动前后的截图，必须完全一致（见 tools/harness/README.md）。

想每次提交自动检查：`git config core.hooksPath scripts/hooks`。

版本号记录在根目录 `VERSION`；用 `python3 scripts/version.py` 查询，用 `bump-major` / `bump-minor` / `bump-patch` 参数递增，并同步两个 `Cargo.toml` 和 `Cargo.lock`。未经用户明确要求，不创建提交。

发布新版本时，将 `VERSION` 和同步后的 Cargo 版本改动提交并推送到 `main`。`VERSION` 变动会触发 Release 工作流，打包成功后 Actions 给实际构建的提交创建 `v<版本号>` Git tag 并发布。已有 tag 不覆盖、不移动。详见 `docs/RELEASES.md`。

## 用户数据（绝对不要碰）

- 产品名 Otter，二进制 `otter`，默认文档库 `~/Documents/Otter`。新旧版本的文档库都是使用者的真实数据：不要提交进仓库，不要删改里面的文件。别的应用的进程和数据一律不碰，结束进程只能匹配本仓库自己编译出来的二进制。
- 本地预览版是 `dist-preview/Otter Preview.app`（名字带 Preview，免得和装好的应用混淆），用 `scripts/preview.sh` 启动或更新，用的也是默认文档库。
- `shared-mock/library` 由 `python3 shared-mock/guides/build.py <空目录>` 从 `shared-mock/guides/src/*.xml` 生成：改了指南就重新生成，并用 `FDL_ROUNDTRIP_DIR=<目录> cargo test --release library_round_trips -- --ignored` 确认能原样往返。指南只写已经实现的功能，标题不带 emoji 图标。
- 指南里的截图用 `shared-mock/guides/shots/shots.sh` 重拍（窗口会在屏幕中间浮一分钟左右，不抢焦点）；改了指南里展示的界面后记得重拍。
- 测试用的文档库一律放在临时目录，用 `OTTER_HOME` 指定。

## UI 脚本（tools/harness）

规则见 tools/harness/README.md，要点：

- 不用真实系统剪贴板，`key cmd-v` 只在 `clip` 之后用。
- 不用 `activate` 抢焦点。
- 不点这些：
  - 设置 › 文档库的「在访达中显示」，主页和文件夹页「…」里的「在访达中打开」；
  - 链接和「网页搜索」；
  - 打印；
  - 快速查看。
- 不用 `open` 命令。
- 选文件用 `pick`。

## 环境注意

- shell 是 zsh：没有匹配的通配符会直接报错，`--include=*.rs` 这类参数要加引号。
- `grep` 实际是 ugrep。
- macOS 的 `sed -i` 要写成 `sed -i ''`。
- 没有 `timeout` 命令。
