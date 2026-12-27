# 架构

Otter 是一个单进程 GPUI 应用（Rust，约 4 万行）。一篇文档在内存里是一棵 block 树（`model.rs`），在磁盘上是一份 DocxXML 文件（`docxml.rs`）。编辑器把这棵树画成一个虚拟化列表。

仓库是一个 Cargo workspace，分两个 crate：

- **`crates/core`（`fdl_core`，约 1 万行）**：文档引擎。包括模型、DocxXML、编辑内核和撤销、磁盘上的文档库、Markdown / HTML 导入和 Markdown 导出。它不依赖 GPUI，可以单独编译和测试（`cargo test -p fdl_core`），fuzzer 也在这里。
- **根 crate（`otter`）**：GPUI 应用，即窗口、视图、渲染、菜单和浮层。`main.rs` 把 `fdl_core` 的模块重新导出到 crate 根，`editor/mod.rs` 重新导出 `editor::core` 和 `editor::table_ops`，所以应用里仍然写 `crate::model`、`super::core`。

依赖只能从应用指向 core。core 里的模块只引用 core 里的模块。

文档库布局由共享清单的版本定义。`manifest.rs` 定义根目录 `metadata.json`（version 6，`notes` / `trash`），每篇文档都可以通过 `parentId` 组织子文档。`virtual_store.rs` 管理共享元数据、正文收录和回收站。正文固定在 `Notes/<UUID>.xml`。移动、重命名及移入回收站只更新清单。`assets.rs` 在粘贴和写入正文时将本地图片、附件和画板图源分别归入 `Images/<UUID>/`、`Files/<UUID>/` 和 `Drawings/<UUID>/`。本机状态单独保存。见 [FORMAT.md](FORMAT.md)。

`upgrade.rs` 中的 `ManifestUpgrade` 只负责用户确认的本地清单迁移。首次启动、切换文档库和直接启动共用检测和升级逻辑。写入时重新校验旧清单，写入 `metadata.json` 后备份原文件。Git 可以在升级后的工作区创建第一次提交，克隆、拉取和应用内历史仍按当前清单校验。

打开文档库时，`Store::open_library_at` 在存储布局就绪后，用 Store 写锁初始化缺失的本地 Git 仓库。`git.rs` 通过内嵌 libgit2 完成提交、历史、推送、克隆和快进拉取；`git/lfs.rs` 实现资源的 LFS 指针、对象缓存与 HTTP 传输，`git/transport.rs` 处理 SSH 私钥认证、LFS SSH 认证与按 URL 匹配的 CA 配置；`git_store.rs` 负责 Store 写锁和历史文档读取。打开文档库和同步 Git 时校验 `metadata.json` 的 `version` 字段。配置界面在 `src/git.rs`，变更列表与只读对比在 `src/git_panel.rs`（XML 按块保留格式，文本与源码按行）。Git 操作在后台执行，无需系统 Git / Git LFS。`src/git/auto_pull.rs` 为文档库维护一个定时器。下载期间编辑照常进行，应用远端版本前检查各窗口的编辑状态，并在 Store 写锁内重新核对 Git 配置、HEAD 和工作区。详见 [GIT.md](GIT.md)。

Git 变更页比较本地分支和远端跟踪引用，分别显示待推送、待拉取的提交数。刷新状态只获取 Git 对象和远端分支引用，拉取时才下载 LFS 对象和更新文档。远程文件列表与预览固定使用同一对提交，分叉时以共同祖先为基线。没有待拉取提交时，从当前分支 reflog 中读取 Otter 最近一次拉取的前后提交，手动和自动拉取共用这条路径。

`src/git/sync.rs` 管理跨窗口的手动推送、拉取和确认合并。传输期间只禁用冲突的 Git 操作，完成提示发到当前活动窗口。下载、合并计算和远端复核都在文件任务之外执行，最终写入前重新收集各窗口当前文档的基线。手动拉取在下载后记录暂存区和工作区的 Git 树，自动拉取使用下载前的快照。在快进目标或已确认的合并提交上先合并暂存的修改，再以原暂存区为基线合并未暂存的修改。快进时的草稿冲突复用「远程」页，确认后分支指向远端提交，草稿留在本地。写入前检查分支、配置和两棵本地树，沿用同一套备份和回滚逻辑。

