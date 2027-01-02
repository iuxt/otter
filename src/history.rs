//! 版本历史: a drawer on the right while the page itself shows the chosen
//! snapshot in place, read-only — the Google Docs / 飞书 shape. The drawer is
//! the index (grouped by day, with the size of each change); the page is the
//! preview; 显示改动 tints the blocks that version added or rewrote.
//!
//! Nothing here writes the previewed text back: the editor is put in reading
//! mode (`Editor::set_preview`) and `flush` refuses while a preview is up.

use crate::app::{Workspace, HEADER_H};
use crate::editor::core::Core;
use crate::input::{TextField, TextFieldEvent};
use crate::theme::{self, Theme};
use crate::ui::{format_date, format_time, TipExt};
use fdl_core::changes::Change;
use fdl_core::model::BlockId;
use fdl_core::versions::Version;
use gpui::{prelude::FluentBuilder, *};
use std::{collections::HashMap, sync::Arc};

/// The drawer sits inside the note, flush with its right edge.
pub const DRAWER_W: f32 = 300.;
pub const BANNER_H: f32 = 40.;
const DAY_H: f32 = 26.;
const LIST_PAD: f32 = 6.;
const PAGER_H: f32 = 24.;
const FOOTER_GAP: f32 = 6.;

fn row_height(v: &Version) -> f32 {
    if v.label.is_some() { 46. } else { 38. }
}

pub struct HistoryView {
    pub id: String,
    pub versions: Vec<Version>,
    pub selected: Option<String>,
    /// 显示改动: tint the blocks this version added or rewrote.
    pub marks: bool,
    /// 仅看命名版本.
    pub named_only: bool,
    /// `+lines −lines` per snapshot, against the one before it.
    delta: HashMap<String, Option<(usize, usize)>>,
    delta_task: Option<Task<()>>,
    git_request: Option<Arc<()>>,
    pub error: Option<String>,
    pub list_scroll: ScrollHandle,
    list_height: f32,
    pages: Vec<std::ops::Range<usize>>,
    page: usize,
}

impl HistoryView {
    fn new(id: &str, versions: Vec<Version>) -> Self {
        let mut history = Self {
            id: id.to_string(),
            versions,
            selected: None,
            marks: true,
            named_only: false,
            delta: HashMap::new(),
            delta_task: None,
            git_request: None,
            error: None,
            list_scroll: ScrollHandle::new(),
            list_height: 0.,
            pages: Vec::new(),
            page: 0,
        };
        history.paginate();
        history
    }

    fn visible_versions(&self) -> impl Iterator<Item = &Version> {
        self.versions.iter().filter(|v| !self.named_only || (v.label.is_some() && !v.name.starts_with("git:")))
    }

    fn page_versions(&self) -> impl Iterator<Item = &Version> {
        let range = &self.pages[self.page];
        self.visible_versions().skip(range.start).take(range.len())
    }

    fn previous_version(&self) -> Option<&str> {
        let name = self.selected.as_ref()?;
        let index = self.versions.iter().position(|v| &v.name == name)?;
        self.versions.get(index + 1).map(|v| v.name.as_str())
    }

    fn add_git_versions(&mut self, versions: Vec<Version>) {
        let visible = self.selected.as_ref().is_some_and(|name| self.page_versions().any(|v| &v.name == name));
        self.versions.extend(versions);
        self.versions.sort_by_key(|v| std::cmp::Reverse(v.ms));
        self.delta.clear();
        self.paginate();
        let selected = self.visible_versions().position(|v| Some(&v.name) == self.selected.as_ref());
        if visible && let Some(index) = selected && let Some(page) = self.pages.iter().position(|range| range.contains(&index)) {
            self.set_page(page);
        }
    }

    fn paginate(&mut self) {
        // Reserve the pager only if the entire list would overflow without it.
        let limit = self.list_height - PAGER_H - FOOTER_GAP;
        let mut pages = Vec::new();
        let (mut start, mut end, mut used, mut total) = (0, 0, 0., 0.);
        let mut day = None;
        for v in self.visible_versions() {
            let key = day_key(v.ms / 1000);
            let height = row_height(v) + if day == Some(key) { 0. } else { DAY_H };
            total += height;
            if end > start && used + height > limit {
                pages.push(start..end);
                start = end;
                used = DAY_H + row_height(v);
            } else {
                used += height;
            }
            day = Some(key);
            end += 1;
        }
        if total <= self.list_height {
            pages.clear();
            start = 0;
        }
        pages.push(start..end);
        self.pages = pages;
        self.set_page(self.page);
    }

    fn resize_list(&mut self, height: f32) -> bool {
        let old = self.pages[self.page].clone();
        let selected = self.selected.as_ref().and_then(|name| self.visible_versions().position(|v| &v.name == name));
        self.list_height = height;
        let count = self.pages.len();
        self.paginate();
        if let Some(index) = selected.filter(|i| old.contains(i))
            && let Some(page) = self.pages.iter().position(|range| range.contains(&index))
        {
            self.set_page(page);
        }
        self.pages.len() != count || self.pages[self.page] != old
    }

