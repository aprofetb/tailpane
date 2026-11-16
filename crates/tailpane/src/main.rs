//! Tailpane: fast multi-log tail viewer for Windows 11.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app;
mod dialogs;
mod highlight;
mod instance;
mod live;
mod logview;
mod settings_view;
mod theme;

use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use tail_app::Settings;

use crate::app::TailApp;
use crate::live::UiConfig;

/// Startup timing, written to %TEMP%/tailpane-startup.txt when TAILPANE_TRACE is set.
pub fn trace(what: &str) {
    use std::sync::OnceLock;
    static T0: OnceLock<std::time::Instant> = OnceLock::new();
    let t0 = *T0.get_or_init(std::time::Instant::now);
    if std::env::var_os("TAILPANE_TRACE").is_some() {
        use std::io::Write;
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("tailpane-startup.txt")) {
            let _ = writeln!(f, "{:>8.1} ms  {what}", t0.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

pub static RENDERS_ROOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static RENDERS_VIEW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static RENDER_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static VIEW_US: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn main() {
    trace("main");
    if std::env::var_os("TAILPANE_TRACE").is_some() {
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            use std::sync::atomic::Ordering::Relaxed;
            trace(&format!("renders in 5 s: root {} views {} root-render-us {} view-render-us {}", RENDERS_ROOT.swap(0, Relaxed), RENDERS_VIEW.swap(0, Relaxed), RENDER_US.swap(0, Relaxed), VIEW_US.swap(0, Relaxed)));
        });
    }
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).filter(|a| !a.to_string_lossy().starts_with("--")).map(PathBuf::from).collect();

    // A second launch (e.g. "Open with") hands its files to the running window.
    let open_rx = match instance::acquire(&paths) {
        instance::Instance::Secondary => return,
        instance::Instance::Primary(rx) => rx,
    };

    trace("instance checked");
    let application = gpui_kit::application();
    trace("platform created");
    let application = application.with_assets(gpui_kit::assets::Assets);
    trace("assets");
    application.run(move |cx: &mut App| {
        trace("app run");
        cx.set_app_identity("Tailpane.LogViewer", "Tailpane");
        gpui_kit::init(cx);
        trace("gpui_kit init");
        theme::init(cx);
        trace("themes");
        actions::bind(cx);
        let settings = Settings::load();
        let theme_setting = settings.theme.clone();
        trace("settings");
        let cfg = UiConfig::new(settings, cx);
        trace("ui config (fonts)");
        cx.set_global(cfg);
        theme::apply(&theme_setting, None, cx);

        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1400.), px(880.)), cx))),
            window_min_size: Some(size(px(640.), px(400.))),
            ..TitleBar::window_options()
        };
        let res = gpui_kit::open_window(opts, cx, move |window, cx| {
            trace("window created");
            window.set_window_title("Tailpane");
            let v = cx.new(|cx| TailApp::new(paths.clone(), open_rx.clone(), window, cx));
            trace("root view built");
            v
        });
        trace("open_window returned");
        if let Err(e) = res {
            eprintln!("cannot open window: {e}");
            cx.quit();
        }
    });
}
