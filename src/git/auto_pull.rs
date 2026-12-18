use super::*;
use crate::shared_store::SharedStore;
use fdl_core::git::{Diverged, DraftConflict, PreparedPull};
use std::time::Duration;

pub(super) const INTERVALS: [u32; 6] = [0, 1, 5, 15, 30, 60];

#[derive(Clone, Copy, PartialEq)]
enum Pending { Review, Draft, Staged }

#[derive(Default)]
struct AutoPull {
    minutes: u32, has_remote: bool, auth: Auth, error: Option<String>,
    pending: Option<Pending>, revision: u64, running: bool, timer: Option<Task<()>>,
}
impl Global for AutoPull {}

pub(crate) fn start_auto_pull(cx: &mut App) {
    let root = cx.global::<SharedStore>().library_root();
    if let Ok(config) = LibraryRepo::settings_at(&root) { configure(&config, Auth::environment(), cx); }
}

pub(crate) fn pull_pending(cx: &App) -> bool { cx.try_global::<AutoPull>().is_some_and(|s| s.pending.is_some()) }

pub(crate) fn pull_hint(cx: &App) -> Option<&'static str> {
    match cx.try_global::<AutoPull>()?.pending? {
        Pending::Review => None,
        Pending::Draft => Some(tr("自动拉取有冲突。点击「拉取全部更新」手动处理。", "Automatic pull found conflicts. Select Pull all updates to resolve them.")),
        Pending::Staged => Some(tr("自动拉取已暂停。请检查「本地」中的暂存内容，再手动拉取。", "Automatic pull paused. Check staged changes in Local, then pull manually.")),
    }
}

pub(super) fn mark_pending(pending: bool, cx: &mut App) {
    let state = cx.default_global::<AutoPull>();
    state.pending = pending.then_some(Pending::Review);
    state.revision += 1;
    cx.refresh_windows();
}

pub(super) fn settings(cx: &App) -> (u32, Option<String>) {
    cx.try_global::<AutoPull>().map(|state| (state.minutes, state.error.clone())).unwrap_or_default()
}

pub(super) fn configure(config: &Config, auth: Auth, cx: &mut App) {
    cx.default_global::<AutoPull>().auth = auth;
    update_settings(config, cx);
}

pub(super) fn update_settings(config: &Config, cx: &mut App) {
    let state = cx.default_global::<AutoPull>();
    state.minutes = if INTERVALS.contains(&config.auto_pull_minutes) { config.auto_pull_minutes } else { 0 };
    state.has_remote = !config.remote.is_empty();
    reschedule(cx);
    cx.refresh_windows();
}

pub(super) fn set_auth(auth: Auth, cx: &mut App) {
    cx.default_global::<AutoPull>().auth = auth;
    reschedule(cx);
    cx.refresh_windows();
}

fn reschedule(cx: &mut App) {
    let state = cx.global_mut::<AutoPull>();
    state.pending = None;
    state.error = None;
    state.revision += 1;
    state.timer = None;
    schedule(cx);
}

fn schedule(cx: &mut App) {
    let state = cx.global::<AutoPull>();
    if state.running || state.minutes == 0 || !state.has_remote { return }
    let delay = Duration::from_secs(u64::from(state.minutes) * 60);
    let timer = cx.spawn(async move |cx| {
        cx.background_executor().timer(delay).await;
        let _ = cx.update(start_attempt);
    });
    cx.global_mut::<AutoPull>().timer = Some(timer);
}

fn start_attempt(cx: &mut App) {
    let store = cx.global::<SharedStore>();
    if store.file_task_busy() { return schedule(cx) }
    let root = store.library_root();
    let state = cx.global_mut::<AutoPull>();
    state.running = true;
    let (revision, auth) = (state.revision, state.auth.clone());
    let task = cx.background_executor().spawn(async move { LibraryRepo::open(&root)?.prepare_auto_pull(&auth) });
    cx.spawn(async move |cx| {
        let result: anyhow::Result<bool> = async {
            let Some(pull) = task.await? else { return Ok(true) };
            let Some(task) = cx.update(|cx| {
                if cx.global::<AutoPull>().revision != revision { return None }
                apply_when_idle(pull, cx)
            })? else { return Ok(false) };
            let (guard, baselines, writer, status, result) = task.await;
            cx.update(|cx| {
                drop(guard);
                cx.refresh_windows();
                if matches!(result, Ok(true)) { refresh_windows(Some(writer), status, &baselines, cx); }
                else if status.is_some() { refresh_windows(None, status, &baselines, cx); }
                result
            })?
        }.await;
        let _ = cx.update(|cx| finish(revision, result, cx));
    }).detach();
}

