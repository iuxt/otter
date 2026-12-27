//! Review a pending pull in the remote tab. Choices are window-local drafts.
use super::*;
use crate::input::{TextField, TextFieldEvent};
use fdl_core::git::{MergeChoice as Choice, MergeConflict, MergeKind as Kind, MergePlan, MergeSide};

#[derive(Clone, Copy, PartialEq)]
enum Step { Overview, Edit(usize), Review }

pub(crate) struct MergeReview {
    plan: Arc<MergePlan>, step: Step, choices: Vec<Option<Choice>>, confirmed: Vec<bool>,
    field: Entity<TextField>, message: Entity<TextField>, _edit: Subscription,
    original: bool, parents: bool, stale: bool, cancel: bool,
}

impl GitPanel {
    pub(crate) fn check_merge(&mut self) {
        if let Some(review) = &mut self.merge {
            review.stale = self.status.as_ref().is_none_or(|s| !review.plan.matches(s));
        }
    }
}

impl MergeReview {
    pub(crate) fn new(plan: Arc<MergePlan>, cx: &mut Context<Workspace>) -> Self {
        let n = plan.conflicts().len();
        let field = cx.new(|cx| {
            let mut f = TextField::new(tr("输入合并结果", "Enter merged text"), cx);
            f.wrap = true; f.size = 15.; f.line_height = 24.; f
        });
        let message = cx.new(|cx| {
            let mut f = TextField::new(tr("提交说明", "Commit message"), cx);
            let text = if n == 0 { tr("合并远程更新", "Merge remote changes").to_string() }
                else { crate::localized_format!("合并远程更新，解决 {} 处冲突", "Merge remote changes and resolve {} conflicts", n) };
            f.set_text(&text, cx); f
        });
        let edit = cx.subscribe(&field, |w, field, event, cx| {
            if *event == TextFieldEvent::Changed && let Some(m) = w.git.as_mut().and_then(|p| p.merge.as_mut()) && let Step::Edit(i) = m.step
                && m.plan.conflicts()[i].editable {
                m.choices[i] = Some(Choice::edited(m.choices[i].as_ref(), field.read(cx).text.clone()));
                m.confirmed[i] = false;
                cx.notify();
            }
        });
        Self { plan, step: if n == 0 { Step::Review } else { Step::Overview }, choices: vec![None; n], confirmed: vec![false; n],
            field, message, _edit: edit, original: false, parents: false, stale: false, cancel: false }
    }

    fn can_submit(&self, cx: &App) -> bool {
        self.step == Step::Review && !self.stale && self.confirmed.iter().all(|b| *b) && !self.message.read(cx).is_composing()
    }

    pub(crate) fn matches_submission(&self, plan: &Arc<MergePlan>, choices: &[Choice], message: &str, cx: &App) -> bool {
        self.can_submit(cx) && Arc::ptr_eq(&self.plan, plan) && self.message.read(cx).text == message
            && self.choices.iter().map(Option::as_ref).eq(choices.iter().map(Some))
    }

    fn open(&mut self, i: usize, cx: &mut App) {
        self.step = Step::Edit(i);
        self.cancel = false;
        self.original = false;
        self.parents = false;
        let c = &self.plan.conflicts()[i];
        let value = match &self.choices[i] {
            Some(Choice::Edit(text) | Choice::EditRemote(text)) => text,
            Some(Choice::Remote) => &c.remote.text,
            _ if c.local.deleted => &c.remote.text,
            _ => &c.local.text,
        };
        self.field.update(cx, |f, cx| { f.multiline = c.kind == Kind::Body; f.set_text(value, cx); });
    }

    fn next(&mut self, cx: &mut App) {
        if let Some(i) = self.confirmed.iter().position(|done| !done) { self.open(i, cx); }
        else { self.step = Step::Review; }
    }

