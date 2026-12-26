//! Git changes, commit history and read-only text / formatted block comparisons.
mod block;
mod text;
mod history;
mod merge;
pub(super) use merge::MergeReview;
#[cfg(feature = "devtools")]
pub(crate) use merge::check_merge_windows;
pub(super) use history::GitHistory;

use crate::{app::{View, Workspace}, git::{Action, GitPanel, GitView, SyncAction}, model::{Block, BlockId}, settings::tr, theme::{self, Theme}, ui::{self, TipExt}};
use fdl_core::{diff::{DiffChange, Kind}, git::{Change, ChangePreview, LibraryRepo, MANIFEST, CommitRange, SourceDiff, Status}, manifest::NOTES, store::{DRAWING, FILES, IMAGE, ManifestUpgrade}};
use gpui::{prelude::FluentBuilder, *};
use std::{cell::Cell, collections::{BTreeMap, HashMap}, rc::Rc, sync::Arc};

type EquationNumbers = HashMap<BlockId, u32>;

pub(super) struct GitPreview {
    from_index: bool, binary: bool, drawing: Option<[Option<String>; 2]>, text: DiffRows, source: Option<XmlRows<DiffRows>>, formatted: Option<DiffRows>,
}

enum XmlRows<T> {
    Pending(Arc<SourceDiff>),
    Ready(T),
}

struct DiffRows {
    rows: Rc<Vec<DiffRow>>, state: ListState, counts: (usize, usize), number_width: Pixels, eqnos: Rc<EquationNumbers>,
    horizontal: Rc<LineScroll>,
}

#[derive(Default)]
struct LineScroll {
    width: Cell<Pixels>, handle: ScrollHandle, bar: Rc<crate::editor::Scrollbar>,
}

fn horizontal_bar(handle: &ScrollHandle, bar: &Rc<crate::editor::Scrollbar>) -> impl IntoElement {
    crate::editor::table_scrollbar(handle.clone(), bar.clone()).absolute().left_0().right_0().bottom_0().h(px(12.))
}

struct DiffRow { kind: Kind, number: usize, content: DiffContent }

enum DiffContent { Text(SharedString), Block(Box<Block>) }

struct GitPreviewData {
    from_index: bool, binary: bool, drawing: Option<[Option<String>; 2]>, text: Vec<DiffRow>, source: Option<XmlRows<Vec<DiffRow>>>,
    formatted: Option<Vec<DiffRow>>, eqnos: EquationNumbers,
}

fn text_rows(lines: Vec<DiffChange<String>>) -> Vec<DiffRow> {
    lines.into_iter().map(|DiffChange { kind, number, content }| {
        DiffRow { kind, number, content: DiffContent::Text(content.into()) }
    }).collect()
}

impl GitPreviewData {
    fn new(preview: ChangePreview) -> anyhow::Result<Self> {
        let mut eqnos = EquationNumbers::new();
        let formatted: Option<Vec<_>> = preview.formatted.map(|diff| {
            eqnos = crate::editor::equation_numbers(&diff.old);
            eqnos.extend(crate::editor::equation_numbers(&diff.new));
            diff.into_rows().map(|DiffChange { kind, number, content }| {
                DiffRow { kind, number, content: DiffContent::Block(Box::new(content)) }
            }).collect()
        });
        // An empty body needs the exact source result for the formatting-only hint.
        let source = match preview.source {
            Some(s) if formatted.as_ref().is_none_or(Vec::is_empty) && preview.lines.is_empty() => Some(XmlRows::Ready(text_rows(s.lines()?))),
            Some(s) => Some(XmlRows::Pending(Arc::new(s))),
            None => None,
        };
        Ok(Self { from_index: preview.from_index, binary: preview.binary, drawing: preview.drawing, text: text_rows(preview.lines), source, formatted, eqnos })
    }
}

impl GitPreview {
    fn new(data: GitPreviewData) -> Self {
        Self { from_index: data.from_index, binary: data.binary, drawing: data.drawing, text: DiffRows::new(data.text, Default::default()),
            source: data.source.map(|s| match s {
                XmlRows::Pending(s) => XmlRows::Pending(s),
                XmlRows::Ready(rows) => XmlRows::Ready(DiffRows::new(rows, Default::default())),
            }),
            formatted: data.formatted.map(|rows| DiffRows::new(rows, data.eqnos)) }
    }
}

impl DiffRows {
    fn new(rows: Vec<DiffRow>, eqnos: EquationNumbers) -> Self {
        let (added, removed, max_number) = rows.iter().fold((0, 0, 0), |(added, removed, max_number), row| {
            (added + usize::from(row.kind == Kind::Added), removed + usize::from(row.kind == Kind::Removed), max_number.max(row.number))
        });
        let counts = (added, removed);
        let extra_digits = max_number.max(1).ilog10().saturating_sub(3);
        let number_width = px(42. + 8. * extra_digits as f32);
        let state = ListState::new(rows.len(), ListAlignment::Top, px(100.));
        Self { rows: Rc::new(rows), state, counts, number_width, eqnos: Rc::new(eqnos), horizontal: Default::default() }
    }

