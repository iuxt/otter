//! Library Git settings. All repository and network work runs off the UI thread.
use crate::{app::Workspace, editor::core::Core, input::{Secret, TextField, TextFieldEvent}, settings::tr, shared_store::{FileTaskGuard, SharedStore}, theme::{self, Theme}, ui};
use async_lock::Mutex;
use fdl_core::git::{Auth, Config, LibraryRepo, Status, StatusCache, MergePlan, MergeChoice};
use gpui::{prelude::FluentBuilder, *};
use std::{collections::{BTreeMap, BTreeSet, HashMap}, sync::Arc, time::Duration};

mod auto_pull;
mod sync;
pub(crate) use sync::SyncAction;
pub(crate) use auto_pull::{start_auto_pull, pull_pending, pull_hint};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GitView { Local, Remote, History }

pub(crate) struct GitPanel {
    name: Entity<TextField>, email: Entity<TextField>, remote: Entity<TextField>, lfs: Entity<TextField>,
    ssh_key: Entity<TextField>, ssh_passphrase: Entity<TextField>, lfs_ca_info: Entity<TextField>,
    lfs_client_cert: Entity<TextField>, lfs_client_key: Entity<TextField>,
    username: Entity<TextField>, token: Entity<TextField>, pub(super) message: Entity<TextField>,
    auto_pull_minutes: Option<u32>,
    pub(super) merge: Option<crate::git_panel::MergeReview>,
    pub(super) status: Option<Status>, settings_errors: BTreeMap<&'static str, String>,
    _settings_subs: Vec<Subscription>,
    status_cache: StatusCache, pub(super) remote_refresh: Option<(Arc<str>, bool)>,
    pub(super) view: GitView, pub(super) history: crate::git_panel::GitHistory, pub(super) other_selected: Option<String>,
    pub(super) selected: Option<String>, pub(super) preview: Option<crate::git_panel::GitPreview>, pub(super) loading: bool,
    pub(super) source: bool, pub(super) request: Arc<()>,
    pub(super) files: std::rc::Rc<crate::git_panel::GitFiles>, pub(super) file_scroll: ListState,
    pub(super) preview_task: Option<Task<()>>, pub(super) preview_lock: Arc<async_lock::Mutex<()>>,
}

#[derive(Clone)]
pub(crate) enum Action { Enable, Refresh { report_error: bool }, Commit, StageAll, UnstageAll, Stage(String), Unstage(String), Discard(Arc<fdl_core::git::DiscardPlan>) }

#[derive(Default)]
struct SettingsWrite {
    tail: Option<Arc<Mutex<()>>>,
    fields: HashMap<&'static str, Arc<Mutex<()>>>,
}
impl Global for SettingsWrite {}

pub(crate) fn pending_settings(cx: &App) -> Option<Arc<Mutex<()>>> {
    let tail = cx.try_global::<SettingsWrite>()?.tail.as_ref()?;
    tail.try_lock().is_none().then(|| tail.clone())
}

type Baselines = HashMap<String, Arc<String>>;

// Recheck every open window after the download, including tabs opened mid-transfer.
fn begin_pull(manual: bool, cx: &mut App) -> Option<(FileTaskGuard, Baselines, crate::store::Store)> {
    let store = cx.global::<SharedStore>().clone();
    if store.file_task_busy() { return None }
    let mut baselines = HashMap::new();
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Workspace>()) {
        handle.update(cx, |w, _, cx| {
            if w.unsaved || (!manual && w.git.as_ref().is_some_and(|p| p.merge.is_some())) || w.history.is_some() || w.drawing_open(cx) || w.tree_writes_pending() || w.file_history.busy
                || w.rename.is_some() || w.move_dlg.is_some() || w.confirm.is_some()
                || w.editor.as_ref().is_some_and(|e| e.read(cx).marked.is_some()) { return None }
            if let Some(id) = &w.current && let Some(body) = store.edit_baseline(id) { baselines.insert(id.clone(), body); }
            Some(())
        }).ok().flatten()?;
    }
    let guard = store.begin_file_task()?;
    let writer = store.tree_writer();
    cx.refresh_windows();
    Some((guard, baselines, writer))
}