    fn description(&self, i: usize) -> String {
        let c = &self.plan.conflicts()[i];
        let choice = self.choices[i].as_ref();
        let label = match choice {
            Some(Choice::Local) => tr("采用本地", "Use local"),
            Some(Choice::Remote) => tr("采用远程", "Use remote"),
            Some(Choice::Both) => return both(c).to_string(),
            Some(Choice::Edit(text) | Choice::EditRemote(text)) => return format!("{} · {text}", tr("手动编辑", "Manual edit")),
            Some(Choice::Parent(p)) => return p.as_ref().and_then(|id| self.plan.parents().get(id)).cloned()
                .unwrap_or_else(|| tr("我的文档", "My documents").into()),
            None => return tr("请选择一个版本或编辑合并结果", "Choose a version or edit the result").into(),
        };
        let side = if choice == Some(&Choice::Local) { &c.local } else { &c.remote };
        format!("{label} · {}", side_text(side, c.kind))
    }
}

fn label(kind: Kind) -> &'static str {
    match kind {
        Kind::Body => tr("正文", "Content"), Kind::Title => tr("标题", "Title"), Kind::Parent => tr("文档位置", "Location"),
        Kind::Deletion => tr("删除与修改", "Delete vs edit"), Kind::Image => tr("图片", "Image"), Kind::Drawing => tr("画板", "Drawing"),
        Kind::Attachment => tr("附件", "Attachment"), Kind::Properties => tr("文档属性", "Properties"), Kind::File => tr("文件", "File"),
    }
}

fn both(c: &MergeConflict) -> &'static str {
    match c.kind {
        Kind::Deletion => tr("接受删除并另存副本", "Accept deletion and save a copy"),
        Kind::Body => tr("保留两份", "Keep both"),
        _ => tr("保留两份，远程副本放在文末", "Keep both, append remote copy"),
    }
}

fn side_text(side: &MergeSide, kind: Kind) -> String {
    if side.deleted { return tr("已删除", "Deleted").into() }
    if side.trashed { return format!("{} · {}", tr("已移入回收站", "Moved to Trash"), side.text) }
    if side.text.is_empty() && kind == Kind::Parent { return tr("我的文档", "My documents").into() }
    if side.text.is_empty() && kind == Kind::Title { return crate::settings::display_title("") }
    if side.text.is_empty() { return label(kind).into() }
    side.text.clone()
}

fn heading(name: impl Into<SharedString>) -> Div {
    div().flex_1().min_w_0().truncate().text_size(px(22.)).font_weight(FontWeight::BOLD).child(name.into())
}

fn caption(name: impl Into<SharedString>) -> Div {
    div().text_size(px(12.)).line_height(px(19.)).text_color(Theme::text_caption()).child(name.into())
}

fn indicator(done: bool) -> Div {
    let color = if done { Theme::diff_added() } else { theme::c(theme::craft::O350) };
    div().size(px(14.)).flex_none().rounded_full().border_1().border_color(color).flex().items_center().justify_center()
        .when(done, |d| d.child(ui::icon("check", 10., color)))
}

fn comparison(side: &MergeSide, other: Option<&MergeSide>, kind: Kind, remote: bool) -> Div {
    div().flex().flex_col().gap(px(6.))
        .when_some(side.context[0].as_ref(), |d, s| d.child(div().font_weight(FontWeight::SEMIBOLD).child(s.clone())))
        .child(compare_content(side, other, kind, remote))
        .when_some(side.context[1].as_ref(), |d, s| d.child(caption(s.clone())))
}

fn compare_content(side: &MergeSide, other: Option<&MergeSide>, kind: Kind, remote: bool) -> Div {
    let mut view = div().w_full().min_w_0().text_size(px(15.)).line_height(px(24.)).flex().flex_col().gap(px(6.));
    if let Some(src) = &side.preview {
        let image = if kind == Kind::Drawing { crate::editor::image::git_drawing_picture(src, "", 900.) }
            else { crate::editor::image::picture(std::path::Path::new(src), 900.) };
        view = view.child(image.w_full().h(px(180.)).object_fit(ObjectFit::Contain));
    }
    if !side.blocks.is_empty() && (side.blocks.len() != 1 || side.blocks[0].kind != crate::model::BlockKind::Text
        || side.blocks[0].text.runs.iter().any(|r| r.marks != Default::default()) || !side.blocks[0].children.is_empty()) {
        return view.children(side.blocks.iter().map(|b| block::formatted_block(b, &Default::default())))
    }
    let text = side_text(side, kind);
    if let Some(other) = other && !side.deleted && !other.deleted && matches!(kind, Kind::Body | Kind::Title) {
        let prefix: usize = text.chars().zip(other.text.chars()).take_while(|(a,b)| a == b).map(|(c,_)| c.len_utf8()).sum();
        let suffix: usize = text[prefix..].chars().rev().zip(other.text[prefix..].chars().rev()).take_while(|(a,b)| a == b).map(|(c,_)| c.len_utf8()).sum();
        if prefix + suffix < text.len() {
            let color = if remote { theme::c(theme::craft::O350).opacity(0.22) } else { Theme::selection() };
            let range = prefix..text.len() - suffix;
            return view.child(StyledText::new(text).with_highlights([(range, HighlightStyle { background_color: Some(color), ..Default::default() })]))
        }
    }
    view.child(text)
}

