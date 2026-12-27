//! Updates are initiated explicitly and shared by all About windows.
#[cfg(otter_sparkle)]
mod sparkle;
mod release;

use crate::settings::{button, group, link_button, row, tr};
use crate::theme::{self, Theme};
use crate::{localized_format, ui};
use gpui::*;
use release::{Error, Notes, Release};
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

#[derive(Default)]
enum Update {
    #[default] Idle, Checking, Current, Failed(Error), Available(Arc<Release>, Download),
}
impl Global for Update {}

enum Download {
    Ready, #[cfg(otter_sparkle)] Installing, Running { written: u64, cancel: Arc<AtomicBool> }, Failed(Error), Saved(PathBuf),
}

fn busy(state: &Download) -> bool {
    #[cfg(otter_sparkle)]
    if matches!(state, Download::Installing) { return true }
    matches!(state, Download::Running { .. })
}

fn check(cx: &mut App) {
    let current = cx.default_global::<Update>();
    if matches!(current, Update::Checking) || matches!(current, Update::Available(_, s) if busy(s)) { return }
    cx.set_global(Update::Checking);
    cx.refresh_windows();
    let task = cx.background_executor().spawn(async { release::check(env!("CARGO_PKG_VERSION")) });
    cx.spawn(async move |cx| {
        let result = task.await;
        let _ = cx.update(|cx| {
            cx.set_global(match result {
                Ok(Some(release)) => Update::Available(Arc::new(release), Download::Ready),
                Ok(None) => Update::Current,
                Err(e) => Update::Failed(e),
            });
            cx.refresh_windows();
        });
    }).detach();
}

fn change(next: Download, cx: &mut App) {
    if let Update::Available(_, state) = cx.global_mut::<Update>() { *state = next; }
    cx.refresh_windows();
}

// Called outside a window update. A failed save may show a conflict dialog.
// Its resolution must not trigger a delayed restart after the user resumes work.
fn save_windows(cx: &mut App) -> bool {
    if crate::git::pending_settings(cx).is_some() { return false }
    cx.windows().into_iter().filter_map(|w| w.downcast::<crate::app::Workspace>()).all(|w|
        w.update(cx, |w, _, cx| {
            !w.tree_writes_pending() && !w.file_history.busy && !w.drawing_open(cx) && w.confirm.is_none()
                && w.rename.is_none() && w.move_dlg.is_none() && w.git.as_ref().is_none_or(|g| g.merge.is_none())
                && w.editor.as_ref().is_none_or(|e| e.read(cx).marked.is_none()) && w.save_before(cx, |_, _, _| {})
        }).unwrap_or(false))
}

fn download(automatic: bool, cx: &mut App) {
    let Update::Available(release, Download::Ready | Download::Failed(_)) = cx.global::<Update>() else { return };
    let release = release.clone();
    if automatic {
        if !release.automatic { return }
        if !save_windows(cx) { return change(Download::Failed(Error::Busy), cx) }
        #[cfg(not(otter_sparkle))]
        return change(Download::Failed(Error::Install), cx)
    }
    let cancel = Arc::new(AtomicBool::new(false));
    change(Download::Running { written: 0, cancel: cancel.clone() }, cx);
    #[cfg(otter_sparkle)]
    if automatic { return sparkle::start(&release, cancel, cx) }
    let (tx, rx) = async_channel::bounded(1);
    let stop = cancel.clone();
    let task = cx.background_executor().spawn(async move {
        let mut percent = 0;
        let progress = |n| {
            let p = n * 100 / release.size;
            if p > percent && tx.try_send(n).is_ok() { percent = p; }
        };
        let dir = if crate::devtools::scripted() { std::env::temp_dir() }
            else { dirs::download_dir().or_else(|| dirs::home_dir().map(|p| p.join("Downloads"))).ok_or(Error::Save)? };
        std::fs::create_dir_all(&dir).map_err(|_| Error::Save)?;
        release::download(&release, &dir, &stop, progress)
    });
    cx.spawn(async move |cx| {
        while let Ok(written) = rx.recv().await {
            if cx.update(|cx| change(Download::Running { written, cancel: cancel.clone() }, cx)).is_err() { return }
        }
        let result = task.await;
        let _ = cx.update(|cx| match result {
            Ok(path) => change(Download::Saved(path), cx),
            _ if cancel.load(Ordering::Relaxed) => change(Download::Failed(Error::Cancelled), cx),
            Err(e) => change(Download::Failed(e), cx),
        });
    }).detach();
}

