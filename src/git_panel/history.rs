//! Library-wide history. Page offsets, expanded commits and selection belong to one HEAD.
use super::*;
use fdl_core::git::{Commit, HistoryEntry, RevisionFile};
use std::path::PathBuf;

const PAGE_SIZE: usize = 20;

struct Entry { commit: Commit, range: CommitRange, files: Vec<FileRow>, open: bool }

impl From<HistoryEntry> for Entry {
    fn from(entry: HistoryEntry) -> Self {
        let files = file_rows(&entry.changes).collect();
        Self { commit: entry.commit, range: entry.range, files, open: false }
    }
}

pub(crate) struct GitHistory {
    tip: Option<String>, offsets: Vec<usize>, next: Option<usize>, entries: Vec<Entry>,
    rows: Vec<(usize, Option<usize>)>, scroll: ListState, selected: Option<(usize, usize)>, full: bool,
    pub(super) revision: Option<Revision>, error: Option<String>,
}

impl Default for GitHistory {
    fn default() -> Self {
        Self { tip: None, offsets: vec![0], next: None, entries: vec![], rows: vec![], scroll: ListState::new(0, ListAlignment::Top, px(0.)),
            selected: None, full: false, revision: None, error: None }
    }
}

impl GitHistory {
    fn toggle(&mut self, i: usize) {
        let item = &mut self.entries[i];
        item.open = !item.open;
        if item.open {
            let files = &item.files;
            let first = files.iter().position(|r| r.change.path.starts_with("Notes/")).unwrap_or(0);
            self.selected = (!files.is_empty()).then_some((i, first));
            self.full = false;
        }
        let top = self.scroll.logical_scroll_top();
        self.rows.clear();
        for (index, entry) in self.entries.iter().enumerate() {
            self.rows.push((index, None));
            if entry.open { self.rows.extend((0..entry.files.len()).map(|j| (index, Some(j)))); }
        }
        self.scroll.reset(self.rows.len());
        self.scroll.scroll_to(top);
    }
}

pub(super) enum Preview { Diff(GitPreviewData), File(RevisionData) }
pub(super) enum RevisionData {
    Text(Vec<DiffRow>, Option<(Vec<Block>, EquationNumbers)>),
    Image(PathBuf), Drawing(String), Attachment(PathBuf),
}

impl Preview {
    pub(super) fn revision(file: RevisionFile) -> Self {
        Self::File(match file {
            RevisionFile::Text { source, document } => {
                let rows = source.lines().enumerate().map(|(n, line)| DiffRow { kind: Kind::Same, number: n + 1, content: DiffContent::Text(line.to_owned().into()) }).collect();
                let formatted = document.map(|doc| {
                    let numbers = crate::editor::equation_numbers(&doc);
                    (doc.blocks, numbers)
                });
                RevisionData::Text(rows, formatted)
            },
            RevisionFile::Image(path) => RevisionData::Image(path),
            RevisionFile::Drawing(src) => RevisionData::Drawing(src),
            RevisionFile::Attachment(path) => RevisionData::Attachment(path),
        })
    }
}

pub(super) enum Revision {
    Text(DiffRows, Option<(Rc<Vec<Block>>, Rc<EquationNumbers>, ListState)>),
    Image(PathBuf), Drawing(String), Attachment(PathBuf),
}

impl From<RevisionData> for Revision {
    fn from(data: RevisionData) -> Self {
        match data {
            RevisionData::Text(rows, blocks) => Self::Text(DiffRows::new(rows, Default::default()), blocks.map(|(blocks, eqnos)| {
                let state = ListState::new(blocks.len() + 1, ListAlignment::Top, px(100.));
                (Rc::new(blocks), Rc::new(eqnos), state)
            })),
            RevisionData::Image(path) => Self::Image(path),
            RevisionData::Drawing(src) => Self::Drawing(src),
            RevisionData::Attachment(path) => Self::Attachment(path),
        }
    }
}