手动拉取遇到分叉时，`git/merge.rs` 按文档 UUID、清单字段和 LFS 资源生成合并草稿，`git/merge/body.rs` 用规范序列化的顶层块做三方比较。`src/git_panel/merge.rs` 只在发起拉取的窗口创建合并草稿。如果下载结束前该窗口已关闭，则由当前活动窗口接手。合并提交期间，冲突选择和提交说明只读。最终确认后先复核资源和远端版本，生成尚未更新分支的双亲提交。再在 Store 写锁内核对本地分支、远端跟踪引用、配置和工作区，沿用拉取的写入与回滚路径。自动拉取只做快进。有草稿冲突时会更新远端跟踪引用，保留本地分支、暂存区和工作区，显示一次提示和侧栏橙点。手动拉取会按最新版本重新生成合并草稿。分叉时保留橙点，等用户确认合并提交。

全库提交历史在 `src/git_panel/history.rs`。分页固定到同一 HEAD，按拓扑和时间遍历可达提交，记录各页在 Git 遍历中的起点，跳过不支持的清单版本。每页 20 条，刷新发现 HEAD 改变后从首页重新加载。`git/changes.rs` 复用远程对比的两棵提交树来列出变更、读取正文和解析资源。完整版本由 Git 面板只读渲染，删除项从父提交读取。页面和文件预览共用可取消的后台任务，切换选择时丢弃过期结果。

```
main.rs ─ 窗口
  ├─ onboarding.rs  首次启动的引导页；选定文档库后，同一个窗口换成 Workspace
  └─ app.rs  Workspace（窗口根视图）
       ├─ store.rs        文档库：文档树 + metadata.json（见 FORMAT.md）           [core]
       ├─ sidebar / home / search / trash / tree / docmenu / docinfo / modes
       ├─ tabs.rs         主窗口的文档标签页
       └─ editor::Editor（view.rs）   当前文档
            └─ editor::Core（core.rs） 文档 + 选区 + 撤销栈                        [core]
```

## 分层

| 层 | 文件 | 职责 | 规则 |
|---|---|---|---|
| 模型 | `model.rs` | `Document` / `Block` / `BlockKind` / `RichText`（文本 + 样式 run）/ 行内对象 `Inline { kind, xml }` | 纯数据。`BlockKind::nests()` 决定哪些 block 能有子级 |
| 格式 | `docxml.rs` | DocxXML ⇄ `Document` | 未知元素原样保留为 `Raw`；行内对象保留原文、读入时解析一次类型；写出的格式稳定，见 FORMAT.md |
| 编辑内核 | `editor/core.rs`、`editor/table_ops.rs` | 所有改文档的操作：输入、删除、合并、缩进、转换、拖动、表格、折叠、行内对象、撤销 | 在 `fdl_core` 里，不碰 GPUI，能直接单测和 fuzz |
| 编辑视图 | `editor/view.rs` + 其余 `editor/*` | 键鼠事件 → Core 调用；浮层、菜单、各 block 的交互 | 改文档只经过 Core（下文） |
| 渲染 | `editor/render.rs`、`editor/text.rs` | block → GPUI 元素；`text.rs` 是自绘富文本元素 | 只读文档 |
| 应用 | `app.rs` 等顶层模块 | 侧栏、主页、搜索、回收站、文档树、导入导出、打印 | 通过 `Store` 读写磁盘 |

## 编辑流程

一次编辑的顺序是固定的：