    fn set_page(&mut self, page: usize) {
        let page = page.min(self.pages.len() - 1);
        if self.page != page {
            self.page = page;
            self.list_scroll.set_offset(Point::default());
        }
    }

    fn pending_deltas(&self) -> Vec<(String, String)> {
        self.selected.iter().map(String::as_str)
            .chain(self.page_versions().map(|v| v.name.as_str()).filter(|name| self.selected.as_deref() != Some(*name)))
            .filter(|name| !self.delta.contains_key(*name))
            .filter_map(|name| {
                let index = self.versions.iter().position(|v| v.name == name)?;
                Some((name.to_string(), self.versions.get(index + 1)?.name.clone()))
            }).collect()
    }
}

/// The live editor state behind a preview, updated by edits in sibling windows.
pub struct Preview {
    pub core: Core,
    pub reading: bool,
    pub name: String,
    top: Option<(usize, f32)>,
}

impl Preview {
    pub(crate) fn receive_document(&mut self, core: &Core) {
        let sel = self.core.sel;
        self.core = core.clone();
        self.core.sel = sel;
        self.core.fix_selection();
        self.core.break_coalescing();
    }
}

pub struct VersionRename {
    pub name: String,
    pub field: Entity<TextField>,
    _subs: Vec<Subscription>,
}

fn day_key(secs: u64) -> (i64, u32, u32) {
    let (y, m, d, _, _) = crate::time::civil(secs);
    (y, m, d)
}

fn day_label(secs: u64) -> SharedString {
    let now = crate::time::now();
    let day = day_key(secs);
    if day == day_key(now) {
        crate::settings::tr("今天", "Today").into()
    } else if day == day_key(now.saturating_sub(86_400)) {
        crate::settings::tr("昨天", "Yesterday").into()
    } else {
        format_date(secs).into()
    }
}

fn hhmm(secs: u64) -> String {
    let (_, _, _, h, mi) = crate::time::civil(secs);
    format!("{h:02}:{mi:02}")
}

/// `+12 行 −3 行`, or the note that this is the earliest snapshot.
fn delta_text(name: &str, h: &HistoryView) -> String {
    match h.delta.get(name).copied().flatten() {
        None if h.versions.last().is_some_and(|v| v.name == name) => crate::settings::tr("最早的一份", "Earliest").to_string(),
        None => "—".into(),
        // Same line count, different text (a rewrite inside one line): the
        // version exists, it just cannot be summarised in lines.
        Some((0, 0)) => crate::settings::tr("与上一份同行数", "Same length").to_string(),
        Some((a, 0)) => crate::localized_format!("+{} 行", "+{} lines", a),
        Some((0, r)) => crate::localized_format!("−{} 行", "−{} lines", r),
        Some((a, r)) => crate::localized_format!("+{} 行 −{} 行", "+{} −{} lines", a, r),
    }
}

impl Workspace {
    pub fn open_history(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.flush(cx) { return }
        let versions = self.store.history_versions(id);
        let first = versions.first().map(|v| v.name.clone());
        self.history = Some(HistoryView::new(id, versions));
        self.doc_menu = false;
        self.doc_sub = None;
        self.mark_history_drawer(true, cx);
        self.load_git_versions(window, cx);
        match first {
            Some(name) => self.preview_version(&name, window, cx),
            None => {
                self.preview = None;
                window.focus(&self.focus);
                cx.notify();
            }
        }
    }

