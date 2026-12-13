//! 搜索 dialog: a 540-wide white dialog with the input row, 最近浏览 / hit
//! rows and a gray footer. Locally there is one owner and no sessions or
//! spaces, so each row's extra line is just 所有者 + the opened / modified
//! times. Radius 16, quiet row fills, monochrome page glyphs.

use crate::app::Workspace;
use crate::settings::display_title;
use crate::store::Entry;
use crate::theme::{self, Theme};
use crate::trash::scrim;
use crate::ui::{ROW_RADIUS, format_visit, icon, ui_runs, ui_text};
use gpui::{prelude::FluentBuilder, *};
use std::{cell::OnceCell, collections::HashMap, ops::Range, rc::Rc, sync::Arc};

/// How many documents 最近浏览 lists.
const RECENT: usize = 20;
/// Body text kept for a hit's two-line summary.
const SUMMARY_CHARS: usize = 160;
/// The summary joins its blocks with three no-break spaces.
const SUMMARY_SEP: &str = "\u{a0}\u{a0}\u{a0}";
/// Text column of a row: 540 − list padding 6 / 6 (the right one holds the
/// scrollbar) − row padding 12 / 8 − icon 24 + 10.
const INFO_W: f32 = 474.;

/// Match a lowercase term using byte offsets into the original text.
fn match_ranges<'a>(text: &'a str, lower: &'a str, term: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut chars = text.char_indices();
    let mut original = 0..0;
    let mut lowered_end = 0;
    let ascii = text.is_ascii();
    lower.match_indices(term).map(move |(start, matched)| {
        let end = start + matched.len();
        if ascii { return start..end }
        let mut advance = |offset| {
            while lowered_end <= offset {
                let (at, ch) = chars.next().expect("lowercase offset has a source character");
                original = at..at + ch.len_utf8();
                // Context-sensitive final sigma has the same width as lowercase sigma.
                lowered_end += ch.to_lowercase().map(char::len_utf8).sum::<usize>();
            }
            original.clone()
        };
        advance(start).start..advance(end - 1).end
    })
}

type Summary = (String, Vec<Range<usize>>);

/// Body text from the block holding the first match, with about 16
/// characters of context before it and the following blocks after it.
fn snippet(body: &str, lower: &str, terms: &[&str]) -> Option<Summary> {
    let m = terms.iter().filter_map(|term| match_ranges(body, lower, term).next()).min_by_key(|r| r.start)?;
    let line_start = body[..m.start].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let cut = line_start + body[line_start..m.start].char_indices().rev().nth(15).map_or(0, |(i, _)| i);
    let mut text = String::from(if cut > line_start { "…" } else { "" });
    let mut chars = 0;
    for line in body[cut..].lines().map(str::trim_end).filter(|l| !l.trim().is_empty()) {
        if !text.is_empty() && text != "…" {
            text.push_str(SUMMARY_SEP);
        }
        for ch in line.chars() {
            text.push(ch);
            chars += 1;
            if chars >= SUMMARY_CHARS {
                break;
            }
        }
        if chars >= SUMMARY_CHARS {
            break;
        }
    }
    let lower = text.to_lowercase();
    let hits = terms.iter().flat_map(|term| match_ranges(&text, &lower, term)).collect();
    Some((text, hits))
}

/// The summary as two lines at most, ending in "…" when cut. GPUI's own
/// `line_clamp` truncates at twice the width, ignoring wrap leftovers.
pub(crate) fn summary_text(text: String, mut hits: Vec<Range<usize>>, width: f32, window: &Window) -> StyledText {
    let mut style = window.text_style();
    style.font_family = theme::UI_FONT.into();
    style.font_size = px(12.).into();
    style.color = Theme::text_caption();
    let lines = |s: &str| {
        window
            .text_system()
            .shape_text(s.to_string().into(), px(12.), &ui_runs(s, &style, &[], style.color), Some(px(width)), None)
            .map(|ls| ls.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>())
            .unwrap_or(1)
    };
    let text = if lines(&text) <= 2 {
        text
    } else {
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        let (mut lo, mut hi) = (0, ends.len());
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if lines(&format!("{}…", &text[..ends[mid]])) <= 2 { lo = mid } else { hi = mid }
        }
        let cut = ends[lo];
        hits.retain(|r| r.end <= cut);
        format!("{}…", &text[..cut])
    };
    let runs = ui_runs(&text, &style, &hits, Theme::link());
    StyledText::new(text).with_runs(runs)
}

