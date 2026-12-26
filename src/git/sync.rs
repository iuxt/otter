//! Manual sync outlives the initiating window. Only the final checkout is a file task.
use super::*;
use fdl_core::git::{PullPlan, PullUpdate};
use ui::ToastKind;

#[derive(Default)]
struct ManualSync(bool);
impl Global for ManualSync {}

pub(super) fn sync_busy(cx: &App) -> bool { cx.try_global::<ManualSync>().is_some_and(|s| s.0) }

pub(crate) enum SyncAction { Push, Pull, Merge(Arc<MergePlan>, Vec<MergeChoice>, String) }

fn other_review() -> &'static str {
    tr("请在另一个窗口的「Git 变更」中继续或取消合并。", "Continue or cancel the merge in Git changes in the other window.")
}

enum Outcome { Pushed, Pulled(&'static str), Review(Arc<MergePlan>) }

impl Workspace {
    pub(crate) fn git_sync(&mut self, action: SyncAction, window: &mut Window, cx: &mut Context<Self>) {
        self.when_git_ready(window, cx, move |w, window, cx| {
            if matches!(action, SyncAction::Pull) {
                if let Some(panel) = &mut w.git && panel.merge.is_some() {
                    panel.switch_git_view(GitView::Remote);
                    cx.notify();
                    return
                }
                if cx.windows().into_iter().filter(|h| h.window_id() != window.window_handle().window_id())
                    .filter_map(|h| h.downcast::<Workspace>()).any(|h| h.read(cx).is_ok_and(|w| w.git.as_ref().is_some_and(|p| p.merge.is_some()))) {
                    return w.show_toast_kind(ToastKind::Info, other_review(), cx)
                }
            }
            // Waiting for a settings write may have allowed edits or cancellation.
            if let SyncAction::Merge(plan, choices, message) = &action {
                let Some(m) = w.git.as_ref().and_then(|p| p.merge.as_ref()) else { return };
                if !m.matches_submission(plan, choices, message, cx) { return }
                window.focus(&w.focus);
            }
            // Push reads committed objects only. It needn't interrupt edits or history previews.
            if !matches!(action, SyncAction::Push) && w.flush_git_windows(window, cx).is_none() { return }
            start(action, w.git.as_ref().unwrap().auth(cx), window, cx);
        });
    }
}

fn start(action: SyncAction, auth: Auth, window: &Window, cx: &mut Context<Workspace>) {
    let root = cx.global::<SharedStore>().library_root();
    let origin = window.window_handle().window_id();
    cx.default_global::<ManualSync>().0 = true;
    cx.refresh_windows();
    let path = root.clone();
    let task = cx.background_executor().spawn(async move {
        let repo = LibraryRepo::open(&path)?;
        match action {
            SyncAction::Push => { repo.push(&auth)?; Ok((None, Outcome::Pushed)) },
            SyncAction::Pull => {
                let done = Outcome::Pulled(tr("已与远端同步", "Up to date with remote"));
                match repo.prepare_manual_pull(&auth)? {
                    PullPlan::Current => Ok((None, done)),
                    PullPlan::Review(plan) => Ok((None, Outcome::Review(plan))),
                    PullPlan::Apply(update) => Ok((Some(update), done)),
                }
            },
            SyncAction::Merge(review, choices, message) => {
                let update = repo.prepare_merge(&review, &choices, &message, &auth)?;
                let notice = if review.is_draft() { tr("已拉取远程更新", "Pulled remote changes") }
                    else { tr("已合并并提交到本地", "Merged and committed locally") };
                Ok((Some(update), Outcome::Pulled(notice)))
            },
        }
    });
    cx.spawn(async move |_, cx| {
        let result = match task.await {
            Ok((Some(update), done)) => apply(update, cx).await.map(|_| done),
            Ok((None, done)) => Ok(done),
            Err(error) => Err(error),
        };
        let status = cx.background_executor().spawn(async move { LibraryRepo::open(&root)?.status() }).await.ok();
        let _ = cx.update(|cx| finish(origin, result, status, cx));
    }).detach();
}

async fn apply(update: Box<PullUpdate>, cx: &mut AsyncApp) -> anyhow::Result<()> {
    let (guard, baselines, mut writer) = cx.update(|cx| begin_pull(true, cx))?
        .ok_or_else(|| anyhow::anyhow!("同步期间本地文档库发生变化，请重试"))?;
    let writer = cx.background_executor().spawn(async move {
        writer.git_apply_update(&update)?;
        anyhow::Ok(writer)
    }).await;
    cx.update(|cx| {
        drop(guard);
        cx.refresh_windows();
        cx.global::<SharedStore>().receive_tree(writer?);
        for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
            let _ = handle.update(cx, |w, window, cx| w.refresh_after_git(None, &baselines, window, cx));
        }
        Ok(())
    })?
}

fn finish(origin: WindowId, result: anyhow::Result<Outcome>, status: Option<Status>, cx: &mut App) {
    cx.global_mut::<ManualSync>().0 = false;
    let pulling = matches!(result, Ok(Outcome::Pulled(_) | Outcome::Review(_)));
    let (kind, msg) = match &result {
        Ok(Outcome::Pushed) => (ToastKind::Success, tr("已推送到远端", "Pushed to remote").to_string()),
        Ok(Outcome::Pulled(notice)) => (ToastKind::Success, notice.to_string()),
        Ok(Outcome::Review(_)) => (ToastKind::Info, tr("拉取已暂停，请到「Git 变更」确认合并。", "Pull paused. Review the merge in Git changes.").to_string()),
        Err(error) => (ToastKind::Error, crate::settings::diagnostic(&format!("{error:#}"))),
    };
    if pulling { auto_pull::mark_pending(matches!(result, Ok(Outcome::Review(_))), cx); }
    let windows: Vec<_> = cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()).collect();
    let active = cx.active_window().map(|w| w.window_id());
    let toast = windows.iter().find(|w| Some(w.window_id()) == active)
        .or_else(|| windows.iter().find(|w| w.window_id() == origin)).or_else(|| windows.first()).copied();
    // Only one window owns the draft. Fall back to the active window if the initiator closed.
    let owner = windows.iter().find(|w| w.window_id() == origin).copied().or(toast);
    for handle in windows {
        let _ = handle.update(cx, |w, window, cx| {
            let owns_review = Some(handle) == owner && matches!(result, Ok(Outcome::Review(_)));
            if owns_review { w.init_git_panel(cx); }
            if let Some(panel) = &mut w.git {
                panel.remote_refresh = None;
                if let Some(status) = &status { panel.set_status(Some(status.clone())); }
                if pulling && Some(handle) == owner {
                    panel.merge = match &result {
                        Ok(Outcome::Review(plan)) => Some(crate::git_panel::MergeReview::new(plan.clone(), cx)),
                        _ => None,
                    };
                    panel.check_merge();
                    if w.view == crate::app::View::Git && panel.view != GitView::History {
                        panel.switch_git_view(GitView::Remote);
                    }
                }
                w.reload_git_preview(window, cx);
            }
            if Some(handle) == toast {
                let elsewhere = matches!(result, Ok(Outcome::Review(_))) && !owns_review;
                w.show_toast_kind(kind, if elsewhere { other_review() } else { &msg }, cx);
            }
        });
    }
    cx.refresh_windows();
}