    fn load_git_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = &mut self.history else { return };
        if !self.store.with(|store| store.git_enabled()) { return }
        let id = h.id.clone();
        let root = self.store.library_root();
        let generation = self.editor.as_ref().map(|e| e.read(cx).core.generation);
        let request = Arc::downgrade(h.git_request.insert(Arc::new(())));
        let pending = request.clone();
        let task = cx.background_executor().spawn(async move {
            crate::store::Store::git_versions_at(&root, &id, || pending.strong_count() != 0)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            if request.strong_count() == 0 { return }
            let _ = this.update_in(cx, |w, window, cx| {
                let Some(h) = w.history.as_mut().filter(|_| request.strong_count() != 0) else { return };
                h.git_request = None;
                cx.notify();
                let versions = match result {
                    Ok(versions) if versions.is_empty() => return,
                    Ok(versions) => versions,
                    Err(error) => return w.set_history_error(crate::settings::diagnostic(&format!("{error:#}")), cx),
                };
                let previous = h.previous_version().map(str::to_owned);
                // A slow query must not take over an editor already used since the drawer opened.
                let empty = h.versions.is_empty() && !h.named_only && !w.unsaved && !w.store.file_task_busy()
                    && w.editor.as_ref().is_some_and(|e| {
                        let editor = e.read(cx);
                        editor.drawing.is_none() && Some(editor.core.generation) == generation
                    });
                h.add_git_versions(versions);
                if empty {
                    let name = h.versions[0].name.clone();
                    w.preview_version(&name, window, cx);
                } else {
                    // Preserve the current selection and scroll offset when its comparison changes.
                    if h.marks && previous.as_deref() != h.previous_version() { w.refresh_history_marks(cx); }
                    w.queue_history_deltas(cx);
                }
            });
        }).detach();
    }

    fn queue_history_deltas(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.history.as_mut() else { return };
        h.delta_task = None;
        let pending = h.pending_deltas();
        if pending.is_empty() { return }
        let root = self.store.library_root();
        let id = h.id.clone();
        let trashed = self.trash_document;
        h.delta_task = Some(cx.spawn(async move |this, cx| {
            for (name, older) in pending {
                let (name, delta) = cx.background_executor().spawn({
                    let (root, id) = (root.clone(), id.clone());
                    async move {
                        let delta = crate::store::Store::version_counts_at(&root, &id, &name, &older, trashed).ok();
                        (name, delta)
                    }
                }).await;
                if this.update(cx, |w, cx| {
                    if let Some(h) = w.history.as_mut() {
                        h.delta.insert(name, delta);
                        cx.notify();
                    }
                }).is_err() { break }
            }
        }));
    }

    /// Show a snapshot in the page, read-only. The first call remembers what
    /// the editor held so 返回当前 can put it back untouched.
    pub fn preview_version(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let _ = window;
        let Some(h) = self.history.as_ref() else { return };
        let id = h.id.clone();
        let marks_on = h.marks;
        let Some(index) = h.versions.iter().position(|v| v.name == name) else { return };
        let previous = h.versions.get(index + 1).map(|v| v.name.clone());
        // 返回当前 leaves the drawer open. A second preview can race the live editor's save timer.
        if self.preview.is_none() && !self.flush(cx) { return }
        let doc = match self.store.version_document(&id, name) {
            Ok(d) => d,
            Err(e) => {
                self.queue_history_deltas(cx);
                return self.set_history_error(e.to_string(), cx);
            }
        };
        // Marks must come from *this* parse: block ids are minted per parse,
        // so a separately parsed copy would tint nothing.
        let marks: HashMap<BlockId, Change> = match previous.filter(|_| marks_on) {
            Some(prev) => self.store.version_document(&id, &prev).ok()
                .map(|older| fdl_core::changes::block_changes(&older, &doc))
                .unwrap_or_default().into_iter().collect(),
            None => HashMap::new(),
        };
        if self.preview.is_none()
            && let Some(ed) = &self.editor
        {
            let e = ed.read(cx);
            self.preview = Some(Preview { core: e.core.clone(), reading: e.read_only, name: name.to_string(), top: e.restore_top.or_else(|| e.scroll_top()) });
        }
        if let Some(ed) = &self.editor {
            ed.update(cx, |e, cx| {
                e.receive_document(&Core::new(doc), cx);
                e.set_read_only(true, cx);
                e.set_preview(true, cx);
                e.diff_marks = (!marks.is_empty()).then_some(marks);
                // A much older version is often shorter: start at its top
                // instead of leaving the view past the end.
                e.list.scroll_to(ListOffset { item_ix: 0, offset_in_item: px(0.) });
                cx.notify();
            });
        }
        if let Some(p) = self.preview.as_mut() { p.name = name.to_string() }
        if let Some(h) = self.history.as_mut() {
            h.selected = Some(name.to_string());
            h.error = None;
        }
        self.queue_history_deltas(cx);
        cx.notify();
    }

    /// Back to the live document: the exact editor state from before.
    pub fn exit_preview(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.preview.take() else { return };
        if let Some(ed) = &self.editor {
            ed.update(cx, |e, cx| {
                e.diff_marks = None;
                e.set_preview(false, cx);
                e.set_read_only(p.reading, cx);
                e.restore_live_core(p.core, cx);
                e.restore_top = Some(p.top.unwrap_or((0, 0.)));
                cx.notify();
            });
        }
        if let Some(h) = self.history.as_mut() { h.selected = None }
        cx.notify();
    }

    pub fn close_history(&mut self, cx: &mut Context<Self>) {
        self.exit_preview(cx);
        self.history = None;
        self.version_rename = None;
        self.mark_history_drawer(false, cx);
        cx.notify();
    }

    /// Tell the editor whether Esc belongs to the drawer.
    fn mark_history_drawer(&self, on: bool, cx: &mut Context<Self>) {
        if let Some(ed) = &self.editor {
            ed.update(cx, |e, cx| {
                e.history_drawer = on;
                cx.notify();
            });
        }
    }

    /// Flip 显示改动 without reloading the page: only the tints change.
    pub fn toggle_history_marks(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.history.as_mut() else { return };
        h.marks = !h.marks;
        self.refresh_history_marks(cx);
    }

    fn refresh_history_marks(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.history.as_ref().filter(|h| h.selected.is_some()) else { return };
        let on = h.marks;
        let previous = h.previous_version();
        // The snapshot on screen is the one the ids must match, so compare
        // against the editor's own document rather than a fresh parse.
        let shown = self.editor.as_ref().map(|ed| ed.read(cx).core.doc.clone());
        let marks: HashMap<BlockId, Change> = match (previous.filter(|_| on), shown) {
            (Some(prev), Some(shown)) => self.store.version_document(&h.id, prev).ok()
                .map(|older| fdl_core::changes::block_changes(&older, &shown))
                .unwrap_or_default().into_iter().collect(),
            _ => HashMap::new(),
        };
        if let Some(ed) = &self.editor {
            ed.update(cx, |e, cx| {
                e.diff_marks = (!marks.is_empty()).then_some(marks);
                cx.notify();
            });
        }
        cx.notify();
    }

    pub fn toggle_history_named(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.history.as_mut() {
            h.named_only = !h.named_only;
            h.page = 0;
            h.paginate();
            h.list_scroll.set_offset(Point::default());
        }
        self.queue_history_deltas(cx);
        cx.notify();
    }

    fn change_history_page(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.history.as_ref() else { return };
        let page = if next { h.page + 1 } else { h.page.saturating_sub(1) };
        self.finish_version_rename(true, window, cx);
        if let Some(h) = self.history.as_mut() { h.set_page(page); }
        self.queue_history_deltas(cx);
        cx.notify();
    }

    /// 保存当前版本: bypasses the interval; identical text still adds nothing.
    pub fn save_version_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trash_document { return }
        if !self.flush(cx) { return }
        let Some(h) = self.history.as_ref() else { return };
        let id = h.id.clone();
        match self.store.save_version_now(&id) {
            Ok(true) => self.show_toast_kind(crate::editor_ui::ToastKind::Success, crate::settings::tr("已保存当前版本", "Saved a version"), cx),
            // Identical text never adds a snapshot; say so rather than let the
            // click look broken.
            Ok(false) => self.show_toast_kind(crate::editor_ui::ToastKind::Info, crate::settings::tr("内容与上一份相同，没有新增版本", "Same as the newest version; nothing added"), cx),
            Err(e) => return self.set_history_error(e.to_string(), cx),
        }
        self.refresh_history(window, cx);
    }

    /// Re-read the list, keeping the preview where it is (or on the newest).
    fn refresh_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.history.as_ref() else { return };
        let id = h.id.clone();
        let keep = h.selected.clone();
        let mut versions = self.store.history_versions(&id);
        // Only local snapshots can be renamed or removed while the drawer stays open.
        versions.extend(h.versions.iter().filter(|v| v.name.starts_with("git:")).cloned());
        versions.sort_by_key(|v| std::cmp::Reverse(v.ms));
        // Only follow a version if the page was already showing one: 保存当前
        // 版本 from the live document must leave the user on the live document.
        let was_previewing = self.preview.is_some();
        let target = keep
            .filter(|k| versions.iter().any(|v| &v.name == k))
            .or_else(|| was_previewing.then(|| versions.first().map(|v| v.name.clone())).flatten());
        if let Some(h) = self.history.as_mut() {
            h.versions = versions;
            h.delta.clear();
            h.error = None;
            h.paginate();
        }
        match target {
            Some(name) => self.preview_version(&name, window, cx),
            None => {
                // The last version went away: the page must not stay on it.
                if was_previewing { self.exit_preview(cx) }
                if let Some(h) = self.history.as_mut() { h.selected = None }
                self.queue_history_deltas(cx);
                cx.notify();
            }
        }
    }

    pub fn restore_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.trash_document || self.store.file_task_busy() { return }
        let Some((id, name)) = self.history.as_ref().and_then(|h| h.selected.clone().map(|n| (h.id.clone(), n))) else { return };
        let live = self.preview.as_ref().filter(|_| self.unsaved).map(|preview| &preview.core.doc);
        let doc = match self.store.restore_version(&id, &name, live) {
            Ok(d) => d,
            Err(e) => return self.set_history_error(crate::settings::diagnostic(&e.to_string()), cx),
        };
        self.close_history(cx);
        if let Some(ed) = &self.editor {
            ed.update(cx, |e, cx| e.receive_document(&Core::new(doc), cx));
            self.refresh_saved_tabs(&id, ed, None, cx);
        }
        self.entries = self.store.list();
        self.sort();
        self.mark_saved(cx);
        self.sync_document(window, cx);
        self.show_toast_kind(crate::editor_ui::ToastKind::Success, crate::settings::tr("已恢复到所选版本", "Restored that version"), cx);
    }

    pub fn version_as_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name)) = self.history.as_ref().and_then(|h| h.selected.clone().map(|n| (h.id.clone(), n))) else { return };
        let meta = self.history.as_ref().and_then(|h| h.versions.iter().find(|v| v.name == name)).map(|v| (v.label.clone(), v.ms));
        match self.store.version_copy_document(&id, &name) {
            Ok(mut doc) => {
                // Name the copy after *which* snapshot it is: a bare "副本" or
                // "的历史版本" says nothing when several exist side by side.
                let (label, ms) = meta.unwrap_or_default();
                let tag = label.unwrap_or_else(|| match ms { 0 => String::new(), ms => hhmm(ms / 1000) });
                let base = crate::settings::display_title(&doc.title.text);
                let title = if tag.is_empty() { base.to_string() } else { crate::localized_format!("{}（{}）", "{} ({})", base, tag) };
                doc.title = crate::model::RichText::plain(title);
                match self.store.create_from(&doc) {
                    Ok(new) => {
                        self.entries = self.store.list();
                        self.sort();
                        self.close_history(cx);
                        self.open(&new, window, cx);
                    }
                    Err(e) => self.set_history_error(e.to_string(), cx),
                }
            }
            Err(e) => self.set_history_error(e.to_string(), cx),
        }
    }

    pub fn delete_selected_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name)) = self.history.as_ref().and_then(|h| h.selected.clone().map(|n| (h.id.clone(), n))) else { return };
        if let Err(e) = self.store.delete_version(&id, &name) { return self.set_history_error(e.to_string(), cx) }
        self.refresh_history(window, cx);
    }

    /// 命名版本: the row turns into an input; Enter or clicking away saves.
    pub fn start_version_rename(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(label) = self.history.as_ref().and_then(|h| h.versions.iter().find(|v| v.name == name)).map(|v| v.label.clone().unwrap_or_default()) else { return };
        let field = cx.new(|cx| {
            let mut f = TextField::new(crate::settings::tr("给这个版本起个名字", "Name this version"), cx);
            f.set_text(&label, cx);
            f.select_all_text(cx);
            f
        });
        let focus = field.focus_handle(cx);
        window.focus(&focus);
        let subs = vec![
            cx.subscribe_in(&field, window, |w, _, ev: &TextFieldEvent, window, cx| match ev {
                TextFieldEvent::Submit => w.finish_version_rename(true, window, cx),
                TextFieldEvent::Cancel => w.finish_version_rename(false, window, cx),
                _ => {}
            }),
            cx.on_blur(&focus, window, |w, window, cx| w.finish_version_rename(true, window, cx)),
        ];
        self.version_rename = Some(VersionRename { name: name.to_string(), field, _subs: subs });
        cx.notify();
    }

    fn finish_version_rename(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.version_rename.take() else { return };
        if !save { window.focus(&self.focus); cx.notify(); return }
        let Some(h) = self.history.as_ref() else { return };
        let id = h.id.clone();
        let text = if save { r.field.read(cx).text.clone() } else { String::new() };
        let label = (!text.trim().is_empty()).then(|| text.trim().to_string());
        if self.store.set_version_label(&id, &r.name, label.as_deref()).is_err() {
            return self.set_history_error(crate::settings::tr("重命名失败", "Could not rename").to_string(), cx);
        }
        if let Some(h) = self.history.as_mut() {
            if let Some(v) = h.versions.iter_mut().find(|v| v.name == r.name) { v.label = label; }
            h.paginate();
        }
        self.queue_history_deltas(cx);
        window.focus(&self.focus);
        cx.notify();
    }

    fn set_history_error(&mut self, msg: String, cx: &mut Context<Self>) {
        if let Some(h) = self.history.as_mut() { h.error = Some(msg) }
        cx.notify();
    }

    /// The mode bar above the page while a snapshot is on screen.
    pub(crate) fn render_history_banner(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let h = self.history.as_ref()?;
        let p = self.preview.as_ref()?;
        let v = h.versions.iter().find(|v| v.name == p.name);
        let when = v.map_or_default(|v| format_time(v.ms / 1000));
        let title = match v.and_then(|v| v.label.clone()) {
            Some(label) => crate::localized_format!("正在查看「{}」· {}", "Viewing \u{201c}{}\u{201d} · {}", label, when),
            None => crate::localized_format!("正在查看 {} 的版本", "Viewing the version from {}", when),
        };
        let counts = v.and_then(|v| h.delta.get(&v.name).copied().flatten());
        let has_marks = h.versions.iter().position(|x| x.name == p.name).is_some_and(|i| i + 1 < h.versions.len());
        let on = h.marks && has_marks;
        Some(
            div().id("history-banner").flex_none().min_h(px(BANNER_H)).py(px(5.)).px(px(16.)).pr(px(DRAWER_W + 8.)).flex().flex_wrap().items_center().justify_end().gap(px(10.))
                .bg(theme::ca(crate::theme::craft::O50, 0.6))
                .border_b_1().border_color(Theme::line_divider())
                .child(div().id("history-version-title").flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(12.)).text_color(Theme::text()).child(title.clone()).tip(&title, None))
                .children(counts.or_else(|| (!has_marks).then_some((0, 0))).map(|(added, removed)| div().flex_none()
                    .text_size(px(11.)).text_color(Theme::text_caption())
                    .child(crate::localized_format!("+{} 行 −{} 行", "+{} −{} lines", added, removed))))
                .child(
                    div().id("history-marks").flex_none().h(px(24.)).px(px(10.)).flex().items_center().rounded(px(6.))
                        .when(on, |d| d.bg(Theme::primary_fill_1()).text_color(Theme::primary()))
                        .when(!on, |d| d.text_color(Theme::text_caption()))
                        .when(has_marks, |d| d.cursor_pointer().on_click(cx.listener(|w, _, _, cx| w.toggle_history_marks(cx))))
                        .text_size(px(12.))
                        .child(crate::settings::tr("显示改动", "Show changes")),
                )
                .child(crate::ui::secondary_button("history-back", crate::settings::tr("返回当前", "Back to now"))
                    .on_click(cx.listener(|w, _, _, cx| w.exit_preview(cx))))
                .when(!self.trash_document, |d| d.child(crate::ui::primary_button("history-restore", crate::settings::tr("恢复此版本", "Restore this version"))
                    .on_click(cx.listener(|w, _, window, cx| w.restore_selected(window, cx)))))
                .into_any_element(),
        )
    }

    pub(crate) fn render_history(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let h = self.history.as_ref()?;
        let selected = h.selected.clone();
        let renaming = self.version_rename.as_ref().map(|r| (r.name.clone(), r.field.clone()));
        let visible: Vec<_> = h.page_versions().collect();
        let pages = h.pages.len();
        let mut rows: Vec<AnyElement> = vec![];
        let mut day: Option<(i64, u32, u32)> = None;
        for (i, v) in h.pages[h.page].clone().zip(&visible) {
            let key = day_key(v.ms / 1000);
            if day != Some(key) {
                day = Some(key);
                rows.push(
                    div().flex_none().h(px(DAY_H)).px(px(14.)).flex().items_end().pb(px(4.))
                        .text_size(px(11.)).text_color(Theme::text_caption()).child(day_label(v.ms / 1000)).into_any_element(),
                );
            }
            let name = v.name.clone();
            let on = selected.as_deref() == Some(name.as_str());
            let group = format!("hrow-{i}");
            let delta = delta_text(&name, h);
            let label = v.label.clone();
            let editing = renaming.as_ref().is_some_and(|(n, _)| n == &name);
            let field = renaming.as_ref().filter(|(n, _)| n == &name).map(|(_, f)| f.clone());
            let click_name = name.clone();
            rows.push(
                div().id(("history-row", i)).group(group.clone()).w_full().flex_none()
                    .h(px(row_height(v)))
                    .pl(px(12.)).pr(px(8.))
                    .flex().flex_row().items_center().gap(px(10.))
                    .border_l_2()
                    .when(on, |d| d.border_color(Theme::primary()).bg(Theme::fill_hover()))
                    .when(!on, |d| d.border_color(transparent_black()))
                    .when(!editing, |d| d.cursor_pointer().hover(|s| s.bg(Theme::fill_hover())))
                    .when(!editing, |d| d.on_click(cx.listener(move |w: &mut Workspace, _, window, cx| w.preview_version(&click_name, window, cx))))
                    .when(editing, |d| d.bg(Theme::fill_hover()))
                    .child(div().flex_none().w(px(36.)).text_size(px(12.)).text_color(if on { Theme::text() } else { Theme::text_caption() })
                        .child(hhmm(v.ms / 1000)))
                    .child(match field {
                        Some(field) => div().flex_1().min_w_0().child(field).into_any_element(),
                        None => div().flex_1().min_w_0().flex().flex_col().justify_center()
                            .child(div().text_size(px(12.)).line_height(px(16.)).text_color(Theme::text())
                                .overflow_hidden().whitespace_nowrap().text_ellipsis()
                                .child(label.clone().unwrap_or_else(|| delta.clone())))
                            .when(label.is_some(), |d| d.child(div().text_size(px(11.)).line_height(px(14.))
                                .text_color(Theme::text_caption()).child(delta.clone())))
                            .into_any_element(),
                    })
                    .when(!editing && label.is_some(), |d| d.child(
                        // 命名 markers stay subtle: a dot before the name.
                        div().flex_none().w(px(4.)).h(px(4.)).rounded_full().bg(Theme::primary()),
                    ))
                    .when(!editing && !v.name.starts_with("git:"), |d| d.child(
                        div().id(("history-rename", i)).flex_none().h(px(22.)).px(px(6.)).flex().items_center().rounded(px(5.))
                            .text_size(px(11.)).text_color(Theme::text_caption()).opacity(0.)
                            .group_hover(group.clone(), |s| s.opacity(1.))
                            .hover(|s| s.bg(Theme::fill_hover_strong()))
                            .child(crate::settings::tr("命名", "Name"))
                            .on_click(cx.listener(move |w: &mut Workspace, _, window, cx| w.start_version_rename(&name, window, cx))),
                    ))
                    .into_any_element(),
            );
        }
        let count = h.versions.iter().filter(|v| v.label.is_some() && !v.name.starts_with("git:")).count();
        let has_sel = selected.is_some();
        let can_delete = selected.as_ref().is_some_and(|name| !name.starts_with("git:"));
        let header = div().flex_none().h(px(44.)).px(px(14.)).flex().items_center().gap(px(8.))
            .border_b_1().border_color(Theme::line_divider())
            .child(div().flex_1().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(crate::settings::tr("版本历史", "Version history")))
            .child(crate::trash::close_button("history-close")
                .on_click(cx.listener(|w, _, _, cx| w.close_history(cx))));
        let filter = div().flex_none().h(px(32.)).px(px(14.)).flex().items_center().gap(px(8.))
            .border_b_1().border_color(Theme::line_divider())
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(11.)).text_color(Theme::text_caption())
                .child(if h.versions.iter().any(|v| v.name.starts_with("git:")) {
                    crate::localized_format!("{} 份 · 快照与 Git 提交", "{} versions · snapshots and Git commits", h.versions.len())
                } else { crate::localized_format!("{} 份 · 每份 5 分钟起", "{} kept · 5 min apart", h.versions.len()) }))
            .child(
                div().id("history-named").flex_none().h(px(22.)).px(px(8.)).flex().items_center().rounded(px(5.))
                    .text_size(px(11.)).cursor_pointer()
                    .when(h.named_only, |d| d.bg(Theme::primary_fill_1()).text_color(Theme::primary()))
                    .when(!h.named_only, |d| d.text_color(Theme::text_caption()).hover(|s| s.bg(Theme::fill_hover())))
                    .child(crate::localized_format!("仅看命名 ({})", "Named ({})", count))
                    .on_click(cx.listener(|w, _, _, cx| w.toggle_history_named(cx))),
            );
        let workspace = cx.weak_entity();
        let scroll = h.list_scroll.clone();
        let measured = h.list_height;
        let list = div().on_children_prepainted(move |_, _, cx| {
            // Measure the space without the pager so toggling it cannot change the decision.
            let height = f32::from(scroll.bounds().size.height) - 2. * LIST_PAD
                + if pages > 1 { PAGER_H + FOOTER_GAP } else { 0. };
            if height == measured { return }
            let workspace = workspace.clone();
            cx.defer(move |cx| {
                let _ = workspace.update(cx, |w, cx| {
                    if let Some(h) = w.history.as_mut() && h.resize_list(height) {
                        w.queue_history_deltas(cx);
                        cx.notify();
                    }
                });
            });
        }).id("history-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&h.list_scroll)
            .flex().flex_col().py(px(LIST_PAD))
            .when(visible.is_empty(), |d| d.child(
                div().px(px(20.)).py(px(28.)).text_size(px(12.)).line_height(px(19.)).text_color(Theme::text_caption())
                    .child(if h.versions.is_empty() && h.git_request.is_some() {
                        crate::settings::tr("正在载入…", "Loading…")
                    } else if h.versions.is_empty() {
                        crate::settings::tr("还没有历史版本。继续编辑，保存时会自动记录。", "No versions yet. They are recorded as you edit.")
                    } else {
                        crate::settings::tr("还没有命名版本。把鼠标移到某一版上，点「命名」。", "Nothing named yet. Hover a version and choose Name.")
                    })))
            .children(rows);
        let footer = div().flex_none().border_t_1().border_color(Theme::line_divider()).px(px(14.)).py(px(10.)).flex().flex_col().gap(px(FOOTER_GAP))
            .when(pages > 1, |d| d.child(div().h(px(PAGER_H)).flex().items_center().justify_between()
                .child(self.history_page_button(false, h.page > 0, cx))
                .child(div().text_size(px(11.)).text_color(Theme::text_caption()).child(format!("{} / {}", h.page + 1, pages)))
                .child(self.history_page_button(true, h.page + 1 < pages, cx))))
            .when(!self.trash_document, |d| d.child(crate::ui::secondary_button("history-snapshot", crate::settings::tr("保存当前版本", "Save a version"))
                .w_full()
                .on_click(cx.listener(|w, _, window, cx| w.save_version_now(window, cx)))))
            .child(div().flex().items_center().gap(px(14.))
                // These act on the version being previewed: dim them when
                // there is none (the drawer is open on an empty list, or the
                // user is back on the live document).
                .child(div().id("history-copy").flex_none().text_size(px(11.))
                    .text_color(Theme::text_caption()).when(!has_sel, |d| d.opacity(0.4))
                    .when(has_sel, |d| d.cursor_pointer().hover(|s| s.text_color(Theme::text())))
                    .child(crate::settings::tr("另存副本", "Save as copy"))
                    .when(has_sel, |d| d.on_click(cx.listener(|w, _, window, cx| w.version_as_copy(window, cx)))))
                .child(div().id("history-delete").flex_none().text_size(px(11.))
                    .text_color(Theme::text_caption()).when(!can_delete, |d| d.opacity(0.4))
                    .when(can_delete, |d| d.cursor_pointer().hover(|s| s.text_color(Theme::danger())))
                    .child(crate::settings::tr("删除此版本", "Delete version"))
                    .when(can_delete, |d| d.on_click(cx.listener(|w, _, window, cx| w.delete_selected_version(window, cx)))))
                .child(div().flex_1())
                .child(div().text_size(px(11.)).text_color(Theme::text_caption())
                    .child(crate::settings::tr("设置 › 文档库可调份数", "Count in Settings"))));
        Some(
            div().id("history-drawer").absolute().top(px(HEADER_H + if self.shows_document_tabs() { crate::tabs::BAR_H } else { 0. }))
                .right_0().bottom_0().w(px(DRAWER_W))
                .flex().flex_col()
                .bg(crate::theme::raised(Theme::bg_body()))
                .border_l_1().border_color(Theme::line_divider())
                .shadow(theme::shadow_panel())
                .occlude()
                .child(header)
                .child(filter)
                .children(h.error.clone().map(|e| div().flex_none().px(px(14.)).py(px(8.))
                    .text_size(px(11.)).line_height(px(16.)).text_color(Theme::danger()).child(e)))
                .child(list)
                .child(footer)
                .into_any_element(),
        )
    }

    fn history_page_button(&self, next: bool, enabled: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, glyph, label) = if next {
            ("history-next", "chevron-right", crate::settings::tr("下一页", "Next page"))
        } else { ("history-previous", "chevron-left", crate::settings::tr("上一页", "Previous page")) };
        div().id(id).flex_none().w(px(28.)).h(px(PAGER_H)).flex().items_center().justify_center().rounded(px(5.))
            .child(crate::editor_ui::icon(glyph, 16., Theme::text_caption()))
            .when(!enabled, |d| d.opacity(0.4))
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(Theme::fill_hover())).tip(label, None)
                .on_click(cx.listener(move |w, _, window, cx| w.change_history_page(next, window, cx))))
    }
}