impl Revision {
    fn render(&self, title: String, source: bool) -> AnyElement {
        match self {
            Self::Text(_, Some((blocks, eqnos, state))) if !source => {
                let blocks = blocks.clone(); let eqnos = eqnos.clone();
                scrolling_list(state, list(state.clone(), move |i, _, _| {
                    let row = div().w_full().px(px(30.)).py(px(7.)).overflow_hidden();
                    if i == 0 { row.pt(px(20.)).pb(px(18.)).text_size(px(28.)).font_weight(FontWeight::BOLD).child(title.clone()) }
                    else { row.child(block::formatted_block(&blocks[i - 1], &eqnos)) }.into_any_element()
                }).size_full().pb(px(32.))).into_any_element()
            },
            Self::Text(rows, _) => rows.render().into_any_element(),
            Self::Attachment(path) => {
                let file = path.clone();
                let label = if cfg!(target_os = "macos") { tr("快速查看", "Quick Look") } else { ui::reveal_file_label() };
                div().flex_1().flex().flex_col().justify_center().items_center().gap(px(12.)).p(px(18.))
                    .child(ui::icon("file-text", 32., Theme::text_caption()))
                    .child(div().max_w_full().truncate().child(path.file_name().unwrap_or_default().to_string_lossy().into_owned()))
                    .child(ui::secondary_button("git-revision-file", label).on_click(move |_, _, cx| {
                        if cfg!(target_os = "macos") { crate::editor::quick_look(&file); } else { ui::reveal_file(Some(&file), cx); }
                    })).into_any_element()
            },
            _ => {
                let image = match self {
                    Self::Image(path) => crate::editor::image::picture(path, 1200.),
                    Self::Drawing(source) => crate::editor::image::git_drawing_picture(source, "", 1200.),
                    _ => unreachable!(),
                };
                div().flex_1().min_h_0().relative().m(px(18.)).child(image.absolute().inset_0().size_full().min_w_0().min_h_0().object_fit(ObjectFit::Contain)
                    .with_fallback(|| empty(tr("无法加载预览", "Preview unavailable")).into_any_element())).into_any_element()
            }
        }
    }
}