    fn render(&self) -> impl IntoElement {
        let rows = self.rows.clone(); let eqnos = self.eqnos.clone();
        let number_width = self.number_width;
        let scroll = self.horizontal.clone();
        let items = list(self.state.clone(), move |i, _, _| rows[i].render(number_width, &eqnos, &scroll)).h_full().pb(px(20.));
        if self.rows.first().is_none_or(|row| matches!(row.content, DiffContent::Block(_))) {
            return scrolling_list(&self.state, items.w_full())
        }
        let scroll = &self.horizontal;
        let lines = div().id("git-diff-lines").size_full().overflow_x_scroll().track_scroll(&scroll.handle)
            .child(items.min_w_full().w(scroll.width.get()));
        scrolling_list(&self.state, lines).relative().child(horizontal_bar(&scroll.handle, &scroll.bar))
    }
}

fn scrolling_list(state: &ListState, content: impl IntoElement) -> Div {
    let state = state.clone();
    // Refreshes can reset all measured heights while retaining a deep scroll
    // position. Capture the offset after layout and before GPUI handles the wheel.
    let offset = Rc::new(Cell::new((px(0.), ListOffset::default())));
    let (measured, scroll) = (offset.clone(), state.clone());
    div().flex_1().min_h_0().child(content)
        .on_children_prepainted(move |_, _, _| measured.set((scroll.estimated_scroll_metrics().0, scroll.logical_scroll_top())))
        .on_scroll_wheel(move |event, window, cx| {
            let delta = event.delta.pixel_delta(px(20.));
            let (y, top) = offset.get();
            // GPUI's list has already applied the vertical component of the swipe.
            // Keep the exact top row while the horizontal scroller handles it.
            if delta.x.abs() > delta.y.abs() {
                state.scroll_to(top);
            } else {
                // Unmeasured rows have no exact height yet; large swipes and
                // returning to the top after a resize still need to reach them.
                let y = (y - delta.y).max(px(0.));
                state.scroll_to_estimated_offset(y);
                offset.set((y, state.logical_scroll_top()));
            }
            cx.stop_propagation(); window.refresh();
        })
}

impl DiffRow {
    fn render(&self, number_width: Pixels, eqnos: &EquationNumbers, scroll: &Rc<LineScroll>) -> AnyElement {
        let (mark, bg, fg) = match self.kind {
            Kind::Added => ("+", Theme::diff_added_bg(), Theme::diff_added()),
            Kind::Removed => ("−", Theme::diff_removed_bg(), Theme::danger()),
            Kind::Same => ("", transparent_black(), Theme::text()),
        };
        let gutter = div().flex_none().flex().text_size(px(12.)).line_height(px(25.)).font_family(theme::MONO_FONT)
            .child(number(self.number, number_width)).child(div().w(px(22.)).text_color(fg).child(mark));
        let row = div().w_full().flex().items_start().bg(bg);
        match &self.content {
            DiffContent::Block(block) => row.py(px(8.)).child(gutter)
                .child(div().flex_1().min_w_0().pr(px(18.)).overflow_hidden().child(block::formatted_block(block, eqnos))).into_any_element(),
            DiffContent::Text(text) => {
                let scroll = scroll.clone();
                let x = scroll.handle.offset().x;
                // Keep the gutter fixed. Grow the shared scroll range as the virtual
                // list measures lines, without shaping the entire file up front.
                row.min_h(px(25.)).text_size(px(12.)).line_height(px(25.)).font_family(theme::MONO_FONT)
                    .child(gutter.relative().left(-x))
                    .child(div().relative().left(-x).flex_1().min_w_0().overflow_hidden().flex()
                        .child(div().relative().left(x).flex_none().pr(px(18.)).whitespace_nowrap().text_color(Theme::text()).child(text.clone()))
                        .on_children_prepainted(move |bounds, window, _| {
                            let width = number_width + px(22.) + bounds[0].size.width;
                            if width > scroll.width.get() {
                                scroll.width.set(width);
                                window.on_next_frame(|window, _| window.refresh());
                            }
                        })).into_any_element()
            }
        }
    }
}

// Resolve names once per document. Siblings may even have identical titles,
// so number remaining ties in UUID order without exposing file names.
fn document_labels(changes: &[Change]) -> HashMap<&str, String> {
    let docs: BTreeMap<_, _> = changes.iter().filter(|c| !c.auto_restore).filter_map(|c| c.document.as_deref())
        .map(|doc| (doc.id.as_str(), doc)).collect();
    let mut counts = HashMap::new();
    for doc in docs.values() { *counts.entry(crate::settings::display_title(&doc.title)).or_insert(0) += 1; }
    let mut groups = BTreeMap::<String, Vec<&str>>::new();
    for (id, doc) in docs {
        let title = crate::settings::display_title(&doc.title);
        let name = if counts[&title] > 1 {
            doc.parents.iter().map(|p| crate::settings::display_title(p)).chain([title]).collect::<Vec<_>>().join(" › ")
        } else { title };
        groups.entry(name).or_default().push(id);
    }
    let mut names = HashMap::new();
    for (name, ids) in &groups {
        if ids.len() == 1 { names.insert(ids[0], name.clone()); continue }
        let mut number = 0;
        for id in ids {
            // A real title may already end in "(1)".
            let label = loop {
                number += 1;
                let label = format!("{name} ({number})");
                if !groups.contains_key(&label) { break label }
            };
            names.insert(*id, label);
        }
    }
    names
}

