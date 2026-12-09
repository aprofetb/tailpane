//! Tailpane: fast multi-log tail viewer for Windows 11.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod app;
mod backup_view;
mod clipboard;
mod dialogs;
mod highlight;
mod info;
mod instance;
mod live;
mod logview;
mod picker;
mod workspaces_view;
mod selection;
mod settings_view;
mod shortcuts_view;
mod theme;
mod theme_editor;
mod pip;
mod save_lines;
mod winutil;

use std::path::PathBuf;

use gpui_kit::component::TitleBar;
use gpui_kit::*;
use tail_app::Settings;
use tail_app::workspaces::{self, AppState};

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

/// The kit's icons plus Tailpane's own (Lucide icons the kit does not bundle).
struct TailAssets;

macro_rules! own_icons {
    ($($name:literal),* $(,)?) => {
        const OWN_ICONS: &[(&str, &[u8])] = &[$((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*];
    };
}
own_icons!("wrap-text", "app-window", "picture-in-picture-2", "pin", "pin-off", "settings-2", "external-link", "maximize-2", "minimize-2", "pencil", "rotate-ccw", "panel-top", "file-clock");

impl AssetSource for TailAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        match OWN_ICONS.iter().find(|(p, _)| *p == path) {
            Some((_, bytes)) => Ok(Some(std::borrow::Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut v = gpui_kit::assets::Assets.list(path)?;
        v.extend(OWN_ICONS.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)));
        Ok(v)
    }
}

struct Args {
    workspace: Option<String>,
    files: Vec<PathBuf>,
    /// Where to put the window (set when switching workspaces in place).
    bounds: Option<String>,
}

/// `tailpane.exe [--workspace NAME] [--bounds [max:]x,y,w,h] [files...]`
/// (`--profile` / `-p` still work for `--workspace` / `-w`).
fn parse_args() -> Args {
    let mut out = Args { workspace: None, files: Vec::new(), bounds: None };
    let mut args = std::env::args_os().skip(1);
    let value = |v: Option<std::ffi::OsString>| v.map(|v| v.to_string_lossy().trim().to_string()).filter(|v| !v.is_empty());
    while let Some(a) = args.next() {
        let s = a.to_string_lossy().into_owned();
        if ["--workspace", "-w", "--profile", "-p"].contains(&s.as_str()) {
            out.workspace = value(args.next());
        } else if let Some(v) = s.strip_prefix("--workspace=").or_else(|| s.strip_prefix("--profile=")) {
            out.workspace = Some(v.trim().to_string()).filter(|v| !v.is_empty());
        } else if s == "--bounds" {
            out.bounds = value(args.next());
        } else if !s.starts_with("--") {
            out.files.push(PathBuf::from(a));
        }
    }
    out
}

/// 1400 × 880, or less to fit the screen (at a large interface scale).
fn default_window_size(cx: &App) -> Size<Pixels> {
    let want = size(px(1400.), px(880.));
    match cx.primary_display() {
        Some(d) => {
            let area = d.visible_bounds().size;
            size(want.width.min(area.width * 0.9), want.height.min(area.height * 0.9))
        }
        None => want,
    }
}

/// `[max:]x,y,w,h` (logical pixels) as window bounds.
pub fn parse_bounds(s: &str) -> Option<WindowBounds> {
    let (max, rest) = match s.strip_prefix("max:") {
        Some(r) => (true, r),
        None => (false, s),
    };
    let v: Vec<f32> = rest.split(',').map(|p| p.trim().parse::<f32>()).collect::<Result<_, _>>().ok()?;
    let [x, y, w, h] = v[..] else { return None };
    if !(w >= 200.0 && h >= 150.0) {
        return None;
    }
    let b = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    Some(if max { WindowBounds::Maximized(b) } else { WindowBounds::Windowed(b) })
}

/// The inverse of `parse_bounds`.
pub fn format_bounds(b: WindowBounds) -> String {
    let (max, r) = match b {
        WindowBounds::Windowed(r) => (false, r),
        WindowBounds::Maximized(r) | WindowBounds::Fullscreen(r) => (true, r),
    };
    format!("{}{},{},{},{}", if max { "max:" } else { "" }, f32::from(r.origin.x), f32::from(r.origin.y), f32::from(r.size.width), f32::from(r.size.height))
}

fn main() {
    trace("main");
    if std::env::var_os("TAILPANE_TRACE").is_some() {
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(5));
            use std::sync::atomic::Ordering::Relaxed;
            trace(&format!("renders in 5 s: root {} views {} root-render-us {} view-render-us {}", RENDERS_ROOT.swap(0, Relaxed), RENDERS_VIEW.swap(0, Relaxed), RENDER_US.swap(0, Relaxed), VIEW_US.swap(0, Relaxed)));
        });
    }
    let Args { workspace: ws_arg, files: paths, bounds } = parse_args();
    // Profiles and saved layouts of older versions become workspaces (once).
    workspaces::migrate();

    // Which workspace? An explicit --workspace wins. With nothing running,
    // open the startup (or last used) one. Otherwise ask (picker window).
    let choice: Option<String> = match ws_arg {
        Some(p) => Some(p),
        None if instance::any_running() => None,
        None => Some(AppState::load().initial_workspace()),
    };
    // That workspace is already open: give it the files and stop here.
    if let Some(p) = &choice
        && instance::is_running(p)
        && instance::hand_off(p, &paths)
    {
        return;
    }

    trace("instance checked");
    let application = gpui_kit::application().with_assets(TailAssets);
    trace("platform created");
    application.run(move |cx: &mut App| {
        trace("app run");
        cx.set_app_identity("Tailpane.LogViewer", "Tailpane");
        // Before the first window (the workspace picker too).
        winutil::set_ui_scale(Settings::load().ui_scale_percent);
        gpui_kit::init(cx);
        theme::init(cx);
        actions::apply(cx);
        match choice {
            Some(p) => {
                let at = bounds.as_deref().and_then(parse_bounds);
                if !start_workspace(&p, paths.clone(), at, cx) {
                    cx.quit();
                }
            }
            None => {
                theme::apply("system", None, cx);
                picker::open(paths.clone(), cx);
            }
        }
    });
}