fn message(error: &Error) -> &'static str {
    match error {
        Error::Install => tr("未能安装更新，请重试或手动下载。", "Could not install the update. Retry or download it manually."),
        Error::Busy => tr("请先完成其他窗口的编辑和保存，再重试更新。", "Finish editing and saving in all windows, then retry."),
        Error::Network => tr("无法从 GitHub 获取更新，请检查网络后重试。", "Could not reach GitHub. Check your connection and try again."),
        Error::RateLimit => tr("GitHub 暂时限制了请求，请稍后重试。", "GitHub is limiting requests. Try again later."),
        Error::Invalid => tr("无法验证 GitHub 发布信息，请稍后重试。", "Could not verify the GitHub release details. Try again later."),
        Error::Unsupported => tr("此版本没有适用于当前系统的安装包。", "No package is available for this system."),
        Error::Integrity => tr("文件大小或 SHA-256 校验不符，请重新下载。", "File size or SHA-256 mismatch. Download again."),
        Error::Save => tr("无法保存安装包，请检查下载文件夹权限和剩余空间。", "Could not save the package. Check Downloads permissions and free space."),
        Error::Cancelled => tr("已取消下载", "Download cancelled"),
    }
}

fn check_button() -> Stateful<Div> {
    button("check-updates", tr("检查更新", "Check for updates")).on_click(|_, _, cx| check(cx))
}

pub(crate) fn panel(cx: &App) -> Div {
    let title = tr("软件更新", "Software update");
    let status = match cx.try_global::<Update>().unwrap_or(&Update::Idle) {
        Update::Idle => row(title, Some(tr("手动检查 GitHub 上的最新正式版。", "Check GitHub for the latest stable release.").into()), check_button()),
        Update::Checking => row(title, Some(tr("正在检查更新…", "Checking for updates…").into()), div()),
        Update::Current => row(title, Some(tr("当前已是最新版本。", "Otter is up to date.").into()), check_button()),
        Update::Failed(e) => row(title, Some(message(e).into()), check_button()),
        Update::Available(release, state) => return available(release, state),
    };
    group(None, vec![status.into_any_element()])
}