// Keep paths for Git operations. Number resources within each document so
// multiple changed boards or attachments remain distinguishable without UUIDs.
fn labels(changes: &[Change]) -> impl Iterator<Item = (&Change, String, String)> {
    let names = document_labels(changes);
    let mut numbers = HashMap::new();
    changes.iter().filter(|c| !c.auto_restore).map(move |change| {
        let path = change.path.as_str();
        let dir = path.split('/').next().unwrap_or_default();
        let kind = match dir {
            DRAWING => tr("画板", "Drawing"),
            IMAGE => tr("图片", "Image"),
            FILES => tr("附件", "Attachment"),
            NOTES => "DocxXML",
            MANIFEST => tr("文档库清单", "Library manifest"),
            _ if ManifestUpgrade::is_previous(path) => tr("旧版文档库清单", "Previous library manifest"),
            ".gitattributes" => tr("Git 属性", "Git attributes"),
            ".gitignore" => tr("Git 忽略规则", "Git ignore rules"),
            _ => tr("文件", "File"),
        };
        let detail = if matches!(dir, DRAWING | IMAGE | FILES) {
            let n = numbers.entry((dir, change.document.as_ref().map(|d| d.id.as_str()))).or_insert(0);
            *n += 1;
            format!("{kind} {n}")
        } else { kind.to_string() };
        match &change.document {
            Some(doc) => (change, names[doc.id.as_str()].clone(), detail),
            None => (change, detail, tr("文档库", "Library").to_string()),
        }
    })
}