1. 视图收到事件，调用 `core.checkpoint(kind)`。它记一个撤销快照，把 `generation` 加一，并置 `dirty`。连续输入（同一 block、相邻两次间隔不到 700ms）合成一步。
2. 调用 Core 的操作方法修改 `core.doc` / `core.sel`。
3. 按滚动意图通知编辑器：
   - 输入、导航等以光标为目标的操作调用 `Editor::changed()`，先 `core.reveal_caret()` 展开隐藏选区的标题或列表项，并请求滚动到光标；
   - 点击任务框、调整列宽等独立目标操作调用 `changed_preserving_viewport()`，保留光标/选区和视口。折叠若把光标移到了标题，仍用 `changed()` 显示迁移后的光标；
   - 两条路径有改动时都发 `EditorEvent::Changed`，同时刷新查找结果、斜杠菜单和 @ 面板。
4. `Workspace` 收到 `Changed` 后调用 `schedule_save`，500ms 后 `flush()` 写盘。写盘失败时改动保持未保存，顶栏显示错误，切换文档、新建、退出前会询问。保存失败对话框支持重试、重新载入磁盘内容、另存恢复副本；重新载入同时重置编辑器及同文档窗口的状态。退出检查所有窗口，处理单个冲突后重新检查，仍有冲突时不会退出。系统退出时因保存失败或文件任务繁忙而未写盘的正文存入本地应用数据目录的 `Otter/recovery/<文档库标识>/`，下次打开同一文档库时恢复为新文档，不覆盖磁盘原版。

创建文档和保存已有正文使用不同的入口。`Store::save_for_edit` 在复制资源前校验活动文档、磁盘正文和打开编辑器时记录的基线。后台目录树刷新不会清掉仍在使用的基线。同篇笔记的新窗口继承实时正文和未保存状态。批量导入 DocxXML 时，在最外层写入结束前按成功导入的源文件路径重写批次内的文档引用。

写入成功后 `Store::write_doc` 还会用旧正文在 `history/<id>/` 存一份版本快照。自动快照间隔至少 5 分钟，每篇文档保留 1–30 份，全库上限 200 MiB。单份超限时在写入和裁剪前返回错误。快照写入失败只记警告，不影响正文保存。恢复历史版本时，在同一写锁内检查编辑基线、备份当前正文并保存。有尚未落盘的编辑时，备份使用最新的内存正文。恢复成功后再按配额清理历史。

主窗口打开最近编辑的文档，没有文档时显示新建标签页。文档、主页和新建标签页均显示标签栏。标签页有独立的窗口内 ID。新建标签先显示最近编辑的文档，常规导航会在这个标签里打开所选文档。已打开的文档按文档 ID 去重。切换时先保存当前文档，后台标签保留 Core、阅读位置和磁盘正文基线。重新激活时重建编辑视图，正文仍匹配基线就沿用原 Core。若同一文档在兄弟窗口中打开，则沿用兄弟窗口的当前正文。兄弟窗口保存成功后也更新后台标签，切回去可以继续编辑最新版本。当前正文或历史预览背后的实时正文与保存内容一致时，同步清除未保存标记。保存时重写了资源路径的，同步更新仍持有原文的窗口。

保存内容与磁盘正文相同时，不替换正文，也不更新修改时间、索引和历史。共享清单 `metadata.json` 只在内容变化时原子替换。清单缺失、无法读取或校验失败时，文档库报告错误并停止写入。

单篇笔记的版本历史先显示本地快照，再从后台合并 Git 版本。关闭抽屉后停止查询，结果到达时保留已选版本。

版本历史的界面沿用 Google Docs / 飞书那一套：抽屉在右、正文就地变成所选快照的只读预览、改动是可关掉的高亮层。为此 `Workspace` 多一个 `preview: Option<Preview>`，它持有当前文档的完整 `Core`（文档、光标、选区、撤销栈），返回时整体放回去；兄弟窗口编辑时更新这份 Core，屏幕上的历史正文保持不变。预览期间 `flush`、`schedule_save`、`sync_document` 全部短路：编辑器里装的是历史正文，写盘或同步给兄弟窗口都会把它当成当前文档。