impl Workspace {
    fn merge_mut(&mut self, cx: &App) -> Option<&mut MergeReview> {
        if self.git_busy(cx) { return None }
        self.git.as_mut()?.merge.as_mut()
    }

    fn submit_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.merge_mut(cx).filter(|m| m.can_submit(cx)) else { return };
        let Some(choices) = m.choices.iter().cloned().collect::<Option<Vec<_>>>() else { return };
        let action = SyncAction::Merge(m.plan.clone(), choices, m.message.read(cx).text.clone());
        self.git_sync(action, window, cx);
    }

    fn merge_choice(&mut self, i: usize, choice: Choice, cx: &mut Context<Self>) {
        if let Some(m) = self.merge_mut(cx) {
            m.confirmed[i] = false;
            m.choices[i] = Some(choice);
            m.open(i, cx);
            cx.notify();
        }
    }

    pub(super) fn render_merge(&self, m: &MergeReview, cx: &mut Context<Self>) -> Div {
        let items = m.plan.conflicts();
        let done = m.confirmed.iter().filter(|&&b| b).count();
        let busy = self.git_busy(cx);
        let mut list = div().id("git-merge-list").flex_1().min_h_0().overflow_y_scroll().px(px(8.));
        for (i, item) in items.iter().enumerate() {
            let selected = m.step == Step::Edit(i);
            list = list.child(div().id(("merge-item", i)).w_full().flex().items_center().gap(px(10.)).p(px(12.)).rounded(px(8.))
                .when(selected, |d| d.bg(Theme::block_selected())).when(!selected, |d| d.hover(|s| s.bg(Theme::fill_hover())))
                .child(ui::icon("file-text", 16., Theme::icon()))
                .child(div().flex_1().min_w_0().child(div().truncate().font_weight(FontWeight::MEDIUM).child(item.title.clone()))
                    .child(caption(label(item.kind))))
                .child(indicator(m.confirmed[i]))
                .when(!busy, |d| d.cursor_pointer().on_click(cx.listener(move |w, _, _, cx| {
                    if let Some(m) = w.merge_mut(cx) { m.open(i, cx); cx.notify(); }
                }))));
        }
        for (i, name) in m.plan.automatic().iter().enumerate() {
            list = list.child(div().id(("merge-auto", i)).p(px(12.)).flex().items_center().gap(px(10.))
                .child(ui::icon("file-text", 16., Theme::icon()))
                .child(div().flex_1().min_w_0().child(div().truncate().child(name.clone())).child(caption(tr("自动合并", "Auto-merge")))));
        }
        let left = div().w(px(256.)).max_w(relative(0.36)).flex_none().flex().flex_col().border_r_1().border_color(Theme::line_border())
            .child(div().p(px(18.)).flex().flex_wrap().gap(px(6.)).items_center().justify_between()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(if items.is_empty() { tr("合并远程更新", "Merge remote changes") } else { tr("解决冲突", "Resolve conflicts") }))
                .when(!items.is_empty(), |d| d.child(caption(crate::localized_format!("{} / {} 已确认", "{} / {} confirmed", done, items.len())))))
            .child(list)
            .child(div().p(px(14.)).flex().flex_wrap().gap(px(8.))
                .child(ui::secondary_button("merge-later", tr("稍后处理", "Later")).when(!busy, |d| d.on_click(cx.listener(|w, _, _, cx| {
                    if let Some(p) = &mut w.git { p.switch_git_view(GitView::Local); cx.notify(); }
                }))))
                .child(ui::secondary_button("merge-cancel", if m.cancel { tr("确认丢弃选择", "Discard choices") } else { tr("取消合并", "Cancel merge") }).when(!busy, |d| d.on_click(cx.listener(|w, _, window, cx| {
                    let Some(m) = w.merge_mut(cx) else { return };
                    if !m.cancel && m.choices.iter().any(Option::is_some) {
                        m.cancel = true; cx.notify(); return
                    }
                    if let Some(p) = &mut w.git { p.merge = None; }
                    w.git_action(Action::Refresh { report_error: true }, window, cx);
                })))));
        let mut main = div().flex_1().min_w_0().flex().flex_col();
        if m.stale {
            main = main.child(div().p(px(16.)).text_color(Theme::danger())
                .child(tr("版本或工作区已变化，请取消合并并重新拉取。", "The versions or working tree changed. Cancel this merge and pull again.")));
        }
        let mut footer = div().flex_none().flex().flex_wrap().gap(px(8.)).items_center().justify_between().p(px(16.)).border_t_1().border_color(Theme::line_border());
        let body = match m.step {
            Step::Edit(i) => {
                let enabled = !busy && m.choices[i].is_some() && !m.field.read(cx).is_composing();
                footer = footer.child(caption(tr("确认后仍可修改", "You can revise this later")))
                    .child(ui::primary_button("merge-next", tr("确认并继续", "Confirm and continue"))
                        .when(!enabled, |d| d.opacity(0.45)).when(enabled, |d| d.on_click(cx.listener(move |w, _, _, cx| {
                            if let Some(m) = w.merge_mut(cx) { m.confirmed[i] = true; m.next(cx); cx.notify(); }
                        }))));
                self.merge_editor(m, i, cx)
            }
            Step::Overview | Step::Review => {
                let review = m.step == Step::Review;
                if review {
                    let enabled = !busy && m.can_submit(cx);
                    let (hint, action) = if m.plan.is_draft() {
                        (tr("拉取后，本地修改仍未提交。", "Local edits will remain uncommitted."), tr("应用并拉取", "Apply and pull"))
                    } else {
                        (tr("仅提交到本地，不会自动推送。", "Commits locally without pushing."), tr("合并并提交", "Merge and commit"))
                    };
                    footer = footer.child(caption(hint))
                        .child(ui::primary_button("merge-submit", action)
                            .when(!enabled, |d| d.opacity(0.45)).when(enabled, |d| d.on_click(cx.listener(|w, _, window, cx| w.submit_merge(window, cx)))));
                } else {
                    footer = footer.child(div()).child(ui::primary_button("merge-resolve", tr("解决冲突", "Resolve conflicts"))
                        .when(!busy, |d| d.on_click(cx.listener(|w, _, _, cx| { if let Some(m) = w.merge_mut(cx) { m.next(cx); cx.notify(); } }))));
                }
                self.merge_summary(m, review, busy, cx)
            }
        };
        div().flex_1().min_h_0().flex().text_size(px(13.)).child(left).child(main.child(body).child(footer))
    }

    fn merge_summary(&self, m: &MergeReview, review: bool, busy: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let items = m.plan.conflicts();
        let title = if review { tr("确认合并", "Review merge") } else { tr("拉取已暂停", "Pull paused") };
        let hint = if items.is_empty() { tr("双方的修改可以自动合并。确认后将创建本地合并提交。", "Changes can be combined automatically. Confirm to create a local merge commit.").to_string() }
            else if review { crate::localized_format!("{} 处冲突已确认，仍可返回修改。", "{} conflicts confirmed. You can still revise them.", items.len()) }
            else { crate::localized_format!("有 {} 处冲突需要确认，本地文档尚未更改。", "{} conflicts need review. Local notes are unchanged.", items.len()) };
        let mut body = div().id(if review { "merge-review" } else { "merge-overview" }).flex_1().min_h_0().overflow_y_scroll().p(px(26.))
            .child(div().flex().items_center().gap(px(10.)).child(indicator(review)).child(heading(title)))
            .child(caption(hint).mt(px(8.)).mb(px(20.)));
        for (i, item) in items.iter().enumerate() {
            let detail = if review { m.description(i) } else { match item.kind {
                Kind::Body => tr("同一处正文被修改", "Both sides edited the same content"),
                Kind::Title => tr("文档被改成了不同的标题", "Different titles"),
                Kind::Parent => tr("需要确认文档位置", "Choose a document location"),
                Kind::Deletion => tr("一边删除，另一边修改", "Deleted on one side and edited on the other"),
                _ => label(item.kind),
            }.to_string() };
            body = body.child(div().id(("merge-review-item", i)).w_full().py(px(14.)).flex().items_center().gap(px(10.))
                .border_b_1().border_color(Theme::line_border())
                .child(ui::icon("file-text", 16., Theme::icon()))
                .child(div().flex_1().min_w_0().child(div().truncate().font_weight(FontWeight::MEDIUM).child(item.title.clone()))
                    .child(caption(detail).mt(px(4.)).truncate()))
                .child(div().text_color(Theme::primary()).child(if review { tr("修改", "Edit") } else { tr("查看", "View") }))
                .when(!busy, |d| d.cursor_pointer().hover(|s| s.bg(Theme::fill_hover()))
                    .on_click(cx.listener(move |w, _, _, cx| { if let Some(m) = w.merge_mut(cx) { m.open(i, cx); cx.notify(); } }))));
        }
        body.when(review && !m.plan.is_draft(), |d| d.child(div().mt(px(24.)).mb(px(8.)).child(tr("提交说明", "Commit message")))
            .child(div().p(px(10.)).rounded(px(7.)).border_1().border_color(Theme::line_border())
                .map(|d| if busy { d.child(div().truncate().child(m.message.read(cx).text.clone())) } else { d.child(m.message.clone()) })))
    }

    fn merge_editor(&self, m: &MergeReview, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        let items = m.plan.conflicts();
        let c = &items[i];
        let mut header = div().flex().flex_wrap().items_center().gap(px(8.)).child(heading(c.title.clone()));
        if c.base.is_some() {
            header = header.child(ui::secondary_button("merge-base", if m.original { tr("收起原文", "Hide original") } else { tr("查看原文", "Show original") })
                .on_click(cx.listener(|w, _, _, cx| { if let Some(m) = w.merge_mut(cx) { m.original = !m.original; cx.notify(); } })));
        }
        let mut body = div().id(("merge-editor", i)).flex_1().min_h_0().overflow_y_scroll().p(px(22.))
            .child(header).child(caption(format!("{} · {} / {}", label(c.kind), i + 1, items.len())).mt(px(6.)).mb(px(20.)));
        if m.original && let Some(side) = &c.base {
            body = body.child(div().p(px(12.)).mb(px(16.)).rounded(px(8.)).bg(Theme::block_bg_area())
                .child(caption(tr("共同祖先", "Merge base"))).child(comparison(side, None, c.kind, false)));
        }
        let mut sides = div().flex().flex_wrap().gap(px(14.)).w_full();
        for remote in [false, true] {
            let (side, other, name, button, choice) = if remote {
                (&c.remote, &c.local, tr("远程版本", "Remote version"), tr("采用远程", "Use remote"), Choice::Remote)
            } else { (&c.local, &c.remote, tr("本地版本", "Local version"), tr("采用本地", "Use local"), Choice::Local) };
            let selected = m.choices[i].as_ref() == Some(&choice);
            sides = sides.child(div().flex_grow().flex_shrink().flex_basis(px(240.)).min_w_0()
                .child(div().flex().items_center().flex_wrap().gap(px(6.)).justify_between().pb(px(9.)).mb(px(12.)).border_b_1().border_color(Theme::line_border())
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(ui::secondary_button(if remote { "merge-remote" } else { "merge-local" }, button)
                        .when(selected, |d| d.text_color(Theme::primary()).border_color(Theme::primary()))
                        .on_click(cx.listener(move |w, _, _, cx| w.merge_choice(i, choice.clone(), cx)))))
                .child(comparison(side, Some(other), c.kind, remote)));
        }
        let mut actions = div().mt(px(28.)).flex().items_center().flex_wrap().gap(px(10.))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(tr("合并结果", "Merged result")));
        if c.both {
            actions = actions.child(ui::secondary_button("merge-both", both(c))
                .when(m.choices[i] == Some(Choice::Both), |d| d.text_color(Theme::primary()).border_color(Theme::primary()))
                .on_click(cx.listener(move |w, _, _, cx| w.merge_choice(i, Choice::Both, cx))));
        }
        if c.kind == Kind::Parent {
            actions = actions.child(ui::secondary_button("merge-move", tr("其他位置", "Other location"))
                .on_click(cx.listener(|w, _, _, cx| { if let Some(m) = w.merge_mut(cx) { m.parents = !m.parents; cx.notify(); } })));
        }
        let detail = if matches!(m.choices[i], Some(Choice::Edit(_) | Choice::EditRemote(_))) { tr("手动编辑", "Manual edit").to_string() }
            else { m.description(i) };
        body = body.child(sides).child(actions).child(caption(detail).mt(px(10.)).truncate());
        if m.parents {
            let mut list = div().id("merge-parents").max_h(px(200.)).overflow_y_scroll().mt(px(10.));
            let root = (None, tr("我的文档", "My documents").to_string());
            for (j, (parent, title)) in std::iter::once(root).chain(m.plan.parents().iter().filter(|(id, _)| **id != c.id)
                .map(|(id, name)| (Some(id.clone()), name.clone()))).enumerate() {
                list = list.child(div().id(("merge-parent", j)).p(px(8.)).rounded(px(6.)).cursor_pointer().hover(|s| s.bg(Theme::fill_hover()))
                    .child(title).on_click(cx.listener(move |w, _, _, cx| w.merge_choice(i, Choice::Parent(parent.clone()), cx))));
            }
            body = body.child(list);
        }
        if c.editable && m.choices[i] != Some(Choice::Both) && !matches!(&m.choices[i], Some(Choice::Local) if c.local.deleted)
            && !matches!(&m.choices[i], Some(Choice::Remote) if c.remote.deleted) {
            body = body.child(div().mt(px(10.)).min_h(px(if c.kind == Kind::Body { 112. } else { 42. })).p(px(12.)).rounded(px(8.))
                .border_1().border_color(Theme::line_border()).cursor_text()
                .on_mouse_down(MouseButton::Left, cx.listener(|w, _, window, cx| {
                    if let Some(m) = w.merge_mut(cx) { window.focus(&m.field.read(cx).focus_handle(cx)); }
                })).child(m.field.clone()));
        }
        body
    }
}