fn drawing_comparison(sides: &[Option<String>; 2], labels: [&'static str; 2]) -> impl IntoElement {
    let mut cards = div().w_full().flex().flex_wrap().gap(px(14.));
    for (i, source) in sides.iter().enumerate() {
        let Some(source) = source else { continue };
        let (fg, bg) = if i == 0 {
            (Theme::danger(), Theme::diff_removed_bg())
        } else {
            (Theme::diff_added(), Theme::diff_added_bg())
        };
        let image = crate::editor::image::git_drawing_picture(source, "", 900.)
            .with_fallback(|| empty(tr("无法加载画板预览", "Drawing preview unavailable")).into_any_element());
        let height = div().w_full().min_h(px(180.)).max_h(px(480.))
            .map(|mut d| { d.style().aspect_ratio = Some(1.25); d });
        let canvas = div().relative().w_full().child(height)
            .child(div().absolute().inset(px(12.)).child(image.absolute().inset_0().min_w_0().min_h_0()));
        cards = cards.child(div().flex_grow().flex_shrink().flex_basis(px(280.)).min_w_0().rounded(px(8.)).overflow_hidden()
            .border_1().border_color(Theme::line_border())
            .child(div().px(px(14.)).py(px(9.)).bg(bg).text_size(px(13.)).text_color(fg).child(labels[i]))
            .child(canvas));
    }
    div().id("git-drawing-comparison").flex_1().min_h_0().overflow_y_scroll().px(px(18.)).pb(px(20.)).child(cards)
}

// Lay out five rows together so fractional line heights round at the same
// positions as in the original continuous list, including on Retina displays.
const FILES_PER_ITEM: usize = 5;

struct FileRow { change: Change, title: String, detail: String, name: String }

fn file_rows(changes: &[Change]) -> impl Iterator<Item = FileRow> {
    labels(changes).map(|(change, title, detail)| {
        let name = format!("{title} · {detail}");
        FileRow { change: change.clone(), title, detail, name }
    })
}

pub(super) struct GitFiles {
    lang: crate::settings::Lang, rows: Vec<FileRow>, by_path: HashMap<String, usize>, staged: usize, unstaged: bool,
}

impl GitFiles {
    pub(super) fn new(changes: Option<&[Change]>) -> Rc<Self> {
        let mut files = Self { lang: crate::settings::lang(), rows: vec![], by_path: HashMap::new(), staged: 0, unstaged: false };
        if let Some(changes) = changes {
            for row in file_rows(changes) {
                files.staged += usize::from(row.change.staged);
                files.unstaged |= row.change.unstaged;
                files.by_path.insert(row.change.path.clone(), files.rows.len());
                files.rows.push(row);
            }
        }
        Rc::new(files)
    }

    fn name(&self, path: &str) -> Option<String> {
        self.by_path.get(path).map(|&i| self.rows[i].name.clone())
    }
}

impl GitPanel {
    pub(super) fn set_status(&mut self, status: Option<Status>) {
        self.status = status;
        self.check_merge();
        if self.view == GitView::Remote && self.status.as_ref().is_none_or(|s| s.remote.is_empty()) { self.switch_git_view(GitView::Local); }
        else { self.rebuild_git_files(); }
    }

    pub(super) fn range(&self) -> Option<CommitRange> {
        self.status.as_ref()?.remote_diff.as_ref().map(|d| d.range)
    }

    pub(super) fn switch_git_view(&mut self, view: GitView) {
        if self.view == view { return }
        if self.view == GitView::Remote || view == GitView::Remote { std::mem::swap(&mut self.selected, &mut self.other_selected); }
        self.view = view;
        self.file_scroll = ListState::new(0, ListAlignment::Top, px(0.));
        self.rebuild_git_files();
    }

    pub(super) fn rebuild_git_files(&mut self) {
        let changes = self.status.as_ref().and_then(|s| if self.view == GitView::Remote {
            s.remote_diff.as_ref().map(|d| d.changes.as_slice())
        } else { Some(s.changes.as_slice()) });
        self.files = GitFiles::new(changes);
        let top = self.file_scroll.logical_scroll_top();
        self.file_scroll.reset(self.files.rows.len().div_ceil(FILES_PER_ITEM));
        self.file_scroll.scroll_to(top);
    }

    pub(super) fn clear_preview(&mut self) {
        // Dropping the task cancels queued work. The lock bounds synchronous
        // Git/diff work already in progress to one job per panel.
        self.preview_task = None;
        // Only the panel owns a strong reference. Replacing it invalidates all workers.
        self.request = Arc::new(());
        self.preview = None;
        self.history.revision = None;
        self.loading = false;
        self.source = false;
    }
}

impl Workspace {
    pub(crate) fn git_change_label(&self, path: &str) -> String {
        self.git.as_ref().and_then(|p| p.files.name(path)).unwrap_or_else(|| tr("文件", "File").to_string())
    }

    pub(crate) fn open_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.init_git_panel(cx);
        self.show_view(View::Git, cx);
        if crate::git::pull_pending(cx) && let Some(p) = &mut self.git { p.switch_git_view(GitView::Remote); }
        self.git_action(Action::Refresh { report_error: false }, window, cx);
    }

    pub(super) fn reload_git_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.git else { return };
        p.clear_preview();
        if self.view != View::Git || (p.view == GitView::Remote && p.merge.is_some()) { return }
        if p.view == GitView::History { return self.resume_git_history(window, cx) }
        let rows = &p.files.rows;
        let path = p.selected.take().filter(|path| p.files.by_path.contains_key(path)).or_else(|| {
            rows.iter().find(|r| r.change.path.ends_with(".xml") || r.change.path.ends_with(".md"))
                .or_else(|| rows.first()).map(|r| r.change.path.clone())
        });
        if let Some(path) = path { self.select_git_change(path, window, cx); }
        cx.notify();
    }

    pub(crate) fn select_git_change(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        self.init_git_panel(cx);
        let p = self.git.as_mut().unwrap();
        if !p.files.by_path.contains_key(&path) { return }
        let range = if p.view == GitView::Remote { p.range() } else { None };
        p.selected = Some(path.clone());
        self.load_git_preview(range, path, false, window, cx);
    }

    fn load_git_preview(&mut self, range: Option<CommitRange>, path: String, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.git else { return };
        p.clear_preview();
        let request = Arc::downgrade(&p.request);
        let lock = p.preview_lock.clone();
        let pending = request.clone();
        p.loading = true;
        let root = self.store.library_root();
        let task = cx.background_executor().spawn(async move {
            let _guard = lock.lock().await;
            let current = || pending.strong_count() != 0;
            LibraryRepo::open(&root).and_then(|r| {
                if full && let Some(range) = range {
                    return r.revision_file(range, &path, current).map(history::Preview::revision)
                }
                let preview = match range {
                    Some(range) => r.range_preview_while(range, &path, current),
                    None => r.change_preview_while(&path, current),
                }?;
                GitPreviewData::new(preview).map(history::Preview::Diff)
            }).map_err(|e| format!("{e:#}"))
        });
        p.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |w, cx| {
                let Some(p) = w.git.as_mut().filter(|_| request.strong_count() != 0) else { return };
                p.loading = false;
                match result {
                    Ok(history::Preview::Diff(preview)) => p.preview = Some(GitPreview::new(preview)),
                    Ok(history::Preview::File(file)) => p.history.revision = Some(file.into()),
                    Err(e) => w.show_toast_kind(ui::ToastKind::Error, &crate::settings::diagnostic(&e), cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn toggle_git_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.git.as_mut() else { return };
        p.source = !p.source;
        cx.notify();
        if !p.source || p.loading { return }
        let Some(XmlRows::Pending(source)) = p.preview.as_ref().and_then(|v| v.source.as_ref()) else { return };
        let source = source.clone();
        let request = Arc::downgrade(&p.request);
        let lock = p.preview_lock.clone();
        p.loading = true;
        let task = cx.background_executor().spawn(async move {
            let _guard = lock.lock().await;
            source.lines().map(text_rows).map_err(|e| format!("{e:#}"))
        });
        p.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |w, cx| {
                let Some(p) = w.git.as_mut().filter(|_| request.strong_count() != 0) else { return };
                p.loading = false;
                match result {
                    Ok(rows) => if let Some(v) = &mut p.preview {
                        v.source = Some(XmlRows::Ready(DiffRows::new(rows, Default::default())));
                    },
                    Err(e) => {
                        p.source = false;
                        w.show_toast_kind(ui::ToastKind::Error, &crate::settings::diagnostic(&e), cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn git_file_row(i: usize, row: &FileRow, selected: bool, busy: bool, remote: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let FileRow { change, title, detail, name } = row;
        let path = change.path.clone();
        let open_id = change.document.as_ref().filter(|_| path.starts_with("Notes/")).map(|doc| doc.id.clone());
        let can_open = !busy && change.kind != 'D' && open_id.is_some();
        let (label, color) = match change.kind {
            'A' => (tr("新增", "Added"), Theme::diff_added()),
            'D' => (tr("删除", "Deleted"), Theme::danger()),
            _ => (tr("修改", "Modified"), Theme::primary()),
        };
        let stage_path = path.clone(); let unstage_path = path.clone(); let discard_path = path.clone();
        let can_discard = change.unstaged && !ManifestUpgrade::is_previous(&path) && !fdl_core::git::is_internal_path(&path) && (change.kind != 'A'
            || !matches!(path.as_str(), MANIFEST | ".gitattributes" | ".gitignore"));
        div().id(("git-file", i)).w_full().min_h(px(58.)).px(px(10.)).py(px(9.)).flex().items_center().gap(px(9.))
            .rounded(px(7.)).cursor_pointer().when(selected, |d| d.bg(Theme::block_selected()))
            .when(!selected, |d| d.hover(|s| s.bg(Theme::fill_hover())))
            .child(ui::icon("file-text", 16., Theme::icon()))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
                .child(div().id(("git-file-title", i)).truncate().text_size(px(13.)).text_color(Theme::text()).child(title.clone()).tip(name, None))
                .child(div().truncate().text_size(px(10.)).text_color(Theme::text_caption()).child(detail.clone()))
                .child(div().flex().items_center().gap(px(6.))
                    .child(div().text_size(px(10.)).text_color(color).child(label))
                    .when(change.staged, |d| d.child(div().text_size(px(10.)).text_color(Theme::diff_added())
                        .child(if change.unstaged { tr("部分已暂存", "Partly staged") } else { tr("已暂存", "Staged") })))))
            .when(!remote, |d| d.child(div().flex_none().flex().items_center().gap(px(2.))
                .child(tool(("git-open", i), Tool::Open, tr("打开文件", "Open file"), can_open)
                    .when(can_open, |d| d.on_click(cx.listener(move |w, _, window, cx| {
                        cx.stop_propagation();
                        if let Some(id) = &open_id && w.try_open(id, window, cx)
                            && let Some(editor) = &w.editor { editor.read(cx).focus(window); }
                    }))))
                .when(change.unstaged, |d| d.child(tool(("git-stage", i), Tool::Stage, tr("暂存修改", "Stage changes"), !busy)
                    .when(!busy, |d| d.on_click(cx.listener(move |w, _, window, cx| {
                        cx.stop_propagation(); w.git_action(Action::Stage(stage_path.clone()), window, cx);
                    })))))
                .when(change.staged, |d| d.child(tool(("git-unstage", i), Tool::Unstage, tr("取消暂存", "Unstage changes"), !busy)
                    .when(!busy, |d| d.on_click(cx.listener(move |w, _, window, cx| {
                        cx.stop_propagation(); w.git_action(Action::Unstage(unstage_path.clone()), window, cx);
                    })))))
                .child(tool(("git-discard", i), Tool::Discard, tr("丢弃未暂存的修改", "Discard unstaged changes"), !busy && can_discard)
                    .when(!busy && can_discard, |d| d.on_click(cx.listener(move |w, _, _, cx| {
                        cx.stop_propagation(); w.confirm = Some(crate::app::Confirm::GitDiscard(discard_path.clone())); cx.notify();
                    })))))
            )
            .on_click(cx.listener(move |w, _, window, cx| w.select_git_change(path.clone(), window, cx)))
    }

    pub(crate) fn render_git(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if let Some(p) = &mut self.git && p.files.lang != crate::settings::lang() {
            p.rebuild_git_files();
        }
        let header = crate::trash::page_header(self, tr("Git 变更", "Git changes"), 26., cx);
        let Some(p) = &self.git else { return div().child(header).into_any_element() };
        let status = p.status.as_ref();
        let remote = p.view == GitView::Remote;
        let range = p.range();
        let recent = range.is_some_and(|r| r.pulled);
        let has_remote = status.is_some_and(|s| !s.remote.is_empty());
        let local = if remote { status.map_or(0, |s| s.visible_changes().count()) } else { p.files.rows.len() };
        let incoming = status.and_then(|s| s.remote_diff.as_ref()).map_or(0, |d| d.changes.len());
        let mut views = vec![(GitView::Local, format!("{} {local}", tr("本地", "Local")))];
        if has_remote {
            views.push((GitView::Remote, format!("{} {incoming}", if recent { tr("最近拉取", "Last pull") } else { tr("远程", "Remote") })));
        }
        views.push((GitView::History, tr("历史", "History").to_string()));
        let mut tabs = div().w(px(if has_remote { 256. } else { 170. })).max_w(relative(0.62)).h(px(28.)).flex_none().p(px(2.)).flex().gap(px(2.)).rounded(px(9.)).bg(Theme::fill_hover_strong());
        for (i, (view, label)) in views.into_iter().enumerate() {
            let active = p.view == view;
            tabs = tabs.child(div().id(("git-view", i)).flex_1().min_w_0().h_full().flex().items_center().justify_center().rounded(px(7.)).text_size(px(12.))
                .when(active, |d| d.bg(theme::raised(Theme::bg_body())).shadow(theme::shadow_button()))
                .when(!active, |d| d.cursor_pointer().text_color(Theme::text_caption()).hover(|s| s.text_color(Theme::text()))
                    .on_click(cx.listener(move |w, _, window, cx| {
                        if let Some(p) = &mut w.git { p.switch_git_view(view); }
                        w.reload_git_preview(window, cx);
                    })))
                .child(div().truncate().child(label)));
        }
        let branch = status.map(|s| s.branch.as_str()).unwrap_or("—");
        let (ahead, behind) = status.map_or((0, 0), |s| (s.ahead, s.behind));
        let summary = if remote && p.merge.is_some() { format!("origin/{branch} → {branch}") }
        else if p.view == GitView::History {
            format!("{branch} · {}", tr("提交历史", "Commit history"))
        } else if remote {
            let label = if recent { tr("最近拉取", "Last pull") } else { tr("待拉取", "Incoming") };
            let commits = range.map_or(behind, |r| r.commits);
            let number = if commits == 1 { tr("1 次提交", "1 commit").to_string() } else { crate::localized_format!("{} 次提交", "{} commits", commits) };
            format!("origin/{branch} · {label} · {number}")
        } else { format!("{branch} · {}", tr("本地工作区", "Local working tree")) };
        let panel = div().size_full().flex().flex_col().text_color(Theme::text()).child(header)
            .child(div().flex_none().min_h(px(44.)).px(px(20.)).py(px(7.)).flex().items_center().gap(px(10.)).border_b_1().border_color(Theme::line_border())
                .child(tabs)
                .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(Theme::text_caption()).child(summary)));
        if p.view == GitView::History { return panel.child(self.render_git_history(p, cx)).into_any_element() }
        if remote && let Some(review) = &p.merge {
            return panel.child(self.render_merge(review, cx)).into_any_element()
        }
        let count = p.files.rows.len();
        let staged = p.files.staged;
        let unstaged = p.files.unstaged;
        let busy = self.git_busy(cx);
        let has_changes = status.is_some_and(|s| !s.changes.is_empty());
        let can_commit = !remote && has_changes && !busy;
        let selected_label = p.selected.as_deref().and_then(|path| p.files.name(path));
        let mut files = div().flex_1().min_h_0();
        if count > 0 {
            let rows = p.files.clone();
            let selected = p.selected.clone();
            let items = list(p.file_scroll.clone(), cx.processor(move |_, group: usize, _, cx| {
                let start = group * FILES_PER_ITEM;
                div().px(px(8.)).children((start..(start + FILES_PER_ITEM).min(count)).map(|i| {
                    let row = &rows.rows[i];
                    Self::git_file_row(i, row, selected.as_ref() == Some(&row.change.path), busy, remote, cx)
                })).into_any_element()
            })).size_full().py(px(8.));
            files = scrolling_list(&p.file_scroll, items);
        }
        let remote_empty = if p.remote_refresh.is_some() { tr("正在检查远程更新…", "Checking for updates…") }
            else if range.is_some() { tr("这些提交没有文件差异。", "No file changes in these commits.") }
            else if behind > 0 { tr("无法对比远程版本。", "Remote comparison unavailable.") }
            else { tr("没有待拉取的更新。", "No incoming changes.") };
        if count == 0 && !remote {
            files = files.p(px(8.)).child(div().p(px(16.)).text_size(px(12.)).line_height(px(20.)).text_color(Theme::text_caption())
                .child(if has_changes { tr("空行和等价的 XML 源码变更已隐藏，提交时会还原。", "Blank-line and equivalent XML source changes are hidden and will be restored on commit.") }
                    else if status.is_some() { tr("工作区干净，没有未提交的变更。", "Working tree clean. No uncommitted changes.") }
                    else { tr("刷新后查看文档库的变更。", "Refresh to see library changes.") }));
        }
        let diverged = ahead > 0 && behind > 0;
        let blocked = status.is_some_and(|s| s.head.is_none() && s.has_local_edits());
        let left = div().w(px(256.)).max_w(relative(0.45)).flex_none().h_full().flex().flex_col().border_r_1().border_color(Theme::line_border())
            .child(div().min_h(px(48.)).flex_none().pl(px(14.)).pr(px(8.)).py(px(6.)).flex().flex_wrap().items_center().content_center().gap_y(px(4.))
                .child(tool("git-panel-commit-tool", Tool::Commit, if staged > 0 { tr("提交已暂存变更", "Commit staged changes") } else { tr("提交本地变更", "Commit local changes") }, can_commit)
                    .mr(px(5.))
                    .when(can_commit, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_action(Action::Commit, window, cx)))))
                .child(tool_group().mr(px(5.))
                    .child(tool("git-panel-stage-all", Tool::Stage, tr("全部暂存", "Stage all"), unstaged && !busy)
                        .when(unstaged && !busy, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_action(Action::StageAll, window, cx)))))
                    .child(tool("git-panel-unstage-all", Tool::Unstage, tr("全部取消暂存", "Unstage all"), staged > 0 && !busy)
                        .when(staged > 0 && !busy, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_action(Action::UnstageAll, window, cx))))))
                .child(tool_group()
                    .child(sync_tool("git-panel-push", Tool::Push, tr("推送", "Push"), !busy, ahead)
                        .when(!busy, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_sync(SyncAction::Push, window, cx)))))
                    .child(sync_tool("git-panel-pull", Tool::Pull, tr("拉取", "Pull"), !busy, behind)
                        .when(!busy, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_sync(SyncAction::Pull, window, cx)))))
                    .child(tool("git-panel-refresh", Tool::Refresh, tr("刷新状态", "Refresh status"), !busy)
                        .when(!busy, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_action(Action::Refresh { report_error: true }, window, cx))))))
                .child(div().id("git-change-count").flex_none().ml(auto()).pl(px(4.)).whitespace_nowrap().text_size(px(11.)).text_color(Theme::text_caption())
                    .child(count.to_string()).tip(tr("变更文件", "Changed files"), None)))
            .child(files)
            .when(remote && behind > 0, |d| d.child(div().flex_none().p(px(14.)).border_t_1().border_color(Theme::line_border()).flex().flex_col().gap(px(10.))
                .when(blocked || diverged, |d| d.child(div().text_size(px(12.)).text_color(Theme::text_caption()).child(if diverged && !blocked {
                    tr("本地和远程都有新提交。拉取后可预览合并结果。", "Both sides have new commits. Pull to review the merge.")
                } else { tr("本地文档库还没有提交，无法与远程版本合并。", "This library has no commits to merge with the remote version.") })))
                .when_some(crate::git::pull_hint(cx).filter(|_| !blocked && !diverged), |d, hint| d.child(div().text_size(px(12.)).text_color(Theme::text_caption()).child(hint)))
                .child(ui::primary_button("git-pull-all", tr("拉取全部更新", "Pull all updates"))
                    .when(busy || blocked, |d| d.opacity(0.45))
                    .when(!busy && !blocked, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_sync(SyncAction::Pull, window, cx)))))))
            .when(!remote, |d| d.child(div().flex_none().p(px(14.)).border_t_1().border_color(Theme::line_border()).flex().flex_col().gap(px(10.))
                .child(div().text_size(px(11.)).text_color(Theme::text_caption()).child(if staged > 0 { tr("仅提交已暂存的变更", "Commit staged changes only") } else { tr("提交文档库中的全部变更", "Commit all library changes") }))
                .child(div().px(px(9.)).py(px(7.)).border_1().border_color(Theme::line_border()).rounded(px(6.)).child(p.message.clone()))
                .child(ui::primary_button("git-panel-commit", if staged > 0 { tr("提交已暂存变更", "Commit staged changes") } else { tr("提交本地变更", "Commit local changes") })
                    .when(!can_commit, |d| d.opacity(0.45))
                    .when(can_commit, |d| d.on_click(cx.listener(|w, _, window, cx| w.git_action(Action::Commit, window, cx)))))));
        let mut diff = div().flex_1().min_w_0().h_full().flex().flex_col();
        if let Some(preview) = &p.preview {
            let sides = if remote && recent { [tr("拉取前", "Before pull"), tr("拉取后", "After pull")] }
                else if remote { [if diverged { tr("共同祖先", "Merge base") } else { tr("本地提交", "Local commit") }, tr("远程版本", "Remote version")] }
                else { [if preview.from_index { tr("暂存区", "Index") } else { tr("上次提交", "Last commit") }, tr("工作区", "Working tree")] };
            diff = Self::git_comparison(p, preview, selected_label.unwrap_or_default(), sides, None, cx);
        } else if p.loading {
            diff = diff.child(empty(tr("正在载入对比…", "Loading diff…")));
        } else if remote && count == 0 {
            diff = diff.child(empty(remote_empty));
        } else if !remote && !has_changes && status.is_some() {
            diff = diff.child(empty(tr("所有变更均已提交", "All changes committed")));
        } else if count > 0 || status.is_none() {
            diff = diff.child(empty(tr("选择文件，查看变更对比", "Select a file to compare changes")));
        }
        panel.child(div().flex_1().min_h_0().flex().child(left).child(diff)).into_any_element()
    }

    fn git_comparison(p: &GitPanel, preview: &GitPreview, name: String, sides: [&'static str; 2],
        history: Option<(String, Stateful<Div>)>, cx: &mut Context<Self>) -> Div {
        let mut diff = div().flex_1().min_w_0().h_full().flex().flex_col();
        let (caption, action) = match history {
            Some((caption, button)) => (caption, Some(button)),
            None => (format!("{} → {} · {}", sides[0], sides[1], tr("只读对比", "Read only")), None),
        };
        let source_loading = p.source && p.loading;
        let rows = match (&preview.source, p.source) {
            (Some(XmlRows::Ready(rows)), true) => rows,
            _ => preview.formatted.as_ref().unwrap_or(&preview.text),
        };
        let (added, removed) = rows.counts;
        diff = diff.child(div().flex_none().min_h(px(72.)).p(px(18.)).flex().flex_col().gap(px(7.))
            .child(div().flex().items_center().gap(px(12.))
                .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(name))
                .when(!preview.binary && !source_loading, |d| d
                    .child(div().flex_none().text_size(px(12.)).text_color(Theme::diff_added()).child(format!("+{added}")))
                    .child(div().flex_none().text_size(px(12.)).text_color(Theme::danger()).child(format!("−{removed}"))))
                .when_some(action, |d, a| d.child(a)))
            .child(div().flex().items_center().justify_between().gap(px(8.))
                .child(div().min_w_0().truncate().text_size(px(11.)).text_color(Theme::text_caption()).child(caption))
                .when(preview.source.is_some(), |d| d.child(ui::secondary_button("git-diff-source", if p.source { tr("查看正文", "Show text") } else { tr("查看源码", "Show source") })
                    .on_click(cx.listener(|w, _, window, cx| w.toggle_git_source(window, cx)))))));
        if source_loading {
            diff = diff.child(empty(tr("正在载入对比…", "Loading diff…")));
        } else if let Some(drawings) = &preview.drawing {
            diff = diff.child(drawing_comparison(drawings, sides));
        } else if preview.binary {
            diff = diff.child(empty(tr("图片或附件内容已变更，不提供文本对比。", "Image or attachment changed. No text diff available.")));
        } else if added == 0 && removed == 0 {
            diff = diff.child(empty(if !p.source && matches!(&preview.source, Some(XmlRows::Ready(rows)) if !rows.rows.is_empty()) {
                tr("正文文字相同，可查看源码中的格式或样式变更。", "Text is unchanged. View source to inspect formatting or style changes.")
            } else { tr("没有可显示的变更。", "No changes to display.") }));
        } else {
            diff = diff.child(rows.render());
        }
        diff
    }
}

