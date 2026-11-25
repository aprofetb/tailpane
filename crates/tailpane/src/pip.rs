//! Picture-in-picture: one tab in a small borderless window that stays on
//! top of other apps. Drag the header to move it, drag an edge to resize.
//! Its own filter (optionally compact), opacity and flash on new lines.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tail_app::settings::clamp_opacity;
use tail_app::{FlashOn, PipPane, Rect, SessionId};
use tail_core::{LogSource, Status};

use crate::app::TailApp;
use crate::logview::{LogView, LogViewEvent};

/// How long the border stays lit after new lines.
const FLASH: Duration = Duration::from_millis(700);

pub struct PipView {
    pub id: u64,
    pub session: SessionId,
    /// Tab title, pushed by the app (the PiP never reads the app while
    /// drawing: its first frame is drawn while the app is mid-update).
    pub title: SharedString,
    /// Tab color, pushed by the app like the title.
    pub color: Option<String>,
    app: WeakEntity<TailApp>,
    main: AnyWindowHandle,
    pub view: Entity<LogView>,
    opacity: f32,
    flash: bool,
    flash_on: FlashOn,
    show_options: bool,
    slider: Entity<SliderState>,
    /// Counts at the last check (all lines / lines this view shows).
    last_any: u64,
    last_shown: u64,
    /// Baselines are set (the first check never flashes).
    ready: bool,
    flash_until: Option<Instant>,
    _flash_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// Opens a PiP window. `stagger` offsets the default position for each
/// window already open.
#[allow(clippy::too_many_arguments)]
pub fn open(pp: PipPane, title: SharedString, color: Option<String>, source: Arc<LogSource>, app: WeakEntity<TailApp>, main: AnyWindowHandle, stagger: f32, cx: &mut App) -> anyhow::Result<(AnyWindowHandle, Entity<PipView>)> {
    let bounds = match pp.rect {
        Some(r) => Bounds::new(point(px(r.x), px(r.y)), size(px(r.w.max(220.)), px(r.h.max(110.)))),
        None => {
            let (w, h) = (520.0, 260.0);
            let area = cx.primary_display().map(|d| d.visible_bounds()).unwrap_or(Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(800.))));
            let off = 28.0 * (stagger % 6.0);
            let x = f32::from(area.origin.x + area.size.width) - w - 24.0 - off;
            let y = f32::from(area.origin.y + area.size.height) - h - 24.0 - off;
            Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
        }
    };
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(220.), px(110.))),
        is_minimizable: false,
        focus: false,
        ..TitleBar::window_options()
    };
    gpui_kit::open_window(opts, cx, move |window, cx| {
        window.set_window_title("Tailpane — picture in picture");
        cx.new(|cx| PipView::new(pp, title, color, source, app, main, window, cx))
    })
}

impl PipView {
    #[allow(clippy::too_many_arguments)]
    fn new(pp: PipPane, title: SharedString, color: Option<String>, source: Arc<LogSource>, app: WeakEntity<TailApp>, main: AnyWindowHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let view = cx.new(|cx| LogView::new(pp.session.clone(), source, pp.view.follow, pp.view.wrap, pp.view.zoom, cx).with_original(pp.view.original_lines));
        if let Some(f) = &pp.view.filter {
            view.update(cx, |v, cx| {
                v.restore_filter(f, window, cx);
                v.set_filter_bar_hidden(!f.disabled, cx);
            });
        }
        let opacity = clamp_opacity(pp.opacity);
        let slider = cx.new(|_| SliderState::new().min(tail_app::settings::OPACITY_MIN * 100.0).max(100.0).step(5.0).default_value(opacity * 100.0));
        let subs = vec![
            // The app notifies the view when its log changes.
            cx.observe(&view, |this, _, cx| this.check_new_lines(cx)),
            cx.subscribe(&view, |this, _, ev: &LogViewEvent, cx| match ev {
                LogViewEvent::FilterChanged(f) => {
                    let f = f.clone();
                    // A new filter scans the file: those matches are not "new".
                    this.ready = false;
                    this.save(move |p| p.view.filter = f, cx);
                }
                LogViewEvent::PrefsChanged { wrap, zoom, original } => {
                    let (wrap, zoom, original) = (*wrap, *zoom, *original);
                    this.save(move |p| {
                        p.view.wrap = wrap;
                        p.view.zoom = zoom;
                        p.view.original_lines = original;
                    }, cx);
                    cx.notify();
                }
                LogViewEvent::BarsChanged => cx.notify(),
                LogViewEvent::ReachedEnd | LogViewEvent::Activated | LogViewEvent::RunHeld => {}
            }),
            cx.subscribe_in(&slider, window, |this, _, ev: &SliderEvent, window, cx| {
                let SliderEvent::Change(v) = ev else { return };
                this.opacity = clamp_opacity(v.start() / 100.0);
                crate::winutil::set_opacity(window, this.opacity);
                let o = this.opacity;
                this.save(move |p| p.opacity = o, cx);
                cx.notify();
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                if let WindowBounds::Windowed(b) = window.window_bounds() {
                    let r = Rect { x: f32::from(b.origin.x), y: f32::from(b.origin.y), w: f32::from(b.size.width), h: f32::from(b.size.height) };
                    this.save(move |p| p.rect = Some(r), cx);
                }
            }),
        ];
        // Alt+F4 (or anything else closing the window) forgets it.
        let me = cx.entity().downgrade();
        let id = pp.id;
        window.on_window_should_close(cx, move |_, cx| {
            if let Some(app) = me.upgrade().and_then(|m| m.read(cx).app.upgrade()) {
                app.update(cx, |a, cx| a.forget_pip(id, cx));
            }
            true
        });
        // Window styles once it exists on screen: on top, no taskbar button.
        window.on_next_frame(move |window, _| {
            crate::winutil::set_topmost(window, true);
            crate::winutil::hide_from_taskbar(window);
            if opacity < 1.0 {
                crate::winutil::set_opacity(window, opacity);
            }
        });
        PipView {
            id: pp.id,
            session: pp.session,
            title,
            color,
            app,
            main,
            view,
            opacity,
            flash: pp.flash,
            flash_on: pp.flash_on,
            show_options: false,
            slider,
            last_any: 0,
            last_shown: 0,
            ready: false,
            flash_until: None,
            _flash_task: None,
            _subs: subs,
        }
    }