impl GitPanel {
    fn auth(&self, cx: &App) -> Auth {
        Auth { username: self.username.read(cx).text.clone(), token: self.token.read(cx).text.clone(),
            ssh_passphrase: self.ssh_passphrase.read(cx).text.clone() }
    }
}

impl Workspace {
    pub(crate) fn init_git_panel(&mut self, cx: &mut Context<Self>) {
        if self.git.is_some() { return }
        let (config, error) = match self.store.with(|store| LibraryRepo::settings_at(store.library_root())) {
            Ok(config) => (config, None),
            Err(error) => (Config::default(), Some(crate::settings::diagnostic(&format!("{error:#}")))),
        };
        let auth = Auth::environment();
        let (y, m, d, _, _) = crate::time::civil(crate::time::now());
        let message = format!("{y}-{m:02}-{d:02}");
        let mut field = |placeholder: &'static str, value: &str, secret: Option<Secret>| cx.new(|cx| {
            let mut f = TextField::new(placeholder, cx); f.secret = secret; f.set_text(value, cx); f
        });
        let mut panel = GitPanel {
            name: field(tr("作者名称", "Author name"), &config.name, None), email: field(tr("邮箱", "Email"), &config.email, None),
            remote: field("https://github.com/you/notes.git", &config.remote, None),
            lfs: field(tr("留空使用仓库默认地址", "Leave blank for the repository default"), &config.lfs_url, None),
            username: field(tr("用户名", "Username"), &auth.username, None), token: field(tr("访问令牌（仅本次会话）", "Access token (this session only)"), &auth.token, Some(Secret::Token)),
            ssh_key: field(tr("留空使用 SSH agent", "Leave blank to use SSH agent"), &config.ssh_key, None),
            ssh_passphrase: field(tr("私钥密码（仅本次会话）", "Key passphrase (this session only)"), &auth.ssh_passphrase, Some(Secret::Passphrase)),
            lfs_ca_info: field(tr("PEM CA 证书路径（可选）", "PEM CA certificate path (optional)"), &config.lfs_ca_info, None),
            lfs_client_cert: field(tr("PEM 客户端证书路径", "PEM client certificate path"), &config.lfs_client_cert, None),
            lfs_client_key: field(tr("留空使用证书同目录下的同名 .key 文件", "Leave blank to use the matching .key file beside the certificate"), &config.lfs_client_key, None),
            message: field(tr("提交说明", "Commit message"), &message, None),
            auto_pull_minutes: None,
            merge: None, status: None, settings_errors: error.into_iter().map(|error| ("repository", error)).collect(), _settings_subs: Vec::new(),
            status_cache: Default::default(), remote_refresh: None,
            view: GitView::Local, history: Default::default(), other_selected: None, selected: None, preview: None, loading: false, source: false, request: Arc::new(()),
            files: crate::git_panel::GitFiles::new(None), file_scroll: ListState::new(0, ListAlignment::Top, px(0.)),
            preview_task: None, preview_lock: Default::default(),
        };
        let config_fields: [(_, _, fn(&mut Config) -> &mut String); 8] = [
            ("name", &panel.name, |c| &mut c.name), ("email", &panel.email, |c| &mut c.email),
            ("remote", &panel.remote, |c| &mut c.remote), ("lfs", &panel.lfs, |c| &mut c.lfs_url),
            ("ssh", &panel.ssh_key, |c| &mut c.ssh_key), ("ca", &panel.lfs_ca_info, |c| &mut c.lfs_ca_info),
            ("client-cert", &panel.lfs_client_cert, |c| &mut c.lfs_client_cert),
            ("client-key", &panel.lfs_client_key, |c| &mut c.lfs_client_key),
        ];
        for (key, field, slot) in config_fields {
            panel._settings_subs.push(cx.subscribe(field, move |w, field, event, cx| {
                let field = field.read(cx);
                if matches!(event, TextFieldEvent::Changed) && !field.is_composing() {
                    let value = field.text.trim().to_string();
                    w.save_git_setting(key, Duration::from_millis(250), move |config| *slot(config) = value, cx);
                }
            }));
        }
        for field in [&panel.username, &panel.token, &panel.ssh_passphrase] {
            panel._settings_subs.push(cx.subscribe(field, |w, field, event, cx| {
                if matches!(event, TextFieldEvent::Changed) && !field.read(cx).is_composing() && let Some(panel) = &w.git {
                    auto_pull::set_auth(panel.auth(cx), cx);
                }
            }));
        }
        self.git = Some(panel);
    }

    #[cfg(feature = "devtools")]
    pub(crate) fn check_ssh_passphrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.init_git_panel(cx);
        let panel = self.git.as_ref().unwrap();
        panel.ssh_passphrase.update(cx, |f, cx| f.set_text("a b中", cx));
        assert!(panel.auth(cx).ssh_passphrase == "a b中");
        let expected = " a b中👩‍💻e\u{301} ";
        panel.ssh_passphrase.update(cx, |f, cx| {
            f.select_all_text(cx);
            f.replace_text_in_range(None, " a b", window, cx);
            f.replace_and_mark_text_in_range(None, "zh", None, window, cx);
            f.replace_and_mark_text_in_range(None, "zhong", None, window, cx);
            f.replace_text_in_range(None, "中", window, cx);
            f.replace_text_in_range(None, "👩‍💻e\u{301} ", window, cx);
            let end = expected.encode_utf16().count();
            assert_eq!(f.selected_text_range(false, window, cx).unwrap().range, end..end);
            let mut actual = None;
            assert!(f.text_for_range(0..end, &mut actual, window, cx).unwrap() == "*".repeat(end));
            assert_eq!(actual, Some(0..end));
        });
        assert!(panel.auth(cx).ssh_passphrase == expected);
    }

    fn save_git_setting(&self, key: &'static str, delay: Duration, edit: impl FnOnce(&mut Config) + Send + 'static, cx: &mut Context<Self>) {
        if !self.store.with(|s| s.git_enabled()) { return }
        let root = self.store.library_root();
        let tail = Arc::new(Mutex::new(()));
        let guard = tail.try_lock_arc().unwrap();
        let writes = cx.default_global::<SettingsWrite>();
        let previous = writes.tail.replace(tail.clone());
        writes.fields.insert(key, tail.clone());
        // Queue writes in input order across windows. The library lock also serializes their disk updates with Git operations.
        cx.spawn(async move |this, cx| {
            if !delay.is_zero() { cx.background_executor().timer(delay).await; }
            if let Some(previous) = previous { drop(previous.lock().await); }
            let current = cx.update(|cx| {
                let writes = cx.global_mut::<SettingsWrite>();
                if !writes.fields.get(key).is_some_and(|latest| Arc::ptr_eq(latest, &tail)) { return false }
                writes.fields.remove(key);
                true
            }).unwrap_or(false);
            if !current { return }
            let result = cx.background_executor().spawn(async move { LibraryRepo::open(&root)?.update_settings(edit) }).await;
            let _ = cx.update(|cx| {
                if let Ok(Some(config)) = &result { auto_pull::update_settings(config, cx); }
                let _ = this.update(cx, |w, cx| {
                    if let Some(panel) = &mut w.git {
                        match result {
                            Ok(_) => { panel.settings_errors.remove(key); }
                            Err(error) => { panel.settings_errors.insert(key, crate::settings::diagnostic(&format!("{error:#}"))); }
                        }
                        cx.notify();
                    }
                });
            });
            drop(guard);
        }).detach();
    }

    pub(super) fn git_busy(&self, cx: &App) -> bool {
        sync::sync_busy(cx) || self.store.file_task_busy() || self.tree_writes_pending()
    }

    fn when_git_ready(&mut self, window: &mut Window, cx: &mut Context<Self>,
        run: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static) {
        if self.git_busy(cx) { return }
        if let Some(pending) = pending_settings(cx) {
            cx.spawn_in(window, async move |this, cx| {
                drop(pending.lock().await);
                let _ = this.update_in(cx, |w, window, cx| w.when_git_ready(window, cx, run));
            }).detach();
            return;
        }
        self.init_git_panel(cx);
        run(self, window, cx);
    }

    fn flush_git_windows(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Vec<String>> {
        self.close_history(cx);
        if !self.flush(cx) { return None }
        // Save all same-library windows before the worker takes the write lock.
        let mut open_ids: Vec<_> = self.current.iter().cloned().collect();
        for handle in cx.windows().into_iter().filter(|h| h.window_id() != window.window_handle().window_id()).filter_map(|h| h.downcast::<Workspace>()) {
            let Ok((true, id)) = handle.update(cx, |w, _, cx| { w.close_history(cx); (w.flush(cx), w.current.clone()) }) else {
                self.show_toast_kind(ui::ToastKind::Error, tr("其他窗口有未保存的修改", "Another window has unsaved changes"), cx); return None;
            };
            open_ids.extend(id);
        }
        Some(open_ids)
    }

    pub(crate) fn git_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let plan = if matches!(action, Action::Commit) {
            let Some(plan) = self.git.as_ref().and_then(|p| p.status.as_ref()).and_then(Status::commit_plan) else { return };
            Some(plan)
        } else { None };
        self.when_git_ready(window, cx, move |w, window, cx| w.run_local_git(action, plan, window, cx));
    }

    fn run_local_git(&mut self, action: Action, plan: Option<fdl_core::git::CommitPlan>, window: &mut Window, cx: &mut Context<Self>) {
        // Discard can reload an editor or close it through a manifest change. A drawing
        // lives outside the document until its own save/discard decision is complete.
        if matches!(action, Action::Discard(_)) && (self.drawing_open(cx) || cx.windows().into_iter()
            .filter(|h| h.window_id() != window.window_handle().window_id()).filter_map(|h| h.downcast::<Workspace>())
            .any(|h| !h.read(cx).is_ok_and(|w| !w.drawing_open(cx)))) {
            return self.show_toast_kind(ui::ToastKind::Error, tr("请先保存或关闭画板，再丢弃修改", "Save or close the drawing before discarding changes"), cx);
        }
        let Some(open_ids) = self.flush_git_windows(window, cx) else { return };
        let baselines = open_ids.into_iter().filter_map(|id| self.store.edit_baseline(&id).map(|body| (id, body))).collect::<HashMap<_, _>>();
        let saved_minutes = auto_pull::settings(cx).0;
        let panel = self.git.as_mut().unwrap();
        let enabling = matches!(action, Action::Enable);
        if enabling { panel.settings_errors.remove("repository"); }
        let refresh = if let Action::Refresh { report_error } = action { Some(report_error) } else { None };
        panel.clear_preview();
        let config = Config { name: panel.name.read(cx).text.clone(), email: panel.email.read(cx).text.clone(), remote: panel.remote.read(cx).text.trim().to_string(),
            branch: String::new(), lfs_url: panel.lfs.read(cx).text.trim().to_string(),
            ssh_key: panel.ssh_key.read(cx).text.trim().to_string(), lfs_ca_info: panel.lfs_ca_info.read(cx).text.trim().to_string(),
            lfs_client_cert: panel.lfs_client_cert.read(cx).text.trim().to_string(),
            lfs_client_key: panel.lfs_client_key.read(cx).text.trim().to_string(),
            auto_pull_minutes: panel.auto_pull_minutes.unwrap_or(saved_minutes) };
        let auth = panel.auth(cx);
        let mut saved = None;
        let message = panel.message.read(cx).text.clone();
        let Some(guard) = self.store.begin_file_task() else { return };
        let mut status_cache = matches!(action, Action::Refresh { .. } | Action::Stage(_) | Action::Unstage(_))
            .then(|| std::mem::take(&mut panel.status_cache));
        let remote_auth = refresh.map(|_| auth.clone());
        let mut writer = self.store.tree_writer();
        let task = cx.background_executor().spawn(async move {
            let mut restored = BTreeSet::new();
            let mut refresh_all = false;
            let mut adopt_tree = false;
            let mut retry_status = None;
            let result = (|| -> anyhow::Result<_> {
                if enabling { writer.enable_git()?; }
                let repo = LibraryRepo::open(writer.library_root())?;
                let notice = match action {
                    Action::Enable => {
                        repo.configure(&config)?;
                        saved = Some((config, auth));
                        tr("已启用 Git", "Git enabled").to_string()
                    },
                    Action::Commit => {
                        // Commit under the same library lock as autosaves and tree operations.
                        let result = writer.git_commit_reviewed(&message, plan.expect("commit requires a reviewed status"), &mut restored);
                        if result.is_err() { retry_status = Some(repo.status().ok()); }
                        if result?.is_some() { tr("本地版本已保存", "Local version saved").to_string() }
                        else { tr("内容没有变化，无需新增提交", "No changes; no commit needed").to_string() }
                    },
                    Action::Refresh { .. } => String::new(),
                    Action::StageAll => { writer.git_stage_all(true)?; String::new() },
                    Action::UnstageAll => { writer.git_stage_all(false)?; String::new() },
                    Action::Stage(path) => { writer.git_stage(&path, true)?; String::new() },
                    Action::Unstage(path) => { writer.git_stage(&path, false)?; String::new() },
                    Action::Discard(plan) => {
                        let result = writer.git_discard_reviewed(&plan);
                        if result.is_err() { retry_status = Some(repo.status().ok()); }
                        result?;
                        adopt_tree = true;
                        refresh_all = plan.path() == fdl_core::git::MANIFEST;
                        restored.insert(plan.path().to_string());
                        tr("已丢弃未暂存的修改", "Unstaged changes discarded").to_string()
                    },
                };
                let status = if let Some(cache) = &mut status_cache { Some(repo.status_cached(cache)?) }
                    else if refresh_all { repo.status().ok() } else { Some(repo.status()?) };
                Ok((status, notice))
            })().map_err(|e| format!("{e:#}"));
            (writer, result, restored, adopt_tree, refresh_all, saved, status_cache, retry_status)
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let (writer, result, restored, adopt_tree, refresh_all, saved, status_cache, retry_status) = task.await;
            if let Some((config, auth)) = saved {
                let _ = AsyncApp::update(cx, |cx| auto_pull::configure(&config, auth, cx));
                let _ = this.update(cx, |w, _| { if let Some(panel) = &mut w.git { panel.auto_pull_minutes = None; } });
            }
            let _ = this.update_in(cx, |w, window, cx| {
                if adopt_tree { w.store.receive_tree(writer); }
                if let Some(cache) = status_cache && let Some(panel) = &mut w.git { panel.status_cache = cache; }
                let status_loaded = result.is_ok();
                match result {
                    Ok((status, notice)) => {
                        if let Some(panel) = w.git.as_mut() { panel.set_status(status); }
                        if !notice.is_empty() { w.show_toast(&notice, cx); }
                    },
                    Err(error) => {
                        if let Some(status) = retry_status && let Some(panel) = &mut w.git { panel.set_status(status); }
                        let error = crate::settings::diagnostic(&error);
                        if enabling {
                            if let Some(panel) = w.git.as_mut() { panel.settings_errors.insert("repository", error); }
                        } else {
                            w.show_toast_kind(ui::ToastKind::Error, &error, cx);
                        }
                    },
                }
                // Reopening a restored trash page goes through save_before.
                drop(guard);
                if refresh_all || !restored.is_empty() {
                    let paths = (!refresh_all).then_some(&restored);
                    w.refresh_after_git(paths, &baselines, window, cx);
                    for handle in cx.windows().into_iter().filter(|h| h.window_id() != window.window_handle().window_id()).filter_map(|h| h.downcast::<Workspace>()) {
                        let _ = handle.update(cx, |other, window, cx| other.refresh_after_git(paths, &baselines, window, cx));
                    }
                }
                w.reload_git_preview(window, cx);
                if status_loaded && let Some((report_error, auth)) = refresh.zip(remote_auth) {
                    w.refresh_git_remote(report_error, auth, window, cx);
                }
                cx.notify();
            });
        }).detach();
    }

    fn refresh_git_remote(&mut self, report_error: bool, auth: Auth, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = &mut self.git else { return };
        let Some(status) = panel.status.as_ref().filter(|s| !s.remote.is_empty()) else { return };
        if let Some((remote, report)) = &mut panel.remote_refresh && remote.as_ref() == status.remote {
            *report |= report_error;
            return;
        }
        let remote: Arc<str> = Arc::from(status.remote.as_str());
        panel.remote_refresh = Some((remote.clone(), report_error));
        let root = self.store.library_root();
        let expected_remote = remote.clone();
        let task = cx.background_executor().spawn(async move { LibraryRepo::open(&root)?.refresh_commit_counts(&expected_remote, &auth) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |w, window, cx| {
                let Some(panel) = &mut w.git else { return };
                let Some((_, report_error)) = panel.remote_refresh.take_if(|(request, _)| Arc::ptr_eq(request, &remote)) else { return };
                let Some(status) = panel.status.as_mut().filter(|s| s.remote == remote.as_ref()) else { return };
                match result {
                    Ok(counts) => {
                        let old = status.remote_diff.as_ref().map(|d| d.range);
                        status.update_commit_counts(counts);
                        panel.check_merge();
                        if panel.view == GitView::Remote && old != panel.range() {
                            panel.rebuild_git_files();
                            w.reload_git_preview(window, cx);
                        }
                    },
                    Err(error) if report_error => w.show_toast_kind(ui::ToastKind::Error, &crate::settings::diagnostic(&format!("{error:#}")), cx),
                    Err(_) => {},
                }
                cx.notify();
            });
        }).detach();
    }

    pub(crate) fn refresh_after_git(&mut self, restored: Option<&BTreeSet<String>>, baselines: &Baselines, window: &mut Window, cx: &mut Context<Self>) {
        self.entries = self.store.list(); self.sort();
        if !self.unsaved && let Some(id) = self.current.clone() {
            if self.trash_document {
                if let Some(meta) = self.store.trash_meta(&id) {
                    if restored.is_none_or(|paths| paths.contains(&meta.rel)) && let Some(editor) = &self.editor
                        && let Ok(doc) = self.store.load_trash(&id) {
                        editor.update(cx, |e, cx| e.receive_document(&Core::new(doc), cx));
                    }
                } else {
                    self.reconcile_trash_document(window, cx);
                }
            } else if let Some(entry) = self.entries.iter().find(|e| e.id == id) {
                if restored.is_none_or(|paths| paths.contains(&entry.meta.rel)) && let Some(editor) = &self.editor {
                    let title = &editor.read(cx).core.doc.title.text;
                    if let Ok((doc, title)) = self.store.resume_for_edit(&id, baselines.get(&id), title) {
                        editor.update(cx, |e, cx| {
                            if let Some(doc) = doc { e.receive_document(&Core::new(doc), cx); }
                            else if e.core.doc.title.text != title { e.receive_file_title(&title, cx); }
                        });
                    }
                }
            } else {
                self.leave_removed_document(window, cx);
            }
        }
        self.prune_tabs();
        if self.view == crate::app::View::Trash { self.trash = self.store.list_trash(); }
        self.sync_sub_pages(cx);
        cx.notify();
    }

    pub(crate) fn render_git_settings(&self, cx: &mut Context<Self>) -> AnyElement {
        let enabled = self.store.with(|s| s.git_enabled());
        let fields = || div().w_full().px(px(16.)).py(px(14.)).flex().flex_col().gap(px(12.));
        let mut section = fields()
            .child(div().text_size(px(theme::ui_font_small())).line_height(px(19.)).text_color(Theme::text_caption()).child(if enabled {
                tr("文章使用唯一文件名，标题与分类保存在 metadata.json，图片使用 Git LFS。", "Notes use unique filenames, metadata lives in metadata.json, and assets use Git LFS.")
            } else {
                tr("启用 Git 备份；旧标题文件名会先备份再转换。不会自动推送。", "Enable Git backup; older title-based files are backed up before conversion. Pushes are manual.")
            }));
        if let Some(panel) = &self.git {
            let (saved_minutes, auto_error) = auto_pull::settings(cx);
            let minutes = panel.auto_pull_minutes.unwrap_or(saved_minutes);
            let labels = vec![tr("已关闭", "Off"), tr("1 分钟", "1 minute"), tr("5 分钟", "5 minutes"),
                tr("15 分钟", "15 minutes"), tr("30 分钟", "30 minutes"), tr("60 分钟", "60 minutes")];
            let selected = auto_pull::INTERVALS.iter().position(|&n| n == minutes).unwrap_or_default();
            let control = self.select("git-auto-pull", labels, selected, move |w, i, cx| {
                let minutes = auto_pull::INTERVALS[i];
                if enabled { w.save_git_setting("auto-pull", Duration::ZERO, move |config| config.auto_pull_minutes = minutes, cx); }
                else if let Some(panel) = &mut w.git { panel.auto_pull_minutes = Some(minutes); }
            }, cx);
            let field = |label: &'static str, entity: Entity<TextField>| div().w_full().flex().flex_col().gap(px(5.))
                .child(div().text_size(px(12.)).text_color(Theme::text_caption()).child(label))
                .child(div().w_full().min_h(px(32.)).px(px(9.)).py(px(5.)).flex().items_center().border_1().border_color(Theme::line_border()).rounded(px(6.)).child(entity));
            let file_field = |id: &'static str, label: &'static str, entity: &Entity<TextField>| {
                let target = entity.clone();
                div().w_full().flex().items_end().gap(px(8.))
                    .child(field(label, entity.clone()).flex_1().min_w_0())
                    .child(crate::settings::button(id, tr("选择…", "Choose…")).mb(px(2.)).on_click(cx.listener(move |w, _, _, cx| {
                        let target = target.clone();
                        w.pick_settings_path(true, cx, move |_, path, cx| target.update(cx, |field, cx| {
                            field.set_text(&path.to_string_lossy(), cx);
                            cx.emit(TextFieldEvent::Changed);
                        }));
                    })))
            };
            section = section
                .child(div().flex().gap(px(12.)).child(field(tr("作者名称", "Author name"), panel.name.clone())).child(field(tr("邮箱", "Email"), panel.email.clone())))
                .child(field(tr("远端仓库（HTTPS / SSH）", "Remote repository (HTTPS / SSH)"), panel.remote.clone()))
                .child(div().flex().gap(px(12.)).child(field(tr("用户名", "Username"), panel.username.clone())).child(field(tr("访问令牌（仅本次会话）", "Access token (this session only)"), panel.token.clone())))
                .child(file_field("pick-ssh-key", tr("SSH 私钥路径（可选）", "SSH private key path (optional)"), &panel.ssh_key))
                .child(field(tr("私钥密码（仅本次会话）", "Key passphrase (this session only)"), panel.ssh_passphrase.clone()))
                .when(!enabled, |d| d.child(div().flex().child(ui::primary_button("git-enable", tr("启用 Git", "Enable Git"))
                    .on_click(cx.listener(|w, _, window, cx| w.git_action(Action::Enable, window, cx))))))
                .children(panel.settings_errors.values().map(|error| div().text_size(px(12.)).text_color(Theme::danger()).child(error.clone())));
            let auto_pull = crate::settings::row(tr("自动拉取", "Automatic pull"),
                Some(tr("应用运行时按间隔拉取远端变更。", "Pulls remote changes periodically while the app is running.").into()), control);
            let error = auto_error.map(|error| div().px(px(16.)).pb(px(10.)).text_size(px(12.)).text_color(Theme::danger())
                .child(crate::localized_format!("自动拉取失败：{}", "Automatic pull failed: {}", crate::settings::diagnostic(&error))));
            let lfs = fields()
                .child(field(tr("LFS 地址（可选）", "LFS endpoint (optional)"), panel.lfs.clone()))
                .child(file_field("pick-lfs-ca", tr("LFS CA 证书（可选）", "LFS CA certificate (optional)"), &panel.lfs_ca_info))
                .child(div().text_size(px(theme::ui_font_small())).text_color(Theme::text_caption())
                    .child(tr("用于验证服务器。使用公共证书时留空。", "Verifies the server. Leave blank for a publicly trusted certificate.")))
                .child(file_field("pick-lfs-client", tr("LFS 客户端证书（可选）", "LFS client certificate (optional)"), &panel.lfs_client_cert))
                .child(file_field("pick-lfs-client-key", tr("LFS 客户端私钥（可选）", "LFS client private key (optional)"), &panel.lfs_client_key))
                .child(div().text_size(px(theme::ui_font_small())).text_color(Theme::text_caption())
                    .child(tr("双向 TLS 需要 PEM 证书和配套的未加密 PEM 私钥。两个文件可以使用不同的名称和目录。", "Mutual TLS requires a PEM certificate and its unencrypted PEM key. File names and folders can differ.")));
            return div().w_full().flex().flex_col().gap(px(24.))
                .child(crate::settings::group(Some(tr("Git 仓库", "Git repository")), vec![section.into_any_element(), div().child(auto_pull).children(error).into_any_element()]))
                .child(crate::settings::group(Some("Git LFS"), vec![lfs.into_any_element()])).into_any_element();
        } else {
            section = section.child(ui::secondary_button("git-settings", tr("配置 Git", "Configure Git")).on_click(cx.listener(|w, _, _, cx| { w.init_git_panel(cx); cx.notify(); })));
        }
        crate::settings::group(None, vec![section.into_any_element()]).into_any_element()
    }
}