#[cfg(test)]
mod tests {
    use super::{HistoryView, Version, DAY_H, PAGER_H, FOOTER_GAP};

    fn history(count: usize) -> HistoryView {
        HistoryView::new("", (0..count).map(|i| Version {
            name: i.to_string(), ms: (count - i) as u64, size: 0, label: None,
        }).collect())
    }

    #[test]
    fn background_history_keeps_a_visible_selection_and_invalidates_old_deltas() {
        let mut h = history(6);
        h.resize_list(DAY_H + 2. * 46. + PAGER_H + FOOTER_GAP);
        h.selected = Some("1".into());
        assert_eq!(h.previous_version(), Some("2"));
        h.delta.insert("1".into(), Some((1, 1)));
        let git = |name: &str, ms| Version { name: format!("git:{name}"), ms, size: 0, label: Some("Git".into()) };
        h.add_git_versions(vec![git("newer", 9), git("same-time", 5)]);
        assert_eq!(h.page, 1);
        assert_eq!(h.selected.as_deref(), Some("1"));
        assert_eq!(h.previous_version(), Some("git:same-time"));
        assert_eq!(h.pending_deltas()[0], ("1".into(), "git:same-time".into()));
        h.named_only = true;
        assert_eq!(h.visible_versions().count(), 0);
    }

