#![recursion_limit = "512"]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

pub(crate) const APP_ID: &str = "com.iuxt.otter";

mod app;
mod tabs;
#[cfg(unix)]
mod big_alloc;
#[cfg(unix)]
#[global_allocator]
static ALLOC: big_alloc::Alloc = big_alloc::Alloc;
mod shared_store;
mod quick_note;
mod assets;
mod clipboard;
#[cfg(feature = "devtools")]
mod devtools;
/// Without the `devtools` feature (release builds) nothing reads FDL_SCRIPT.
#[cfg(not(feature = "devtools"))]
mod devtools {
    pub static RENDER_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    pub fn scripted() -> bool { false }
    pub fn start(_: &mut gpui::Window, _: &mut gpui::App) {}
    pub fn take_pick() -> Option<Vec<std::path::PathBuf>> { None }
    pub fn file_drag() -> bool { false }
}
mod docinfo;
mod docmenu;
mod editor;
mod highlight;
mod history;
mod git;
mod git_panel;
mod home;
mod html;
mod input;
mod logging;
mod modes;
mod onboarding;
#[cfg(target_os = "macos")]
mod native_header;
#[cfg(not(target_os = "macos"))]
#[path = "native_header_fallback.rs"]
mod native_header;
mod printing;
mod search;
mod sidebar;
mod sidebar_drag;
mod sidebar_drop;
mod file_drop;
mod create_doc;
mod file_history;
mod settings;
mod l10n;
mod themes;
mod shortcuts;
#[allow(dead_code, unused_imports)]
mod feishu_theme;
#[allow(dead_code, unused_imports)]
mod editor_theme;
#[allow(dead_code, unused_imports)]
mod editor_ui;
mod theme;
mod transfer;
mod trash;
mod tree;
mod ui;
mod updates;

use fdl_core::{docxml, lang, markdown, model, palette, paste, store, time};

use gpui::*;

#[cfg(target_os = "macos")]
fn set_app_icon() {
    use objc::{class, msg_send, sel, sel_impl};
    use objc::runtime::Object;
    let Some(png) = crate::assets::get("branding/app-icon.png") else { return };
    unsafe {
        // A bundle with its own icon keeps it (the preview's has a dev ribbon);
        // only a bare binary (`cargo run`) borrows the app icon.
        let bundle: *mut Object = msg_send![class!(NSBundle), mainBundle];
        let key: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"CFBundleIconFile".as_ptr()];
        let own: *mut Object = msg_send![bundle, objectForInfoDictionaryKey: key];
        if !own.is_null() { return }
        let data: *mut Object = msg_send![class!(NSData), dataWithBytes:png.as_ptr() length:png.len()];
        let image: *mut Object = msg_send![class!(NSImage), alloc];
        let image: *mut Object = msg_send![image, initWithData:data];
        if !image.is_null() {
            // AppKit draws the icon into a bitmap at the image's size in points
            // and keeps it: the 1024 px PNG reads as 1024 pt, 2048² px (32 MB)
            // on a Retina screen. The Dock shows at most 256 pt.
            let _: () = msg_send![image, setSize: core_graphics::geometry::CGSize::new(256., 256.)];
            let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
            let _: () = msg_send![app, setApplicationIconImage:image];
            let _: () = msg_send![image, release];
        }
    }
}

/// The main window's options: centred at the remembered size, or at `at`.
pub(crate) fn main_window_options(scripted: bool, at: Option<Bounds<Pixels>>, cx: &mut App) -> WindowOptions {
    // Scripted dev runs must not steal keyboard focus from whatever the
    // user is typing into.
    let bounds = at.unwrap_or_else(|| Bounds::centered(None, quick_note::main_window_size(cx), cx));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_background: crate::theme::window_background(),
        app_id: Some(crate::APP_ID.into()),
        window_decorations: if cfg!(target_os = "linux") { Some(WindowDecorations::Client) } else { None },
        titlebar: Some(TitlebarOptions {
            title: Some("Otter".into()),
            appears_transparent: cfg!(any(target_os = "macos", target_os = "windows")),
            traffic_light_position: Some(point(px(20.), px(app::HEADER_H / 2. - 7.))),
        }),
        window_min_size: Some(size(px(app::DOC_MIN_W), px(480.))),
        focus: !scripted,
        ..Default::default()
    }
}