/// Claims workspace `name` for this process and opens its main window (at
/// `at`, or centered). If another process got there first, hands the files
/// over and returns false.
pub fn start_workspace(name: &str, paths: Vec<PathBuf>, at: Option<WindowBounds>, cx: &mut App) -> bool {
    let mut state = AppState::load();
    if !workspaces::exists(name)
        && let Err(e) = workspaces::create(name)
    {
        eprintln!("cannot create workspace {name}: {e}");
        return false;
    }
    let Some(open_rx) = instance::acquire(name) else {
        instance::hand_off(name, &paths);
        return false;
    };
    tail_app::paths::set_workspace(name);
    state.last_workspace = Some(name.to_string());
    let _ = state.save();

    let settings = Settings::load();
    let theme_setting = settings.theme.clone();
    let cfg = UiConfig::new(settings, cx);
    cx.set_global(cfg);
    cx.set_global(live::SharedSearch::default());
    // The user's shortcuts (settings are loaded only now).
    actions::apply(cx);
    theme::apply(&theme_setting, None, cx);

    let title = if name == workspaces::DEFAULT { "Tailpane".to_string() } else { format!("Tailpane — {name}") };
    let opts = WindowOptions {
        window_bounds: Some(at.unwrap_or_else(|| WindowBounds::Windowed(Bounds::centered(None, default_window_size(cx), cx)))),
        window_min_size: Some(size(px(640.), px(400.))),
        ..TitleBar::window_options()
    };
    let res = gpui_kit::open_window(opts, cx, move |window, cx| {
        trace("window created");
        window.set_window_title(&title);
        let v = cx.new(|cx| TailApp::new(paths.clone(), open_rx.clone(), window, cx));
        trace("root view built");
        v
    });
    if let Err(e) = res {
        eprintln!("cannot open window: {e}");
        return false;
    }
    true
}