    #[test]
    fn pages_fill_the_drawer_and_keep_a_visible_selection_on_resize() {
        let mut h = history(20);
        let full = DAY_H + 20. * 38.;
        h.resize_list(full);
        assert_eq!(h.pages.len(), 1);
        assert_eq!(h.page_versions().count(), 20);
        h.selected = Some("18".into());
        h.resize_list(full - 1.);
        assert_eq!(h.pages, [0..19, 19..20]);
        h.resize_list(DAY_H + 12. * 38. + PAGER_H + FOOTER_GAP);
        assert_eq!(h.pages, [0..12, 12..20]);
        assert_eq!(h.page, 1);
        h.set_page(0);
        h.resize_list(DAY_H + 5. * 38. + PAGER_H + FOOTER_GAP);
        assert_eq!(h.page, 0);
        assert_eq!(h.pages, [0..5, 5..10, 10..15, 15..20]);
        h.resize_list(full);
        assert_eq!(h.pages.len(), 1);
    }

    #[test]
    fn day_headings_repeat_at_page_breaks_and_stay_with_their_rows() {
        let mut h = history(6);
        h.versions[0].ms = 172_800_000;
        h.versions[1].label = Some("Named".into());
        h.resize_list(2. * DAY_H + 38. + 46. + PAGER_H + FOOTER_GAP);
        assert_eq!(h.pages, [0..2, 2..4, 4..6]);
        h.resize_list(2. * DAY_H + 38. + 46. + PAGER_H + FOOTER_GAP - 1.);
        assert_eq!(h.pages, [0..1, 1..3, 3..5, 5..6]);
        h.resize_list(1.);
        assert_eq!(h.pages.len(), 6);
        h.named_only = true;
        h.versions[1].label = None;
        h.paginate();
        assert_eq!(h.pages.len(), 1);
        assert_eq!(h.page_versions().count(), 0);
    }