/// The main window, centred at the remembered size, or where first launch's window was.
pub(crate) fn open_main_window(scripted: bool, at: Option<Bounds<Pixels>>, cx: &mut App) {
    let options = main_window_options(scripted, at, cx);
    cx.open_window(options, |window, cx| {
        devtools::start(window, cx);
        cx.new(|cx| app::Workspace::new(window, cx))
    })
    .expect("open window");
}

/// Everything that needs the library: run once it is chosen (at once for an
/// existing one, after first launch's pages for a new one). The main view
/// opens in a new window, or takes over `into` — first launch's own window,
/// so the pages give way to the notes without a second window.
pub(crate) fn start(scripted: bool, into: Option<&mut Window>, cx: &mut App) -> anyhow::Result<Option<Entity<app::Workspace>>> {
    cx.set_global(shared_store::SharedStore::open()?);
    shortcuts::init(cx);
    git::start_auto_pull(cx);
    if !scripted { quick_note::install(cx); }
    app::set_menus(cx);
    let took = into.map(|window| window.replace_root(cx, app::Workspace::new));
    if took.is_none() { open_main_window(scripted, None, cx); }
    Ok(took)
}

fn upgrade_detail(root: &std::path::Path, upgrade: store::ManifestUpgrade) -> String {
    localized_format!("将 {} 的 {} 升级为第 6 版 metadata.json，原清单备份到 .otter/{}.bak。请先关闭旧版应用，升级后旧版将无法打开此库。",
        "Upgrade the manifest in {} from {} to version 6 as metadata.json. The original will be saved in .otter/{}.bak. Close the old app first. It cannot open the upgraded library.",
        root.display(), upgrade.filename(), upgrade.filename())
}

struct LibraryOpenError { root: std::path::PathBuf, causes: Vec<String>, focus: FocusHandle, upgrade: Option<store::ManifestUpgrade>, scripted: bool }

impl LibraryOpenError {
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.upgrade.take().map_or(Ok(()), |u| u.apply(&self.root))
            .and_then(|_| store::Store::set_root_dir(self.root.clone()))
            .and_then(|_| {
                load_library_settings(cx);
                start(self.scripted, None, cx)
            });
        match result {
            Ok(_) => window.remove_window(),
            Err(e) => {
                self.causes = e.chain().map(|cause| settings::diagnostic(&cause.to_string())).collect();
                cx.notify();
            }
        }
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = onboarding::choose_folder(cx);
        cx.spawn_in(window, async move |this, cx| {
            let Some(dir) = picked.await else { return };
            let _ = this.update_in(cx, |w, window, cx| {
                w.root = onboarding::library_in(dir);
                w.upgrade = store::ManifestUpgrade::detect(&w.root).ok().flatten();
                if w.upgrade.is_none() { return w.retry(window, cx) }
                w.causes.clear();
                cx.notify();
            });
        }).detach();
    }
}