    /// Saves a change to this window's state in the workspace. Deferred:
    /// the app may be mid-update (e.g. while it opens this window).
    fn save(&self, f: impl FnOnce(&mut PipPane) + 'static, cx: &mut Context<Self>) {
        let id = self.id;
        let app = self.app.clone();
        cx.defer(move |cx| {
            if let Some(app) = app.upgrade() {
                app.update(cx, |a, cx| a.update_pip(id, f, cx));
            }
        });
    }

    /// Lights the border when new lines arrive (as the flash setting says).
    fn check_new_lines(&mut self, cx: &mut Context<Self>) {
        let v = self.view.read(cx);
        let snap = v.source.snapshot();
        let any = snap.dropped_lines + snap.line_count;
        let shown = v.shown_count(&snap);
        let loading = snap.indexing.is_some() || matches!(snap.status, Status::Opening);
        let scanning = v.filter_progress(&snap).is_some_and(|(_, done, total)| done < total);
        let grew = match self.flash_on {
            FlashOn::AnyLine => any > self.last_any,
            FlashOn::Shown => shown > self.last_shown,
        };
        let trigger = self.ready && !loading && !scanning && grew;
        self.last_any = any;
        self.last_shown = shown;
        if !loading && !scanning {
            self.ready = true;
        }
        if trigger && self.flash {
            self.flash_until = Some(Instant::now() + FLASH);
            cx.notify();
            self._flash_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FLASH + Duration::from_millis(30)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
    }

    fn flashing(&self) -> bool {
        self.flash_until.is_some_and(|t| Instant::now() < t)
    }

    /// Eye button: open the filter; with a filter, collapse its bar (the
    /// filter stays) or show it again.
    fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.view.update(cx, |v, cx| {
            if !v.filter_open() {
                v.toggle_filter_bar(window, cx);
            } else if v.filter_bar_hidden() {
                v.set_filter_bar_hidden(false, cx);
            } else if v.filter_text(cx).is_some() {
                v.set_filter_bar_hidden(true, cx);
            } else {
                v.toggle_filter_bar(window, cx);
            }
        });
        cx.notify();
    }

    /// Shows this tab in the main window and brings it to the front.
    fn back_to_app(&mut self, cx: &mut Context<Self>) {
        let (app, id) = (self.app.clone(), self.session.clone());
        let _ = self.main.update(cx, |_, window, cx| {
            if let Some(app) = app.upgrade() {
                app.update(cx, |a, cx| a.show_session(&id, window, cx));
            }
            window.activate_window();
        });
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id;
        if let Some(app) = self.app.upgrade() {
            app.update(cx, |a, cx| a.forget_pip(id, cx));
        }
        window.remove_window();
    }
}