fn apply_when_idle(pull: PreparedPull, cx: &mut App) -> Option<Task<ApplyResult>> {
    let store = cx.global::<SharedStore>().clone();
    if store.file_task_busy() { return None }
    let mut baselines = HashMap::new();
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
        handle.update(cx, |w, _, cx| {
            if w.unsaved || w.git.as_ref().is_some_and(|p| p.merge.is_some()) || w.history.is_some() || w.drawing_open(cx) || w.tree_writes_pending() || w.file_history.busy
                || w.rename.is_some() || w.move_dlg.is_some() || w.confirm.is_some()
                || w.editor.as_ref().is_some_and(|e| e.read(cx).marked.is_some()) { return None }
            if let Some(id) = &w.current && let Some(body) = store.edit_baseline(id) { baselines.insert(id.clone(), body); }
            Some(())
        }).ok().flatten()?;
    }
    let guard = store.begin_file_task()?;
    let mut writer = store.tree_writer();
    cx.refresh_windows();
    Some(cx.background_executor().spawn(async move {
        let result = writer.git_apply_auto_pull(pull);
        let status = if matches!(result, Ok(true)) || result.as_ref().is_err_and(|e| e.is::<DraftConflict>()) {
            LibraryRepo::open(writer.library_root()).and_then(|repo| repo.status()).ok()
        } else { None };
        (guard, baselines, writer, status, result)
    }))
}

type ApplyResult = (crate::shared_store::FileTaskGuard, HashMap<String, Arc<String>>, crate::store::Store, Option<Status>, anyhow::Result<bool>);

fn refresh_windows(writer: Option<crate::store::Store>, status: Option<Status>, baselines: &HashMap<String, Arc<String>>, cx: &mut App) {
    let changed = writer.is_some();
    if let Some(writer) = writer { cx.global::<SharedStore>().receive_tree(writer); }
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
        let _ = handle.update(cx, |w, window, cx| {
            if changed { w.refresh_after_git(None, baselines, window, cx); }
            if let Some(panel) = &mut w.git {
                panel.set_status(status.clone());
                w.reload_git_preview(window, cx);
            }
        });
    }
}

// A skipped attempt (busy window or changed snapshot) cannot clear a previous conflict.
fn finish(revision: u64, result: anyhow::Result<bool>, cx: &mut App) {
    let state = cx.global_mut::<AutoPull>();
    state.running = false;
    if state.revision == revision {
        let previous = state.pending;
        let mut error = None;
        match result {
            Ok(true) => state.pending = None,
            Ok(false) => {},
            Err(e) if e.is::<Diverged>() => state.pending = Some(Pending::Review),
            Err(e) => match e.downcast_ref::<DraftConflict>() {
                Some(DraftConflict::Working) => state.pending = Some(Pending::Draft),
                Some(_) => state.pending = Some(Pending::Staged),
                None => error = Some(format!("{e:#}")),
            },
        }
        let notify = state.pending != previous && matches!(state.pending, Some(Pending::Draft | Pending::Staged));
        if state.pending != previous || state.error != error {
            state.error = error;
            cx.refresh_windows();
        }
        if notify {
            for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
                let _ = handle.update(cx, |w, window, cx| {
                    if window.is_window_active() {
                        w.show_toast_kind(ui::ToastKind::Info, tr("自动拉取已暂停，请到「Git 变更」手动处理。", "Automatic pull paused. Review conflicts in Git changes."), cx);
                    }
                });
            }
        }
    }
    schedule(cx);
}