impl Render for LibraryOpenError {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use theme::Theme;
        use settings::tr;
        let mut buttons = div().flex().gap(px(8.)).justify_end()
            .child(ui::secondary_button("library-error-choose", tr("选择其他文档库…", "Choose another library…"))
                .on_click(cx.listener(|w, _, window, cx| w.choose(window, cx))));
        if self.upgrade.is_some() {
            buttons = buttons.child(ui::secondary_button("library-error-close", "取消").on_click(|_, window, _| window.remove_window()))
                .child(ui::primary_button("library-upgrade", tr("升级并打开", "Upgrade and Open")).on_click(cx.listener(|w, _, window, cx| w.retry(window, cx))));
        } else {
            buttons = buttons.child(ui::primary_button("library-error-close", "确定").on_click(|_, window, _| window.remove_window()));
        }
        div().size_full().flex().flex_col().gap(px(14.)).p(px(24.))
            .bg(Theme::bg_body()).text_color(Theme::text()).font_family(theme::UI_FONT)
            .track_focus(&self.focus)
            .on_key_down(|ev, window, _| {
                if matches!(ev.keystroke.key.as_str(), "enter" | "escape") { window.remove_window(); }
            })
            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD)
                .child(if self.upgrade.is_some() { tr("升级文档库？", "Upgrade library?") } else { tr("无法打开文档库", "Could not open the library") }))
            .child(div().id("library-error-detail").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap(px(8.))
                .text_size(px(13.)).text_color(Theme::text_caption())
                .child(if let Some(upgrade) = self.upgrade { upgrade_detail(&self.root, upgrade) } else { self.root.display().to_string() })
                .children(self.causes.iter().cloned().map(|cause| div().child(cause))))
            .child(buttons)
    }
}

fn show_library_open_error(root: &std::path::Path, err: &anyhow::Error, scripted: bool, cx: &mut App) {
    let upgrade = store::ManifestUpgrade::detect(root).ok().flatten();
    if upgrade.is_none() { logging::write(&format!("ERROR 无法打开文档库 / Could not open the library: {err:#} (log: {})", logging::path().display())); }
    let root = root.to_owned();
    let causes = if upgrade.is_some() { vec![] } else { err.chain().map(|cause| settings::diagnostic(&cause.to_string())).collect() };
    let bounds = Bounds::centered(None, size(px(520.), px(270.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions { title: Some("Otter".into()), ..Default::default() }),
        app_id: Some(APP_ID.into()),
        is_minimizable: false,
        focus: !scripted,
        ..Default::default()
    };
    if let Err(e) = cx.open_window(options, |window, cx| {
        devtools::start(window, cx);
        cx.new(|cx| {
            let focus = cx.focus_handle();
            focus.focus(window);
            LibraryOpenError { root, causes, focus, upgrade, scripted }
        })
    }) {
        logging::write(&format!("ERROR could not show the library error: {e:#}"));
        cx.quit();
    }
}

fn load_library_settings(cx: &mut App) {
    settings::load();
    settings::apply_appearance(&settings::prefs().appearance);
    settings::sync_dark(cx);
    themes::load(&settings::prefs().theme_id(), false, || cx.text_system().all_font_names());
}

fn main() {
    logging::init();
    let scripted = devtools::scripted();
    // No single-instance guard: copies may share a library (builds tested
    // side by side). `Store` rereads an index another copy rewrote before
    // writing its own.
    let root = store::Store::root_dir();
    logging::write(&format!("library {}", root.display()));
    // A new library is set up after first launch's pages pick where it goes.
    let onboard = onboarding::wanted(&root, scripted);
    let app = Application::new().with_assets(assets::Assets);
    // macOS keeps running after the last window closes (quick notes stay
    // available); clicking the Dock icon then brings the main window back.
    app.on_reopen(|cx| if cx.windows().is_empty() && cx.has_global::<shared_store::SharedStore>() { open_main_window(false, None, cx); });
    app.run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        set_app_icon();
        editor::math::load_fonts(cx);
        editor::drawing::load_fonts(cx);
        editor::image::init_pictures(cx);
        input::bind_keys(cx);
        editor::keymap::bind_keys(cx);
        editor::image::bind_keys(cx);
        editor::drawing::bind_keys(cx);
        app::bind_keys(cx);
        load_library_settings(cx);
        let quick_enabled = !scripted;
        cx.on_window_closed(move |cx| {
            // First launch and a failed library open have no workspace to reopen.
            if (!quick_enabled || !cfg!(target_os = "macos") || !cx.has_global::<shared_store::SharedStore>()) && cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        if onboard { onboarding::open(scripted, cx); }
        else if let Err(err) = start(scripted, None, cx) { show_library_open_error(&root, &err, scripted, cx); }
        if !scripted {
            cx.activate(true);
        }
    });
}