fn empty(text: &'static str) -> Div {
    div().flex_1().p(px(30.)).flex().items_center().justify_center().text_size(px(13.)).line_height(px(22.)).text_color(Theme::text_caption()).child(text)
}
fn number(n: usize, width: Pixels) -> Div {
    div().w(width).flex_none().pr(px(10.)).text_right().whitespace_nowrap().text_color(Theme::text_caption()).child(n.to_string())
}

fn tool_group() -> Div {
    div().flex_none().flex().items_center().rounded(px(8.)).border_1().border_color(Theme::button_border()).bg(Theme::block_bg_area())
}

#[derive(Clone, Copy)]
enum Tool { Commit, Stage, Unstage, Push, Pull, Refresh, Open, Discard }

fn sync_tool(id: &'static str, kind: Tool, label: &'static str, enabled: bool, count: usize) -> Stateful<Div> {
    tool(id, kind, label, enabled).when(count > 0, |d| d.w_auto().px(px(4.)).gap(px(2.))
        .child(div().whitespace_nowrap().text_size(px(11.)).text_color(Theme::text_caption()).child(count.to_string())))
}

fn tool(id: impl Into<ElementId>, tool: Tool, label: &'static str, enabled: bool) -> Stateful<Div> {
    let (fg, bg, hover, pressed) = match tool {
        Tool::Commit => (white(), Theme::primary(), theme::c(theme::craft::B600), theme::c(theme::craft::B700)),
        Tool::Stage => {
            let green = Theme::diff_added();
            (green, green.opacity(0.10), green.opacity(0.16), green.opacity(0.23))
        }
        Tool::Discard => {
            let red = Theme::danger();
            (red, red.opacity(0.08), red.opacity(0.15), red.opacity(0.23))
        }
        Tool::Open | Tool::Unstage => (Theme::text_code(), Theme::fill_hover(), Theme::fill_pressed(), Theme::text().opacity(0.15)),
        _ => (Theme::text_code(), transparent_black(), Theme::fill_hover_strong(), Theme::fill_pressed()),
    };
    let icon = match tool {
        Tool::Commit => ui::icon("check", 18., fg),
        Tool::Stage => ui::icon("plus", 18., fg),
        Tool::Unstage => ui::icon("minus", 18., fg),
        Tool::Push => crate::editor_ui::icon("upload", 18., fg),
        Tool::Pull => crate::editor_ui::icon("download", 18., fg),
        Tool::Refresh => ui::icon("restore", 18., fg),
        Tool::Open => ui::icon("pen-line", 18., fg),
        Tool::Discard => crate::editor_ui::icon("undo", 18., fg),
    };
    div().id(id).size(px(if matches!(tool, Tool::Commit) { 28. } else { 26. })).flex_none().flex().items_center().justify_center()
        .rounded(px(6.)).bg(bg).child(icon).tip(label, None)
        .when(enabled, |d| d.cursor_pointer().hover(move |s| s.bg(hover)).active(move |s| s.bg(pressed)))
        .when(!enabled, |d| d.opacity(0.35))
        .on_click(|_, _, cx| cx.stop_propagation())
}