/// A result's icon: the page's emoji, or the page glyph.
pub(crate) fn entry_icon(e: &Entry) -> Div {
    match &e.icon {
        Some(em) => div().flex_none().size(px(24.)).mr(px(10.)).flex().items_center().justify_center().text_size(px(20.)).child(em.clone()),
        None => doc_icon(),
    }
}

/// A page without an emoji: the monochrome page glyph (the sidebar's), in
/// a 24 slot.
pub(crate) fn doc_icon() -> Div { doc_icon_named("doc") }

/// A page glyph by name (`doc`, `doc-md` for Markdown import), in a 24 slot.
pub(crate) fn doc_icon_named(name: &str) -> Div {
    div()
        .flex_none()
        .size(px(24.))
        .mr(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(name, 18., Theme::icon()))
}

/// The 24px square buttons at the right of the input row.
fn input_button(id: &'static str, glyph: &'static str, size: f32, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(ROW_RADIUS))
        .cursor_pointer()
        .hover(|s| s.bg(Theme::fill_hover()))
        .child(icon(glyph, size, color))
}

/// One `·`-separated part of a row's extra line.
fn extra_segment(glyph: Option<&'static str>, text: String) -> Div {
    div()
        .flex_none()
        .flex()
        .items_center()
        .children(glyph.map(|g| icon(g, 12., Theme::icon()).mr(px(4.))))
        .child(ui_text(text))
}

/// A result's extra line: 所有者 and the opened / modified times.
pub(crate) fn extra_line(e: &Entry) -> Div {
    let mut extra = vec![extra_segment(None, crate::settings::tr("所有者：我", "Owner: me").into())];
    if e.meta.opened > 0 {
        extra.push(extra_segment(Some("eye"), crate::localized_format!("你在 {}打开过", "Opened {}", format_visit(e.meta.opened))));
    }
    extra.push(extra_segment(Some("pen-line"), crate::localized_format!("我在 {}修改过", "Modified {}", format_visit(e.meta.modified))));
    let last = extra.len() - 1;
    let extra = extra.into_iter().enumerate().flat_map(|(i, seg)| {
        let seg = if i == last { seg.flex_shrink().min_w_0().overflow_hidden() } else { seg };
        [(i > 0).then(|| div().flex_none().child(" · ")), Some(seg)].into_iter().flatten()
    });
    div()
        .mt(px(2.))
        .h(px(20.))
        .flex()
        .items_center()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(12.))
        .line_height(px(20.))
        .text_color(Theme::text_caption())
        .children(extra)
}