回收站文档的子级可以从正文末尾逐层打开。正文通过 `Store::load_trash` 只读加载，不建立编辑冲突基线。`trash_document` 在应用层阻止保存、同步和切换编辑模式，存储层也拒绝保存回收站正文。历史抽屉复用普通文章的实现，本地快照按文章状态从 `history/` 或 `history-trash/` 读取，Git 历史仍按 UUID 查询；恢复文章后重新打开可编辑正文。

`changes.rs` 按块做 LCS，给历史预览中的新增和改写块上色。`diff.rs` 按行做 LCS，历史抽屉在后台计算并缓存当前页及所选版本的 `+N 行 −M 行`。Git 变更在后台用 libgit2 对比完整文本和源码，返回新增、删除、前后各最多 3 行上下文及其原始编号。XML 正文先将规范化的顶层块映射为编号，再使用同一算法比较，保留格式并识别纯样式变更，使用 `git_panel/block.rs` 的只读渲染器以正常字号显示。规则见 FORMAT.md。

Core 的不变量由 `crates/core/src/editor/fuzz_tests.rs` 在每一步随机编辑后检查：

- 选区落在可见的光标停靠点上，两端在同一作用域（同一单元格或正文）；
- block id 唯一，run 不越界、不重叠；行内对象的 run 里只有 U+FFFC；
- 分栏比例和为 1，表格的合并格不重叠；
- 只有 `nests()` 的 block 和容器（引用、高亮块、分栏、列）有子级；
- 代码块里没有样式和行内对象；
- 存盘再读回结果不变；
- 撤销到底再重做到头，回到同一状态。

### 直接修改的例外

结构性修改（增删、移动 block，合并、拆分文本）全部在 Core 里。少数**只改单个 block 属性**的地方仍在视图模块里通过 `core.block_mut(id)` 直接写，前后同样是 `checkpoint` / `changed`：

- 图片尺寸、裁剪、描述（`image.rs`）
- 倒计时设置（`countdown.rs`）
- 代码块名称（`caption.rs`）
- 图标、封面（`cover.rs`）
- 标题重命名（`view.rs`）
- 若干勾选、折叠切换（`view.rs`、`render.rs`）

它们不改树结构，所以不会破坏上面的不变量。新增的结构性操作一律写进 Core，并在 fuzzer 的 `step` 里加一种随机操作。

## 撤销

- 每一步是整篇 `Document` 的快照（`Snapshot`），存在 `VecDeque` 里。上限是 500 步，并且约 256MB；文档再长也至少保留 20 步。
- 文档图标和折叠状态不进历史：撤销和重做时，`keep_outside_history` 保留它们当前的值。
- `generation` 在每次改动（包括折叠）时递增。渲染缓存、目录、字数统计都靠它判断是否需要重算。

原生文档中，图片本身和块手柄都可以开始拖动。左右放置由 `Core::move_image_beside` 把图片组合进现有的 `Grid` / `Column`，上下放置仍走 `move_blocks`；同一行的独立图片重排时保留列宽，列中已有多张图片时只在目标图片处嵌套分栏。空列和只剩一列的分栏由 `normalize` 收拢。图片分栏在窄容器内保持横排，图片按列宽等比缩小。

快照方案简单可靠，代价是长文档每一步要复制整篇。百万字文档的历史实测中，输入同步帧处理 p50 为 5.06ms；这不包含屏幕呈现延迟，测试版本和口径见 README。

## 渲染与虚拟化