#[cfg(feature = "devtools")]
pub(crate) fn check_merge_windows(phase: &str, cx: &mut App) {
    let windows: Vec<_> = cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()).collect();
    let main = *windows.iter().find(|w| !w.read(cx).unwrap().quick_note).unwrap();
    match phase {
        "peer" => {
            let id = main.read(cx).unwrap().entries[0].id.clone();
            let peer = cx.open_window(WindowOptions { focus: false, show: false, ..Default::default() }, |window, cx| {
                cx.new(|cx| Workspace::new_document_window(Some(id), window, cx))
            }).unwrap();
            peer.update(cx, |w, _, cx| w.init_git_panel(cx)).unwrap();
        }
        "cancelled" => {
            assert_eq!(windows.len(), 2);
            assert!(windows.iter().all(|w| w.read(cx).unwrap().git.as_ref().unwrap().merge.is_none()));
        }
        "protected" => {
            let peer = windows.into_iter().find(|w| *w != main).unwrap();
            peer.update(cx, |w, window, cx| {
                assert!(w.git.as_ref().unwrap().merge.is_none() && !w.git_busy(cx));
                w.git_sync(SyncAction::Pull, window, cx);
                assert!(!w.git_busy(cx));
                window.remove_window();
            }).unwrap();
            let draft = main.read(cx).unwrap().git.as_ref().unwrap().merge.as_ref().unwrap();
            assert!(draft.choices.iter().any(|c| matches!(c, Some(Choice::Edit(_) | Choice::EditRemote(_)))));
        }
        "submit" => main.update(cx, |w, window, cx| {
            let m = w.merge_mut(cx).unwrap();
            let choices = m.choices.clone();
            w.submit_merge(window, cx);
            assert!(w.git_busy(cx) && w.merge_mut(cx).is_none());
            w.merge_choice(0, Choice::Remote, cx);
            let m = w.git.as_ref().unwrap().merge.as_ref().unwrap();
            assert!(m.step == Step::Review && m.choices == choices && !m.message.read(cx).is_focused(window));
        }).unwrap(),
        _ => panic!("unknown merge check {phase}"),
    }
    eprintln!("merge-windows: {phase} checked");
}