/// A result's title (13pt semibold, hits in the link colour), summary and extra line.
fn result_info(e: &Entry, terms: &[&str], summary: Option<Summary>, width: f32, window: &Window) -> Div {
    let title = display_title(&e.title);
    let lower = title.to_lowercase();
    let title_hits = terms.iter().filter_map(|term| match_ranges(&title, &lower, term).next()).collect();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .text_size(px(13.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(Theme::text())
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(ui_text(title).hits(title_hits, Theme::link())),
        )
        .children(summary.map(|(text, hits)| div().text_size(px(12.)).line_height(px(20.)).child(summary_text(text, hits, width, window))))
        .child(extra_line(e))
}

struct SearchText {
    title: String,
    body: Arc<str>,
    lower_title: String,
    lower_body: OnceCell<String>,
    summary: OnceCell<Option<Summary>>,
}

impl SearchText {
    fn new(e: &Entry) -> Self {
        Self { title: e.title.clone(), body: e.body.clone(), lower_title: e.title.to_lowercase(),
            lower_body: OnceCell::new(), summary: OnceCell::new() }
    }

    fn lower_body(&self) -> &str { self.lower_body.get_or_init(|| self.body.to_lowercase()) }

    fn summary(&self, terms: &[&str]) -> Option<Summary> {
        self.summary.get_or_init(|| snippet(&self.body, self.lower_body(), terms)).clone()
    }
}

// Amortize the first full-text scan across a few cores for large libraries.
// Smaller batches and failed spawns fall back to lazy normalization.
fn prepare_bodies(cold: &mut [&mut SearchText]) {
    if cold.len() < 2 || cold.iter().map(|text| text.body.len()).sum::<usize>() < 2 << 20 { return }
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    if workers < 2 { return }
    std::thread::scope(|scope| {
        let mut chunks = cold.chunks_mut(cold.len().div_ceil(workers));
        let first = chunks.next().unwrap();
        for chunk in chunks {
            let _ = std::thread::Builder::new().spawn_scoped(scope, move || {
                for text in chunk { text.lower_body(); }
            });
        }
        for text in first { text.lower_body(); }
    });
}

#[derive(Default)]
pub(crate) struct SearchCache {
    stamp: u64,
    query: String,
    revision: u64,
    rendered: u64,
    texts: Vec<(String, SearchText)>,
    texts_stamp: Option<u64>,
    // Keep candidates in library order even when a title hit becomes a body hit.
    candidates: Vec<usize>,
    hits: Rc<Vec<usize>>,
}

impl SearchCache {
    // Index directly by library position during typing. Reconcile by document ID
    // only when the library changes, keeping normalized bodies across reorders.
    fn sync_texts(&mut self, entries: &[Entry], stamp: u64) {
        if self.texts_stamp == Some(stamp) { return }
        let mut old: HashMap<_, _> = self.texts.drain(..).collect();
        self.texts.extend(entries.iter().map(|e| {
            old.remove_entry(&e.id).filter(|(_, t)| t.title == e.title && Arc::ptr_eq(&t.body, &e.body))
                .unwrap_or_else(|| (e.id.clone(), SearchText::new(e)))
        }));
        drop(old);
        let mut cold: Vec<_> = self.texts.iter_mut().map(|(_, t)| t).filter(|t| t.lower_body.get().is_none()).collect();
        prepare_bodies(&mut cold);
        self.texts_stamp = Some(stamp);
    }

    fn results(&mut self, entries: &[Entry], query: &str) -> Rc<Vec<usize>> {
        use std::hash::{Hash, Hasher};
        let mut hash = rustc_hash::FxHasher::default();
        for e in entries {
            (&e.id, &e.title, Arc::as_ptr(&e.body) as *const u8 as usize, e.meta.opened, e.meta.modified).hash(&mut hash);
        }
        let stamp = hash.finish();
        if stamp == self.stamp && query == self.query { return self.hits.clone() }
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut hits = vec![];
        if terms.is_empty() {
            hits.extend(0..entries.len());
            hits.sort_by_key(|&i| std::cmp::Reverse(entries[i].meta.opened.max(entries[i].meta.modified)));
            hits.truncate(RECENT);
        } else {
            if stamp != self.stamp || self.query.trim().is_empty() || !query.starts_with(&self.query) {
                self.candidates.clear();
                self.candidates.extend(0..entries.len());
            }
            self.sync_texts(entries, stamp);
            let mut body = vec![];
            self.candidates.retain(|&i| {
                let text = &mut self.texts[i].1;
                text.summary.take();
                let mut title = true;
                for term in &terms {
                    if text.lower_title.contains(term) { continue }
                    if !text.lower_body().contains(term) { return false }
                    title = false;
                }
                if title { hits.push(i) } else { body.push(i) }
                true
            });
            hits.extend(body);
        }
        self.stamp = stamp;
        self.query = query.to_string();
        self.revision += 1;
        self.hits = Rc::new(hits);
        self.hits.clone()
    }
}

impl Workspace {
    pub(crate) fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        self.row_menu = None;
        self.doc_menu = false;
        self.doc_sub = None;
        let search = self.search.clone();
        search.update(cx, |s, cx| {
            // The dialog's query reads at body size, above the 13pt rows.
            s.size = 15.;
            s.line_height = 22.;
            s.set_text("", cx);
        });
        self.search_sel = self.default_search_sel(cx);
        window.focus(&search.focus_handle(cx));
        self.search_scroll.scroll_to(ListOffset::default());
        cx.notify();
    }

    pub(crate) fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_open {
            return;
        }
        self.search_open = false;
        *self.search_cache.borrow_mut() = SearchCache::default();
        if self.view == crate::app::View::Doc && let Some(ed) = &self.editor {
            ed.read(cx).focus(window);
        } else { window.focus(&self.focus); }
        cx.notify();
    }

    /// First result is selected; an empty result list has no selection.
    pub(crate) fn default_search_sel(&self, cx: &App) -> Option<usize> {
        (!self.search_results(&self.query(cx)).is_empty()).then_some(0)
    }

    pub(crate) fn pick_search(&mut self, row: usize, modified: bool, window: &mut Window, cx: &mut Context<Self>) {
        let results = self.search_results(&self.query(cx));
        let Some(entry) = results.get(row).and_then(|&i| self.entries.get(i)) else { return };
        let id = entry.id.clone();
        let new_tab = modified && !self.quick_note;
        self.close_search(window, cx);
        if new_tab { self.open_in_tab(&id, window, cx); }
        else { self.open(&id, window, cx); }
    }

    pub(crate) fn move_search_sel(&mut self, delta: isize, cx: &mut Context<Self>) {
        let q = self.query(cx);
        let n = self.search_results(&q).len();
        if n == 0 { self.search_sel = None; return; }
        let next = match self.search_sel {
            Some(i) => (i as isize + delta).rem_euclid(n as isize) as usize,
            None if delta > 0 => 0,
            None => n - 1,
        };
        self.search_sel = Some(next);
        let title = usize::from(q.is_empty());
        self.search_scroll.scroll_to_reveal_item(next + title);
        cx.notify();
    }

    /// Title hits first, then body hits; with no query, 最近浏览.
    fn search_results(&self, q: &str) -> Rc<Vec<usize>> {
        let mut cache = self.search_cache.borrow_mut();
        let hits = cache.results(&self.entries, q);
        if cache.rendered != cache.revision {
            self.search_scroll.set_measure_all(hits.len() <= 100);
            self.search_scroll.reset((hits.len() + usize::from(q.is_empty() && !hits.is_empty())).max(usize::from(!q.is_empty())));
            cache.rendered = cache.revision;
        }
        hits
    }

    fn search_row(&self, e: &Entry, ix: usize, q: &str, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let terms: Vec<_> = q.split_whitespace().collect();
        let summary = if terms.is_empty() { None } else {
            let cache = self.search_cache.borrow();
            cache.hits.get(ix).and_then(|&i| cache.texts.get(i))
                .filter(|(id, _)| *id == e.id && cache.query == q)
                .and_then(|(_, text)| text.summary(&terms))
        };
        // Result indices match keyboard selection.
        let row = ix;
        div()
            .id(("search-hit", ix))
            .flex_none()
            .w_full()
            .pt(px(8.))
            .pr(px(8.))
            .pb(px(8.))
            .pl(px(12.))
            .flex()
            .items_center()
            .rounded(px(ROW_RADIUS))
            .cursor_pointer()
            .when(self.search_sel == Some(row), |d| d.bg(Theme::fill_hover()))
            .on_hover(cx.listener(move |w, hovered: &bool, _, cx| {
                if *hovered && w.search_sel != Some(row) {
                    w.search_sel = Some(row);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |w, ev: &ClickEvent, window, cx| w.pick_search(row, ev.modifiers().secondary(), window, cx)))
            .child(entry_icon(e))
            .child(result_info(e, &terms, summary, INFO_W, window))
    }

    pub(crate) fn render_search(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.search_open {
            return None;
        }
        let q = self.query(cx);
        let has_text = !self.search.read(cx).text.is_empty();
        let results = self.search_results(&q);
        let recent = q.is_empty() && !results.is_empty();
        let vh = f32::from(window.viewport_size().height);

        let input = div()
            .flex_none()
            .h(px(46.))
            .pl(px(12.))
            .pr(px(8.))
            .flex()
            .items_center()
            .child(
                // The glyph's ink fills 14.6 of the 16px box; Lucide's fills 20/24.
                div()
                    .relative()
                    .flex_none()
                    .size(px(16.))
                    .ml(px(4.))
                    .mr(px(10.))
                    .child(icon("search", 17.5, Theme::icon()).absolute().top(px(-0.75)).left(px(-0.75))),
            )
            .child(div().flex_1().min_w_0().pl(px(2.)).flex().child(self.search.clone()))
            .when(has_text, |d| {
                d.child(input_button("search-clear", "search-clear", 18., Theme::text_disabled()).ml(px(8.)).on_click(cx.listener(
                    |w, _, window, cx| {
                        w.search.update(cx, |s, cx| s.set_text("", cx));
                        window.focus(&w.search.focus_handle(cx));
                        w.search_sel = Some(0);
                        w.search_scroll.scroll_to(ListOffset::default());
                        cx.notify();
                    },
                )))
            })
            ;

        let this = cx.entity();
        let list = gpui::list(self.search_scroll.clone(), move |i, window, cx| this.update(cx, |w, cx| {
            if recent && i == 0 {
                return div().flex_none().h(px(36.)).pt(px(2.)).px(px(12.)).flex().items_center()
                    .text_size(px(12.)).line_height(px(18.)).text_color(Theme::text_caption())
                    .child(crate::settings::tr("最近浏览", "Recently viewed")).into_any_element();
            }
            let row = i - usize::from(recent);
            match results.get(row).and_then(|&index| w.entries.get(index)) {
                Some(e) => w.search_row(e, row, &q, window, cx).into_any_element(),
                None => div().flex_none().py(px(8.)).px(px(18.)).text_size(px(12.)).line_height(px(18.))
                    .text_color(Theme::text_caption()).child(crate::settings::text("没有找到匹配的结果，尝试其他关键词进行搜索")).into_any_element(),
            }
        })).flex_1().min_h_0().pt(px(4.));

        let footer = div()
            .flex_none()
            .h(px(36.))
            .pl(px(14.))
            .pr(px(8.))
            .flex()
            .items_center()
            // GPUI clips children to the dialog's rect, not its rounded corners.
            .rounded_b(px(16.))
            .border_t_1()
            .border_color(Theme::line_divider())
            .bg(Theme::bg_overlay())
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(Theme::text_caption())
            .whitespace_nowrap()
            .overflow_hidden()
            .child(ui_text(crate::settings::tr("支持 ↑↓ 键选择、Enter 键打开", "Use ↑↓ to select, Enter to open")));

        let modal = div()
            .id("search-dialog")
            .occlude()
            .w(px(540.))
            .h(px(630f32.min(vh - 120.).max(200.)))
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(crate::theme::raised(Theme::bg_body()))
            .shadow(theme::shadow_dialog())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(input)
            .child(div().flex_none().h(px(1.)).bg(Theme::line_divider()))
            // The thumb sits in the list's right padding, over no row.
            .child(div().flex_1().min_h_0().relative().flex().flex_col()
                .child(div().flex_1().min_h_0().px(px(6.)).flex().flex_col().child(list))
                .child(self.home.search_scrollbar.render_list(&self.search_scroll)))
            .child(footer);

        Some(
            deferred(
                div()
                    .id("search-mask")
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .bg(scrim())
                    .on_mouse_down(MouseButton::Left, cx.listener(|w, _, window, cx| w.close_search(window, cx)))
                    .child(modal),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::store::{Entry, Meta};

    fn entry(id: &str, title: &str, body: &str) -> Entry {
        Entry { id: id.into(), title: title.into(), body: body.into(), meta: Meta::default(), icon: None, reminders: vec![], links: vec![] }
    }

    fn snippet(body: &str, terms: &[&str]) -> Option<super::Summary> {
        super::snippet(body, &body.to_lowercase(), terms)
    }

    #[test]
    fn cached_search_keeps_ranking_and_tracks_edits_and_reordering() {
        let mut entries = vec![entry("a", "First", "A NEEDLE in the body"), entry("b", "Needle title", "Other"), entry("c", "Third", "Other")];
        let mut cache = super::SearchCache::default();
        let hits = cache.results(&entries, "needle");
        assert_eq!(*hits, [1, 0]);
        assert!(std::rc::Rc::ptr_eq(&hits, &cache.results(&entries, "needle")));
        entries[0].body = "Removed".into();
        assert_eq!(*cache.results(&entries, "needle"), [1]);
        entries[2].title = "NEEDLE changed".into();
        entries.reverse();
        assert_eq!(*cache.results(&entries, "needle"), [0, 1]);
        entries.remove(1);
        assert_eq!(*cache.results(&entries, "needle"), [0]);
        assert!(!cache.texts.iter().any(|(id, _)| id == "b"));
    }

    #[test]
    fn extending_search_keeps_library_order_and_resets_after_edits() {
        let mut entries = [entry("a", "Other", "Notebook"), entry("b", "Note", "Notebook"), entry("c", "Notebook", "")];
        let mut cache = super::SearchCache::default();
        assert_eq!(*cache.results(&entries, "note"), [1, 2, 0]);
        assert!(cache.texts[1].1.lower_body.get().is_none());
        assert_eq!(*cache.results(&entries, "notebook"), [2, 0, 1]);
        assert_eq!(*cache.results(&entries, "notebook other"), [0]);
        assert!(cache.results(&entries, "notebook others").is_empty());
        entries[1].body = "Notebook otherside".into();
        assert_eq!(*cache.results(&entries, "notebook otherside"), [1]);
        assert_eq!(*cache.results(&entries, "note"), [1, 2, 0]);
        assert_eq!(*cache.results(&entries, "other"), [0, 1]);
    }

    #[test]
    fn cached_summary_tracks_query_and_body_changes() {
        let mut entries = [entry("a", "Note", "İstanbul\nNote here\nNotebook there")];
        let mut cache = super::SearchCache::default();
        let mut summary = |entries: &[Entry], q: &str| {
            assert_eq!(*cache.results(entries, q), [0]);
            let (text, hits) = cache.texts[0].1.summary(&[q]).unwrap();
            (text[hits[0].clone()].to_string(), text)
        };
        assert_eq!(summary(&entries, "note").0, "Note");
        assert_eq!(summary(&entries, "notebook"), ("Notebook".into(), "Notebook there".into()));
        entries[0].body = "New NOTEBOOK".into();
        assert_eq!(summary(&entries, "notebook"), ("NOTEBOOK".into(), "New NOTEBOOK".into()));
    }

    #[test]
    fn search_requires_every_term_in_the_same_document() {
        let entries = [
            entry("a", "正文命中", "关键词B 在第一段\n关键词A 在第二段"),
            entry("b", "关键词A 和关键词B", ""),
            entry("c", "关键词A", "这里有关键词B"),
            entry("d", "只有关键词A", ""),
            entry("e", "另一篇文档", "只有关键词B"),
            entry("f", "没有空格", "关键词A关键词B"),
        ];
        let mut cache = super::SearchCache::default();
        assert_eq!(*cache.results(&entries, "关键词a  \t\u{3000}关键词b"), [1, 0, 2, 5]);
        assert!(cache.results(&entries, "关键词a 关键词b 关键词c").is_empty());
    }

    #[test]
    fn snippet_context() {
        let (s, r) = snippet("first line\nsome long prefix text before the Needle here\nnext", &["needle"]).unwrap();
        assert_eq!(&s[r[0].clone()], "Needle");
        assert!(s.starts_with('…'));
        assert!(s.ends_with("\u{a0}\u{a0}\u{a0}next"));
        let (s, r) = snippet("中文内容测试内容", &["内容"]).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(&s[r[1].clone()], "内容");
        assert!(snippet("abc", &["x"]).is_none());
    }

    #[test]
    fn snippet_starts_at_the_earliest_term_and_highlights_each_term() {
        let (s, ranges) = snippet("上一段\n先出现词B\n后出现词A", &["词a", "词b"]).unwrap();
        assert!(s.starts_with("先出现词B"));
        let hits: Vec<_> = ranges.into_iter().map(|r| &s[r]).collect();
        assert_eq!(hits, ["词A", "词B"]);
    }

    #[test]
    fn unicode_hits_keep_original_byte_ranges() {
        let title = "İSTANBUL K ΟΣ";
        let lower = title.to_lowercase();
        for (query, original) in [("stanbul", "STANBUL"), ("i", "İ"), ("\u{307}", "İ"), ("k", "K"), ("ος", "ΟΣ")] {
            let hit = super::match_ranges(title, &lower, query).next().unwrap();
            assert_eq!(&title[hit], original);
        }
        let (text, hits) = snippet("Earlier paragraph\nİSTANBUL is here", &["stanbul"]).unwrap();
        assert_eq!(text, "İSTANBUL is here");
        assert_eq!(&text[hits[0].clone()], "STANBUL");
    }
}