fn available(release: &Release, state: &Download) -> Div {
    let title = localized_format!("发现新版本 {}", "Otter {} is available", release.version);
    let mb = |bytes: u64| format!("{:.1} MB", bytes as f64 / 1_000_000.);
    let mut rows = Vec::new();
    match state {
        Download::Ready | Download::Failed(_) => {
            let desc = if let Download::Failed(e) = state { message(e).to_string() }
                else if release.automatic { localized_format!("{} · 校验通过后自动安装并重启 Otter。", "{} · Otter will install the verified update and restart.", mb(release.size)) }
                else { localized_format!("{} · 保存到下载文件夹，校验后手动安装。", "{} · Save to Downloads and install manually after verification.", mb(release.size)) };
            rows.push(row(title, Some(desc.into()), ui::primary_button("download-update",
                if release.automatic { tr("更新并重启", "Update and restart") } else { tr("下载更新", "Download update") })
                .on_click({ let auto = release.automatic; move |_, _, cx| cx.defer(move |cx| download(auto, cx)) })).into_any_element());
        }
        #[cfg(otter_sparkle)]
        Download::Installing => rows.push(row(title, Some(tr("正在准备安装并重启…", "Preparing to install and restart…").into()), div()).into_any_element()),
        Download::Running { written, cancel } => {
            let cancel = cancel.clone();
            let fraction = *written as f32 / release.size as f32;
            let desc = if cancel.load(Ordering::Relaxed) { tr("正在取消…", "Cancelling…").to_string() }
                else { format!("{} / {}  ·  {:.0}%", mb(*written), mb(release.size), fraction * 100.) };
            rows.push(div().w_full().flex().flex_col().pb(px(12.))
                .child(row(title, Some(desc.into()), button("cancel-update", tr("取消", "Cancel")).on_click(move |_, _, cx| {
                    cancel.store(true, Ordering::Relaxed);
                    cx.refresh_windows();
                })))
                .child(div().mx(px(16.)).h(px(4.)).rounded_full().bg(Theme::fill_hover_strong())
                    .child(div().h_full().w(relative(fraction)).rounded_full().bg(Theme::primary()))).into_any_element());
        }
        Download::Saved(path) => {
            let path = path.clone();
            let title = localized_format!("Otter {} 已通过 SHA-256 校验", "Otter {} passed SHA-256 verification", release.version);
            let desc = if cfg!(target_os = "macos") { tr("退出 Otter，解压后将 Otter.app 拖到「应用程序」文件夹。", "Quit Otter, unzip the download and drag Otter.app to Applications.") }
                else if cfg!(target_os = "windows") { tr("退出 Otter 后运行下载的安装程序。", "Quit Otter and run the downloaded installer.") }
                else { tr("为下载的 AppImage 添加执行权限，退出 Otter 后运行新版本。", "Make the downloaded AppImage executable, quit Otter and run the new version.") };
            rows.push(row(title, Some(desc.into()), button("reveal-update", ui::reveal_file_label()).on_click(move |_, _, cx| {
                if !ui::reveal_file(Some(&path), cx) {
                    if let Update::Available(_, state @ Download::Saved(_)) = cx.global_mut::<Update>() { *state = Download::Ready; }
                    cx.refresh_windows();
                }
            })).into_any_element());
        }
    }
    let url = format!("https://github.com/iuxt/otter/releases/tag/v{}", release.version);
    let mut footer = div().flex().flex_wrap().items_center().gap(px(8.))
        .child(link_button("release-page", tr("在 GitHub 上查看", "View on GitHub")).on_click(move |_, _, cx| cx.open_url(&url)));
    if !busy(state) {
        if release.automatic && !matches!(state, Download::Saved(_)) {
            footer = footer.child(link_button("manual-update", tr("手动下载", "Download manually")).on_click(|_, _, cx| cx.defer(|cx| download(false, cx))));
        }
        footer = footer.child(check_button());
    }
    let mut notes = div().w_full().flex().flex_col().px(px(16.)).py(px(12.)).gap(px(8.))
        .child(div().flex().flex_wrap().gap(px(8.)).items_center().justify_between().child(crate::settings::caption(tr("更新日志", "Release notes"))).child(footer));
    let content = div().w_full().text_size(px(theme::ui_font_small())).line_height(px(theme::ui_font_small() + 6.)).text_color(Theme::text_caption());
    match &release.notes {
        Notes::Text(text) => if !text.is_empty() { notes = notes.child(content.child(text.clone())); },
        Notes::Changelog { entries, history } => {
            notes = notes.child(content.flex().flex_col().gap(px(6.)).children(entries.iter().map(|title|
                div().w_full().flex().gap(px(8.)).child("•").child(div().flex_1().min_w_0().child(title.clone())))));
            if let Some(url) = history.clone() {
                notes = notes.child(div().flex().child(link_button("release-history", tr("完整提交记录", "Full changelog"))
                    .on_click(move |_, _, cx| cx.open_url(&url))));
            }
        }
    }
    rows.push(notes.into_any_element());
    group(None, rows)
}