    #[test]
    fn pages_follow_the_named_filter_and_clamp_after_removal() {
        let mut h = history(22);
        h.versions[0].name = "git:commit".into();
        for v in &mut h.versions[..12] { v.label = Some(format!("Version {}", v.name)); }
        h.selected = Some("git:commit".into());
        h.resize_list(DAY_H + 10. * 46. + PAGER_H + FOOTER_GAP);
        assert_eq!(h.pages, [0..10, 10..21, 21..22]);
        let first_page = h.pending_deltas();
        assert_eq!(first_page.len(), 10);
        assert_eq!(first_page.last().unwrap(), &("9".into(), "10".into()));
        h.delta.insert("9".into(), Some((2, 1)));
        assert_eq!(h.pending_deltas().len(), 9);
        h.set_page(2);
        assert_eq!(h.page_versions().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["21"]);
        assert_eq!(h.selected.as_deref(), Some("git:commit"));
        assert_eq!(h.pending_deltas(), [("git:commit".into(), "1".into())]);

        h.named_only = true;
        h.paginate();
        h.set_page(0);
        assert_eq!(h.pages.len(), 2);
        assert_eq!(h.page_versions().next().unwrap().name, "1");
        h.set_page(1);
        assert_eq!(h.page_versions().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["11"]);

        h.versions.remove(11);
        h.paginate();
        assert_eq!(h.pages.len(), 1);
        assert_eq!(h.page, 0);
        assert_eq!(h.page_versions().count(), 10);
    }
}