- 页面是一个 GPUI `List`。条目依次是：标题区（`Item::Header`）、每个可见的顶层 block、`Item::Below`（引用列表）。
- 文本、标题、列表这类 block 的子级各自成一行（`flattens`）。容器类 block 的子级画在容器那一行里面。
- `sync_items` 给每一行算一个 key，即 `hash_block`。它和上一帧的 key 比较，只 `splice` 前后缀之外变化的区间，所以只有变化的行重新测量高度。
- `hash_block` 对文本只取长度。原因：列表每帧都会重新测量可见行，同长度的修改（比如对整段 ⌘B）最多让屏幕外某一行的缓存高度暂时过期。对文本本身做哈希，在百万字文档上每次按键要多花约 3ms。实测记录在 `render.rs` 的注释里。
- 滚动条用 vendor GPUI 新增的 `ListState::estimated_scroll_metrics`：没量过的行按平均行高估算（见 vendor/PATCHES.md）。
- 根级普通文本、列表和任务项中，连续输入或删除字母数字只更新该条目的 key；只有 generation 连续且布局、链接和其他行状态都未变时才走此路径。结构性操作仍重建条目、目录及公式编号。
- 百行以上表格先测量完整行高，之后只构造可见行及少量预取行；固定表头、跨行单元格和待显示的光标目标仍参与布局。编辑、列宽、图片和主题变化会使测量失效。
- 长代码只绘制可见硬行及行号。GPUI 对带显式行顶坐标的文本使用实际行界限裁剪，避免屏幕外行创建覆盖整段的绘制层。

## 画板

`src/editor/drawing.rs` 在文档窗口内用 GPUI 绘制画布。打开画板时读取 `.excalidraw` 场景，拖动、绘制和画板内撤销都留在草稿里。保存时在后台生成图源和计算预览尺寸，检查原块或插入位置仍有效，再写入图源。新画板分配 UUID，后续保存检查磁盘图源自打开或上次保存以来是否有变化，然后原子覆盖同一路径。 `Core::insert_drawing` / `replace_drawing` 更新文档的画板块。正文和历史可见时在后台将图源渲染成内存像素，共用文档图片缓存。正文快照只记录画板引用，已保存的旧图通过 Git 历史直接读 LFS 对象。 `drawing_ui.rs` 把 Excalidraw 的工具顺序、底部控制区和上下文属性面板接到同一份草稿。画板可在原地保存，随后继续修改已经插入的块。

`drawing_edit.rs` 统一处理选区、附属文字和画框成员的变换、引用重映射、剪贴板与本地素材库。`drawing_commands.rs` 处理精确属性输入、辅助工具与流程图快捷操作；预览和提交复用相同场景操作。完整操作见 [DRAWING.md](DRAWING.md)。

`drawing_scene.rs` 在 Excalidraw 的相对点坐标和 Rust 渲染器的画布坐标间转换。导入时保留原始场景字段，导出时把修改合进去；同时读写 PNG/SVG 内嵌图源和 `.excalidrawlib` 素材库。手绘渲染和几何复用 `vendor/gpui-excalidraw` 的 Rust 代码。

## 内存与缓存

- 文档图片使用共享缓存，保护各窗口仍在显示的图片。离屏解码缓存超过 64 MiB 时优先淘汰最久未使用的项，其余离屏项在 30 秒后回收；每 2 秒检查一次，同时清理 GPU 图集。最多并发解码两张图片，已失效的排队请求跳过解码。原图不降采样，动图仍保留原有解码与播放方式。
- 已指定宽高的图片在进入实际可见绘制区域后才开始加载。
- 全文搜索的纯文本通过 `Arc<str>` 在解析缓存、窗口列表和文件历史间共享。切换文档前保存成功、且没有其他窗口使用旧文档时，释放旧文档的完整 XML 冲突检测基线；重新打开时重新建立基线。
- 搜索结果使用虚拟列表；不超过 100 条时完整测量以保持精确滚动条，更多结果只测量可见行。弹窗内复用规范化文本、命中索引和当前查询的结果摘要。追加查询字符时只在上次命中的文档中筛选，缩短查询或文档库变化时重新筛选全库。未缓存的正文合计达到 2 MiB 且至少有两篇时，最多用 4 个线程并行转小写。关闭搜索后释放缓存。
- 本机解析缓存由完整快照和逐文档增量组成；累计 64 个增量文件或删除文档后合并。增量携带快照 generation，合并后残留的旧增量不会覆盖新快照；加载正文前仍核对文件时间和大小。
- 编辑器为长文本保留最多约 64 MiB 的排版数据，并保留对应的原生行缓存，使滚动、光标闪烁和局部输入可以复用排版；切换文档后随编辑器释放。
- Metal / DirectX 的路径中间纹理按需创建，在后续无路径帧中回收。Apple GPU 的多重采样使用片上内存，保持抗锯齿采样数不变。

