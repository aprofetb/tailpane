//! Themes: built-in Tailpane Light/Dark plus any `*.json` theme files in
//! `%APPDATA%\Tailpane\themes` (gpui-component theme format, hot-reloaded).

use std::rc::Rc;

use gpui_kit::component::{ActiveTheme, Theme, ThemeConfig, ThemeMode, ThemeRegistry};
use gpui_kit::*;

use crate::highlight::Slot;

pub const LIGHT: &str = "Tailpane Light";
pub const DARK: &str = "Tailpane Dark";
pub const DIM: &str = "Tailpane Dim";

const BUILTIN: &str = include_str!("../themes/tailpane.json");

const README: &str = r##"Tailpane themes
================

Every *.json file in this folder is loaded as a theme and appears in
Settings > Appearance > Theme. Files are reloaded when they change.

Format (gpui-component theme set). Every colour is optional; missing
colours fall back to the built-in palette. Colours are #RRGGBB, #RRGGBBAA,
or Tailwind names like "neutral-200" or "red-500/40".

{
  "name": "My themes",
  "themes": [
    {
      "name": "Solarized Dark",
      "mode": "dark",
      "colors": {
        "background": "#002b36",
        "foreground": "#93a1a1",
        "border": "#0b3c47",
        "muted.background": "#073642",
        "muted.foreground": "#657b83",
        "selection.background": "#268bd240",
        "tab_bar.background": "#073642",
        "tab.active.background": "#002b36",
        "base.red": "#dc322f",
        "base.yellow": "#b58900",
        "base.blue": "#268bd2",
        "base.green": "#859900",
        "base.cyan": "#2aa198",
        "base.magenta": "#d33682"
      }
    }
  ]
}

Log colours used by highlight rules:
  error = base.red, warning = base.yellow, info = base.blue,
  success = base.green, muted = muted.foreground,
  accent1..6 = magenta, cyan, blue, green, yellow, red.

The full list of colour keys is in the Tailpane README.
"##;

/// Registers the built-in themes and starts watching the user themes folder.
pub fn init(cx: &mut App) {
    if let Err(e) = ThemeRegistry::global_mut(cx).load_themes_from_str(BUILTIN) {
        eprintln!("built-in themes failed to load: {e}");
    }
    let dir = tail_app::paths::themes_dir();
    let _ = std::fs::create_dir_all(&dir);
    let readme = dir.join("README.txt");
    if !readme.exists() {
        let _ = std::fs::write(&readme, README);
    }
    let _ = ThemeRegistry::watch_dir(dir, cx, |cx| restore_builtins(cx));
    // Every reload of the themes folder rebuilds the registry from the
    // library defaults plus the folder, dropping the built-in themes.
    cx.observe_global::<ThemeRegistry>(|cx| {
        if !ThemeRegistry::global(cx).themes().contains_key(&SharedString::from(LIGHT)) {
            restore_builtins(cx);
        }
    })
    .detach();
}

/// Puts the built-in themes back and re-applies the chosen theme.
fn restore_builtins(cx: &mut App) {
    if !ThemeRegistry::global(cx).themes().contains_key(&SharedString::from(LIGHT))
        && let Err(e) = ThemeRegistry::global_mut(cx).load_themes_from_str(BUILTIN)
    {
        eprintln!("built-in themes failed to load: {e}");
        return;
    }
    if cx.has_global::<crate::live::UiConfig>() {
        let setting = cx.global::<crate::live::UiConfig>().settings.theme.clone();
        apply(&setting, None, cx);
    }
}

fn config(name: &str, cx: &App) -> Option<Rc<ThemeConfig>> {
    ThemeRegistry::global(cx).themes().get(&SharedString::from(name.to_string())).cloned()
}

/// Names offered in settings: "system", "light", "dark", then installed themes.
pub fn choices(cx: &App) -> Vec<(SharedString, SharedString)> {
    let mut v: Vec<(SharedString, SharedString)> = vec![
        ("system".into(), "Follow system (light/dark)".into()),
        ("light".into(), "Light".into()),
        ("dark".into(), "Dark".into()),
        (DIM.into(), "Dim (soft dark)".into()),
    ];
    for t in ThemeRegistry::global(cx).sorted_themes() {
        let n = t.name.to_string();
        if n != LIGHT && n != DARK && n != DIM {
            v.push((n.clone().into(), n.into()));
        }
    }
    v
}

/// Applies the `theme` setting.
pub fn apply(setting: &str, window: Option<&mut Window>, cx: &mut App) {
    let (light, dark) = (config(LIGHT, cx), config(DARK, cx));
    match setting {
        "system" | "light" | "dark" => {
            {
                let t = Theme::global_mut(cx);
                if let Some(l) = light {
                    t.light_theme = l;
                }
                if let Some(d) = dark {
                    t.dark_theme = d;
                }
            }
            // Changing only the mode would keep colours left over from a
            // previously applied theme, so apply the whole theme each time.
            let mode = match setting {
                "light" => ThemeMode::Light,
                "dark" => ThemeMode::Dark,
                _ => ThemeMode::from(cx.window_appearance()),
            };
            let cfg = if mode == ThemeMode::Dark { config(DARK, cx) } else { config(LIGHT, cx) };
            match cfg {
                Some(cfg) => {
                    Theme::update(cx, |t| t.apply_config(&cfg));
                    if let Some(w) = window {
                        w.refresh();
                    }
                }
                None => Theme::change(mode, window, cx),
            }
        }
        name => match config(name, cx) {
            Some(cfg) => {
                Theme::update(cx, |t| t.apply_config(&cfg));
                if let Some(w) = window {
                    w.refresh();
                }
            }
            None => apply("system", window, cx),
        },
    }
}

/// Theme colour for a highlight slot.
pub fn slot_color(slot: Slot, cx: &App) -> Hsla {
    let t = cx.theme();
    match slot {
        Slot::Error => t.red,
        Slot::Warning => t.yellow,
        Slot::Info => t.blue,
        Slot::Success => t.green,
        Slot::Muted => t.muted_foreground,
        Slot::Accent(n) => match n {
            1 => t.magenta,
            2 => t.cyan,
            3 => t.blue,
            4 => t.green,
            5 => t.yellow,
            _ => t.red,
        },
        Slot::Rgb(v) => rgb(v).into(),
    }
}

/// Tab colours: the theme's six accent colours, in menu order, with the
/// names of their default hues.
pub const TAB_COLORS: [(&str, &str); 6] = [("accent3", "Blue"), ("accent2", "Cyan"), ("accent4", "Green"), ("accent5", "Yellow"), ("accent6", "Red"), ("accent1", "Magenta")];

/// A tab colour name the Colour menu offers; anything else (empty, typed
/// by hand in a file) counts as no colour.
pub fn tab_color_key(name: Option<&str>) -> Option<&'static str> {
    name.and_then(|n| TAB_COLORS.iter().find(|(k, _)| *k == n).map(|(k, _)| *k))
}

/// The colour of a tab colour name (`None` = no colour).
pub fn tab_color(name: Option<&str>, cx: &App) -> Option<Hsla> {
    tab_color_key(name).map(|n| slot_color(crate::highlight::Slot::parse(n), cx))
}

/// The slim bar beside a title that shows a tab's colour.
pub fn color_bar(name: Option<&str>, cx: &App) -> Option<Div> {
    tab_color(name, cx).map(|c| div().flex_none().w(px(4.)).h(px(14.)).rounded(px(2.)).bg(c))
}

pub fn is_dark(cx: &App) -> bool {
    cx.theme().is_dark()
}