#[cfg(test)]
mod tests {
    use super::{Change, Status, labels, MANIFEST};
    use fdl_core::git::ChangeDocument;

    #[test]
    fn deleted_resources_have_distinct_labels_without_filenames() {
        let changes = ["Drawings/id/a.excalidraw", "Drawings/id/b.excalidraw", "Notes/id.xml", MANIFEST]
            .into_iter().map(|path| Change { path: path.into(), document: (path != MANIFEST).then(|| {
                ChangeDocument { id: "id".into(), title: "Sketches".into(), parents: vec![] }.into()
            }),
                kind: 'D', staged: true, unstaged: false, auto_restore: false }).collect();
        let status = Status { changes, ..Default::default() };
        let rows = labels(&status.changes).collect::<Vec<_>>();
        assert!(rows[..3].iter().all(|(_, title, _)| title == "Sketches"));
        assert_ne!(rows[0].2, rows[1].2);
        for (change, title, detail) in rows {
            let filename = change.path.rsplit('/').next().unwrap();
            assert!(!title.contains(filename) && !detail.contains(filename));
        }
    }

    #[test]
    fn numbered_titles_do_not_collide_with_real_titles() {
        let changes = [("a", "Sketch"), ("b", "Sketch"), ("c", "Sketch (1)")].into_iter().map(|(id, title)| {
            let doc = ChangeDocument { id: id.into(), title: title.into(), parents: vec![] };
            Change { path: format!("Notes/{id}.xml"), document: Some(doc.into()), kind: 'D', staged: false, unstaged: true, auto_restore: false }
        }).collect();
        let status = Status { changes, ..Default::default() };
        assert_eq!(labels(&status.changes).map(|(_, title, _)| title).collect::<Vec<_>>(), ["Sketch (2)", "Sketch (3)", "Sketch (1)"]);
    }

    #[test]
    fn duplicate_titles_use_parents_then_disambiguate_siblings_and_number_each_owners_boards() {
        let mut changes = vec![];
        for (id, parent) in [("b", "West"), ("a", "West"), ("c", "East")] {
            let doc = ChangeDocument { id: id.into(), title: "Sketch".into(), parents: vec!["Team".into(), parent.into()] };
            for file in ["one", "two"] {
                changes.push(Change { path: format!("Drawings/{id}/{file}.excalidraw"), document: Some(doc.clone().into()),
                    kind: 'D', staged: false, unstaged: true, auto_restore: false });
            }
        }
        let status = Status { changes, ..Default::default() };
        let rows = labels(&status.changes).collect::<Vec<_>>();
        assert_eq!(rows[0].1, "Team › West › Sketch (2)");
        assert_eq!(rows[2].1, "Team › West › Sketch (1)");
        assert_eq!(rows[4].1, "Team › East › Sketch");
        for pair in rows.as_chunks::<2>().0 {
            assert_eq!(pair[0].1, pair[1].1);
            assert!(pair[0].2.ends_with(" 1") && pair[1].2.ends_with(" 2"));
        }
    }
}