impl Workspace {
    pub(super) fn resume_git_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.git else { return };
        let tip = p.status.as_ref().and_then(|s| s.head.clone());
        if tip != p.history.tip {
            p.history = GitHistory { tip, ..Default::default() };
        }
        if p.history.entries.is_empty() {
            self.load_history_page(window, cx);
        } else if let Some((i, j)) = p.history.selected {
            let full = p.history.full;
            self.pick_revision(i, j, full, window, cx);
        }
        cx.notify();
    }

    fn load_history_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &mut self.git else { return };
        let tip = p.history.tip.clone();
        p.clear_preview();
        let offsets = std::mem::take(&mut p.history.offsets);
        let offset = *offsets.last().unwrap();
        p.history = GitHistory { offsets, tip: tip.clone(), ..Default::default() };
        p.loading = true;
        let request = Arc::downgrade(&p.request);
        let pending = request.clone();
        let root = self.store.library_root();
        let lock = p.preview_lock.clone();
        let task = cx.background_executor().spawn(async move {
            let _guard = lock.lock().await;
            LibraryRepo::open(&root).and_then(|r| {
                let tip = match tip { Some(tip) => Some(tip), None => r.history_tip()? };
                let Some(tip) = tip else { return Ok((None, None, vec![])) };
                let page = r.history_page(&tip, offset, PAGE_SIZE, || pending.strong_count() != 0)?;
                Ok((Some(tip), page.next, page.entries.into_iter().map(Entry::from).collect()))
            }).map_err(|e| format!("{e:#}"))
        });
        p.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |w, window, cx| {
                let Some(p) = w.git.as_mut().filter(|_| request.strong_count() != 0) else { return };
                p.loading = false;
                match result {
                    Ok((tip, next, entries)) => {
                        p.history.tip = tip;
                        p.history.next = next;
                        p.history.entries = entries;
                        if !p.history.entries.is_empty() { p.history.toggle(0); }
                        if let Some((i, j)) = p.history.selected { w.pick_revision(i, j, false, window, cx); }
                    },
                    Err(e) => p.history.error = Some(crate::settings::diagnostic(&e)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn pick_revision(&mut self, i: usize, j: usize, full: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.git.as_mut().filter(|p| p.view == GitView::History) else { return };
        let h = &mut p.history;
        let Some(entry) = h.entries.get(i) else { return };
        let Some(row) = entry.files.get(j) else { return };
        let (range, path) = (entry.range, row.change.path.clone());
        h.selected = Some((i, j)); h.full = full;
        self.load_git_preview(Some(range), path, full, window, cx);
    }

    fn git_history_row(&self, n: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(p) = &self.git else { return div().into_any_element() };
        let h = &p.history;
        let Some(&(i, file)) = h.rows.get(n) else { return div().into_any_element() };
        let entry = &h.entries[i];
        let line = div().absolute().left(px(13.)).w(px(1.)).bg(Theme::line_border());
        let outer = div().w_full().px(px(8.));
        let inner = div().w_full().relative();
        if let Some(j) = file {
            let row = &entry.files[j];
            let selected = h.selected == Some((i, j));
            let (kind, color) = match row.change.kind {
                'A' => (tr("新增", "Added"), Theme::diff_added()),
                'D' => (tr("删除", "Deleted"), Theme::danger()),
                _ => (tr("修改", "Modified"), Theme::primary()),
            };
            let name = history_name(row);
            let glyph = if row.change.path == "otter.json" { "braces" } else { "file-text" };
            let button = div().id(("revision-file", n)).flex_1().min_w_0().h(px(34.)).flex().items_center().gap(px(7.)).pl(px(8.)).pr(px(4.))
                .rounded(px(7.)).cursor_pointer().when(selected, |d| d.bg(Theme::block_selected()))
                .when(!selected, |d| d.hover(|s| s.bg(Theme::fill_hover())))
                .child(ui::icon(glyph, 15., if selected { Theme::primary() } else { Theme::text_caption() }))
                .child(div().id(("revision-title", n)).flex_1().min_w_0().truncate().text_size(px(13.)).child(name.clone()).tip(&name, None))
                .child(div().flex_none().text_size(px(11.)).text_color(color).child(kind))
                .child(div().id(("revision-open", n)).flex_none().size(px(23.)).rounded(px(5.)).flex().items_center().justify_center()
                    .hover(|s| s.bg(Theme::fill_pressed())).child(ui::icon("eye-open", 15., Theme::text_caption()))
                    .tip(open_label(row), None).on_click(cx.listener(move |w, _, window, cx| {
                        cx.stop_propagation(); w.pick_revision(i, j, true, window, cx);
                    })))
                .on_click(cx.listener(move |w, _, window, cx| w.pick_revision(i, j, false, window, cx)));
            return outer.child(inner.flex().pl(px(26.)).when(i + 1 < h.entries.len(), |d| d.child(line.top_0().bottom_0())).child(button)).into_any_element()
        }
        let c = &entry.commit;
        let (y, m, d, hour, minute) = crate::time::civil(c.time.max(0) as u64);
        let date = format!("{y:04}-{m:02}-{d:02} {hour:02}:{minute:02}");
        let subject = if c.message.is_empty() { &c.id[..7] } else { &c.message };
        let active = h.selected.is_some_and(|(k, _)| k == i);
        let node = div().absolute().left(px(9.)).top(px(15.)).size(px(9.)).rounded_full().border_2()
            .border_color(if active { Theme::primary() } else { Theme::text_caption() })
            .bg(if active { Theme::primary() } else { Theme::bg_body() });
        outer.child(inner.id(("revision-commit", i)).h(px(56.)).flex().items_start().pl(px(27.)).pr(px(7.)).pt(px(8.)).gap(px(5.))
            .rounded(px(7.)).cursor_pointer().hover(|s| s.bg(Theme::fill_hover()))
            .child(line.top(px(if i == 0 { 19. } else { 0. })).bottom(px(if i + 1 == h.entries.len() { 37. } else { 0. })))
            .child(node)
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.))
                .child(div().truncate().text_size(px(13.)).line_height(px(21.)).font_weight(FontWeight::SEMIBOLD).child(subject.to_string()))
                .child(div().flex().items_center().gap(px(9.)).text_size(px(11.)).text_color(Theme::text_caption())
                    .child(div().truncate().child(date.clone())).child(div().flex_none().font_family(theme::MONO_FONT).child(c.id[..7].to_string()))))
            .child(div().flex_none().flex().items_center().h(px(21.)).gap(px(4.)).text_size(px(12.)).text_color(Theme::text_caption())
                .child(entry.files.len().to_string()).child(ui::icon(if entry.open { "chevron-down" } else { "chevron-right" }, 13., Theme::text_caption())))
            .tip(&format!("{subject} · {} · {date} · {}", c.author, c.id), None)
            .on_click(cx.listener(move |w, _, window, cx| {
                let Some(p) = &mut w.git else { return };
                if i >= p.history.entries.len() { return }
                p.history.toggle(i);
                if p.history.entries[i].open {
                    if let Some((i, j)) = p.history.selected { w.pick_revision(i, j, false, window, cx); }
                    else { p.clear_preview(); }
                }
                cx.notify();
            }))).into_any_element()
    }

    pub(super) fn render_git_history(&self, p: &GitPanel, cx: &mut Context<Self>) -> Div {
        let h = &p.history;
        let page_button = |next: bool, enabled: bool| {
            let (id, icon, label) = if next { ("git-history-next", "chevron-right", tr("下一页", "Next page")) }
                else { ("git-history-prev", "chevron-left", tr("上一页", "Previous page")) };
            div().id(id).w(px(34.)).h(px(26.)).rounded(px(6.)).flex().justify_center().items_center()
                .child(crate::editor_ui::icon(icon, 16., Theme::text_caption())).when(!enabled, |d| d.opacity(0.35))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(Theme::fill_hover())).tip(label, None)
                    .on_click(cx.listener(move |w, _, window, cx| {
                        let Some(p) = &mut w.git else { return };
                        if next {
                            let Some(offset) = p.history.next else { return };
                            p.history.offsets.push(offset);
                        } else if p.history.offsets.len() > 1 { p.history.offsets.pop(); }
                        w.load_history_page(window, cx);
                    })))
        };
        let items = list(h.scroll.clone(), cx.processor(|w, n, _, cx| w.git_history_row(n, cx))).size_full().py(px(6.));
        let left = div().w(px(302.)).max_w(relative(0.45)).flex_none().h_full().flex().flex_col().border_r_1().border_color(Theme::line_border())
            .child(scrolling_list(&h.scroll, items))
            .child(div().h(px(42.)).flex_none().flex().items_center().justify_center().gap(px(9.)).border_t_1().border_color(Theme::line_border())
                .child(page_button(false, h.offsets.len() > 1))
                .child(div().text_size(px(12.)).text_color(Theme::text_caption()).child(crate::localized_format!("第 {} 页", "Page {}", h.offsets.len())))
                .child(page_button(true, h.next.is_some())));
        let reader = if let Some(error) = &h.error {
            div().flex_1().min_w_0().p(px(22.)).flex().flex_col().items_center().justify_center().gap(px(10.)).text_size(px(12.))
                .child(error.clone()).child(ui::secondary_button("git-retry", tr("重试", "Retry")).on_click(cx.listener(|w, _, window, cx| w.load_history_page(window, cx))))
        } else if let Some((i, j)) = h.selected {
            self.render_revision(p, i, j, cx)
        } else {
            empty(if p.loading { tr("正在载入提交历史…", "Loading commit history…") }
                else if h.entries.is_empty() { tr("暂无提交", "No commits yet") } else { tr("本次提交没有文件变更", "No files changed in this commit") })
        };
        div().flex_1().min_h_0().flex().child(left).child(reader)
    }

    fn render_revision(&self, p: &GitPanel, i: usize, j: usize, cx: &mut Context<Self>) -> Div {
        let h = &p.history;
        let entry = &h.entries[i];
        let row = &entry.files[j];
        let name = history_name(row);
        let parent = entry.range.parent_id();
        let before = parent.as_deref().map(|s| &s[..7]).unwrap_or(tr("空版本", "Empty tree"));
        let after = &entry.commit.id[..7];
        let full = h.full;
        let toggle = ui::secondary_button("git-revision-toggle", if full { tr("查看变更", "Show changes") } else { open_label(row) })
            .px(px(10.)).text_size(px(12.)).on_click(cx.listener(move |w, _, window, cx| w.pick_revision(i, j, !full, window, cx)));
        if let Some(preview) = &p.preview {
            let sides = [tr("上次提交", "Last commit"), tr("本次提交", "This commit")];
            let label = format!("{before} → {after} · {}", tr("只读对比", "Read only"));
            return Self::git_comparison(p, preview, name, sides, Some((label, toggle)), cx)
        }
        let deleted = row.change.kind == 'D';
        let caption = if deleted { format!("{} · {before}", tr("删除前版本", "Before deletion")) }
            else { format!("{} · {after}", tr("历史版本", "Historical version")) };
        let current = row.change.document.as_ref().filter(|doc| row.change.path.starts_with("Notes/") && !deleted
            && self.entries.iter().any(|e| e.id == doc.id)).map(|doc| doc.id.clone());
        let mut pane = div().flex_1().min_w_0().h_full().flex().flex_col();
        if let Some(file) = &h.revision {
            pane = pane.child(div().flex_none().p(px(16.)).border_b_1().border_color(Theme::line_border()).flex().flex_col().gap(px(8.))
                .child(div().flex().items_center().gap(px(8.))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(name))
                    .child(toggle))
                .child(div().flex().flex_wrap().items_center().gap(px(7.)).text_size(px(11.)).text_color(Theme::text_caption())
                    .child(format!("{caption} · {}", tr("只读", "Read only")))
                    .child(div().flex_1())
                    .when_some(current, |d, id| d.child(ui::secondary_button("git-current-note", tr("打开当前文档", "Open current note"))
                        .px(px(8.)).text_size(px(12.)).on_click(cx.listener(move |w, _, window, cx| w.open(&id, window, cx)))))
                    .when(matches!(file, Revision::Text(_, Some(_))), |d| d.child(ui::secondary_button("git-revision-source", if p.source { tr("查看正文", "Show text") } else { tr("查看源码", "Show source") })
                        .px(px(8.)).text_size(px(12.)).on_click(cx.listener(|w, _, window, cx| w.toggle_git_source(window, cx)))))))
                .child(file.render(row.title.clone(), p.source));
        } else if p.loading {
            pane = pane.child(empty(tr("正在载入…", "Loading…")));
        } else {
            pane = pane.child(empty(tr("无法加载预览", "Preview unavailable"))).child(toggle);
        }
        pane
    }
}

fn history_name(row: &FileRow) -> String {
    if row.change.document.is_none() { row.change.path.clone() }
    else if row.change.path.starts_with("Notes/") { row.title.clone() }
    else { row.name.clone() }
}

fn open_label(row: &FileRow) -> &'static str {
    if row.change.kind == 'D' { tr("打开删除前版本", "Open before deletion") } else { tr("打开此版本", "Open this version") }
}