## 模块地图

文档引擎（`crates/core/src/`）：

| 模块 | 内容 |
|---|---|
| `model.rs` | 文档模型，包括行内对象类型、`display_title` |
| `docxml.rs` | DocxXML 解析与序列化；`to_inline` 构造行内对象 |
| `store.rs` | 文档库读写、索引恢复、回收站、设置；`image_path` |
| `paste.rs` | HTML / Markdown → block（粘贴和导入共用） |
| `markdown.rs` | 导入和导出 Markdown |
| `lang.rs` | 代码语言表 |
| `palette.rs` | 文字色、背景色、高亮块色板（RGBA，不依赖 GPUI；`theme.rs` 转成 GPUI 颜色） |
| `time.rs` | 日期换算、按目标日期应用系统时区规则（含夏令时）、当前时间 |
| `editor/core.rs` | 编辑内核 |
| `editor/table_ops.rs` | 表格操作和单元格选区（`CellSel`） |
| `editor/fuzz_tests.rs` | 随机编辑 fuzzer |
| `versions.rs` | 正文版本快照：目录即索引、节流、配额、回收站联动 |
| `diff.rs` | 版本历史的按行 LCS，以及 Git 的完整文本、源码和富文本差异 |
| `changes.rs` | 版本间的块级 LCS：哪些块是新加的、哪些被改写，用来给快照上色 |

应用顶层（`src/`）：

| 模块 | 内容 |
|---|---|
| `updates.rs` / `updates/release.rs` | 关于页手动检查更新、跨窗口共享进度、GitHub Release 筛选与下载校验 |
| `updates/sparkle.rs` / `updates/sparkle.m` | macOS 打包版在主线程调用 Sparkle，签名验证后检查所有窗口的保存状态，再安装并重启 |
| `main.rs` | 入口；`FDL_SCRIPT` 脚本模式（仅 `devtools` 特性）；重新导出 `fdl_core` 的模块 |
| `app.rs` | `Workspace`：两栏窗口、打开 / 新建 / 保存 / 删除、保存状态、提醒调度 |
| `html.rs` / `printing.rs` / `transfer.rs` | 导出 HTML / PDF、打印、导入导出的界面 |
| `clipboard.rs` | 系统剪贴板的 HTML 读取，以及脚本模式的模拟剪贴板 |
| `sidebar.rs` / `tree.rs` | 左栏与文档树（子文档、移动到） |
| `home.rs` / `trash.rs` | 主页、回收站 |
| `search.rs` | 搜索弹窗、高级搜索 |
| `docmenu.rs` / `docinfo.rs` / `modes.rs` | 「…」菜单、文档信息、编辑 / 阅读切换和快捷键面板 |
| `theme.rs` | 设计 token：`craft` 色阶、语义颜色 `Theme::*`、命名颜色的显示色、阴影 `shadow_*`、字阶、笔记面板尺寸 |
| `ui.rs` / `input.rs` | 共用小部件（菜单外壳、菜单行、白色药丸按钮、提示、Toast）、单行输入框 |
| `highlight.rs` | 代码高亮 |
| `assets.rs` | 编进二进制的图标、字体、封面图库 |
| `devtools.rs` | 脚本驱动，只在 `--features devtools` 构建里编入（见 tools/harness/README.md） |
| `history.rs` | 版本历史抽屉：按天分组的列表、正文就地只读预览、显示改动、命名版本、恢复 / 另存 / 删除 |

编辑器（`src/editor/`）：