impl Render for PipView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title = self.title.clone();
        let v = self.view.read(cx);
        let status = Some(v.source.snapshot().status).filter(|s| *s != Status::Live);
        let follow = v.follow;
        let filter_on = v.filter_open();
        let compact_filter = if v.filter_bar_hidden() { v.filter_text(cx) } else { None };
        let flashing = self.flashing();
        let accent = theme.primary;

        let options = self.show_options.then(|| {
            let flash = self.flash;
            let flash_on = self.flash_on;
            let chip = |id: &'static str, label: &'static str, value: FlashOn| {
                Button::new(id).xsmall().when(flash_on == value, |b| b.primary()).when(flash_on != value, |b| b.outline()).label(label).on_click(cx.listener(move |this, _, _, cx| {
                    this.flash_on = value;
                    this.ready = false;
                    this.save(move |p| p.flash_on = value, cx);
                    cx.notify();
                }))
            };
            v_flex()
                .flex_none()
                .gap_1()
                .px_2()
                .py_1()
                .bg(theme.muted)
                .border_b_1()
                .border_color(theme.border)
                .text_xs()
                .child(h_flex().gap_2().items_center().child(div().w(px(56.)).child("Opacity")).child(div().flex_1().child(Slider::new(&self.slider))).child(div().w(px(36.)).child(format!("{:.0}%", self.opacity * 100.0))))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .flex_wrap()
                        .child(Checkbox::new("pip-flash").checked(flash).label("Flash on new lines").on_change(cx.listener(|this, v: &bool, _, cx| {
                            this.flash = *v;
                            let f = *v;
                            this.save(move |p| p.flash = f, cx);
                            cx.notify();
                        })))
                        .when(flash, |d| d.child(chip("pip-any", "Any line", FlashOn::AnyLine)).child(chip("pip-shown", "Lines shown here", FlashOn::Shown))),
                )
        });

        let header = h_flex()
            .flex_none()
            .h(px(26.))
            .pl_2()
            .pr_1()
            .gap_1()
            .items_center()
            .bg(if flashing { accent.opacity(0.25) } else { theme.title_bar })
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .child(
                // The draggable part: icon, title, status, compact filter.
                h_flex()
                    .id("pip-drag")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_1p5()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .children(crate::theme::color_bar(self.color.as_deref(), cx))
                    .child(Icon::empty().path("icons/picture-in-picture-2.svg").xsmall().text_color(accent))
                    .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(title))
                    .when_some(status, |d, st| d.child(div().flex_none().text_color(if st.is_problem() { theme.danger } else { theme.muted_foreground }).child(st.label()))),
            )
            .when_some(compact_filter, |d, f| {
                d.child(
                    Button::new("pip-filter-chip")
                        .xsmall()
                        .outline()
                        .icon(IconName::Eye)
                        .label(if f.chars().count() > 18 { format!("{}…", f.chars().take(18).collect::<String>()) } else { f })
                        .tooltip("Filtered: only matching lines are shown. Click to edit.")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.view.update(cx, |v, cx| v.set_filter_bar_hidden(false, cx));
                        })),
                )
            })
            .child(Button::new("pip-follow").xsmall().when(follow, |b| b.primary()).when(!follow, |b| b.ghost()).icon(IconName::ArrowDown).tooltip(if follow { "Following new lines (click to pause)" } else { "Paused — click to follow" }).on_click(cx.listener(|this, _, _, cx| {
                this.view.update(cx, |v, cx| {
                    let f = !v.follow;
                    v.set_follow(f, cx);
                });
            })))
            .child(Button::new("pip-filter").xsmall().when(filter_on, |b| b.primary()).when(!filter_on, |b| b.ghost()).icon(IconName::Eye).tooltip("Filter: show only matching lines (click again to hide the filter bar)").on_click(cx.listener(|this, _, w, cx| this.toggle_filter(w, cx))))
            .child(Button::new("pip-options").xsmall().when(self.show_options, |b| b.primary()).when(!self.show_options, |b| b.ghost()).icon(Icon::empty().path("icons/settings-2.svg")).tooltip("Opacity and flash").on_click(cx.listener(|this, _, _, cx| {
                this.show_options = !this.show_options;
                cx.notify();
            })))
            .child(Button::new("pip-back").xsmall().ghost().icon(Icon::empty().path("icons/external-link.svg")).tooltip("Show in Tailpane").on_click(cx.listener(|this, _, _, cx| this.back_to_app(cx))))
            .child(Button::new("pip-close").xsmall().ghost().icon(IconName::Close).tooltip("Close picture in picture").on_click(cx.listener(|this, _, w, cx| this.close(w, cx))));

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .border_2()
            .border_color(if flashing { accent } else { theme.border })
            .child(header)
            .children(options)
            .child(div().flex_1().min_h_0().child(self.view.clone()))
    }
}