| 模块 | 内容 |
|---|---|
| `view.rs` | `Editor` 实体：状态、键鼠处理、`changed()` |
| `keymap.rs` / `menus.rs` | 快捷键绑定、斜杠菜单和转换菜单的数据 |
| `render.rs` / `text.rs` | 页面渲染、富文本元素 |
| `overlays.rs` | 手柄、斜杠 / + 菜单、块菜单、浮动工具栏 |
| `drag.rs` / `gap.rs` | 拖动 block、点击 block 间隙 |
| `table.rs` / `grid.rs` | 表格（界面部分；操作在 core 的 `table_ops.rs`）、分栏 |
| `image.rs` / `file.rs` / `cover.rs` | 图片、视频或文件、图标与封面 |
| `math.rs` | 公式（katex-rs 生成 HTML，再自行排版） |
| `link.rs` / `links.rs` | 链接面板与卡片；@文档 与引用列表 |
| `button.rs` / `countdown.rs` / `reminder.rs` / `subpages.rs` | 按钮、倒计时、日期提醒、子页面列表 |
| `emoji.rs` / `emoji_picker.rs` | 表情数据与面板 |
| `catalogue.rs` / `find.rs` / `reading.rs` / `scrollbar.rs` / `caption.rs` | 目录、查找替换、阅读模式与信息行、滚动条、代码块名和图片描述 |

## 界面语言

界面支持简体中文、英文、日文、韩文、西班牙文、法文与阿拉伯文（`settings::Lang`），偏好保存在 `Preferences::language`；旧文件没有这个字段时由 `Preferences::english` 决定，`english` 仍然写出，让旧版本把其他语言显示成英文。静态文案使用 `settings::text` / `label` 的统一映射，成对文案使用 `settings::tr`，带参数的文案使用 `localized_format!`。菜单表保留稳定的原始标签，在显示时翻译；搜索同时匹配英文标签与原有关键词。输入框保留原始 placeholder，在渲染时翻译，切换语言时刷新所有窗口。阿拉伯文目前只翻译文案，界面仍按从左到右排布，没有做 RTL 镜像。

中文原文是翻译键：日文、韩文、西班牙文、法文、阿拉伯文分别在 `src/l10n/ja.rs`、`ko.rs`、`es.rs`、`fr.rs`、`ar.rs` 里按中文查表，`tr`、`text` / `label` 和 `localized_format!` 都先查它，表里没有的显示英文，所以新增中文文案不需要同时写这些语言。`localized_format!` 的译文模板从格式化好的中文里读回参数再填入（`l10n::refill`），调用处不用改。不经过宏、要指定语言的地方（日期提醒的测试）用 `settings::localized`。`settings::english()` 的意思是“不是中文”。`python3 tools/l10n/keys.py --missing ja`（或 `ko`、`es`、`fr`、`ar`）列出该语言表还缺的键；`l10n` 的测试检查表里的键都还在源码中、模板占位符都来自中文原文。

用户标题、正文、附件名和已保存的按钮文字不作为翻译键；只有空标题等界面默认值随语言变化。Core 的存储诊断在应用层用已知模板翻译，保留路径、文档 ID 和系统错误原文，文档引擎不依赖界面语言。语言回归检查覆盖界面翻译键、菜单表、日期提醒，以及用户内容和诊断参数的保留。

## 文档层级与文件操作撤销

文档通过 `Meta::parent` 指向父文档。Core 的 `document_tree.rs` 负责层级校验和同级排序。`sidebar_drag.rs` 和 `file_drop.rs` 处理库内拖动与外部文件导入，`tree.rs` 把当前文档的直属子项传给编辑器。删除、恢复和对应的撤销重做以一次清单更新处理整组文档。

新建、复制、重命名、移动、删除和恢复的撤销与文档正文撤销分开。存储层在写锁内记录实际成功的文件操作，避免将其他实例的变化纳入当前操作；异步拖拽落盘后用实际记录替换预览记录。撤销前检查文件状态和层级，正文读自当前磁盘，不恢复旧正文快照。管理操作修改标题时同步修正编辑器及其历史快照中的光标边界。
