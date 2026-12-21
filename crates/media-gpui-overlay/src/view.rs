use std::sync::Arc;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, BorderStyle, Bounds, Context, Corners, Edges, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, KeyBinding, ObjectFit, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Subscription, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions, actions, canvas, div, img, point, px, quad, rgba, size, svg,
};
use media_core::{
    PlaybackStatus, PlayerSnapshot, SavedTarget, cycle_source_index, format_time_us,
};

use crate::assets;
use crate::config::{self, AppConfig, ResolvedKeybindings};
use crate::hooks::{OverlayCommand, OverlayController};
use crate::platform_window::OverlayWindowGuard;

const WINDOW_MARGIN: f32 = 10.0;
const CARD_WIDTH: f32 = 490.0;
const CARD_PADDING: f32 = 14.0;
const CARD_BORDER: f32 = 2.0;
const CARD_GAP: f32 = 10.0;
const CARD_RADIUS: f32 = 16.0;
const LIST_INSET: f32 = 2.0;
const ROW_BORDER: f32 = 1.5;
const MAX_VISIBLE_ITEMS: usize = 3;
const ROW_HEIGHT: f32 = 64.0;
const ROW_GAP: f32 = 6.0;
const HEADER_HEIGHT: f32 = 24.0;
const FOOTER_HEIGHT: f32 = 24.0;
const CHROME_HEIGHT: f32 =
    CARD_PADDING * 2.0 + CARD_BORDER * 2.0 + CARD_GAP * 2.0 + HEADER_HEIGHT + FOOTER_HEIGHT;
const POPUP_MIN_LIFETIME: Duration = Duration::from_millis(250);
const UNMAXIMIZE_GRACE_PERIOD: Duration = Duration::from_millis(120);

actions!(
    media_overlay,
    [
        MoveDownAction,
        MoveUpAction,
        ConfirmSelectAction,
        HideOverlayAction,
        PlayPauseAction,
        NextTrackAction,
        PrevTrackAction,
        SeekForwardAction,
        SeekBackwardAction,
        NextSourceAction,
        PrevSourceAction,
        ReloadConfigAction,
    ]
);

#[cfg(feature = "volume")]
actions!(media_overlay_volume, [VolumeUpAction, VolumeDownAction]);

/// Minimal invisible 1x1 keeper window that keeps GPUI's graphics context pre-warmed
/// without appearing in the taskbar, dock, or window switcher.
struct KeeperView {
    window_guard: OverlayWindowGuard,
    unmap_pending: bool,
}

impl KeeperView {
    fn new(window: &mut Window) -> Self {
        Self {
            window_guard: OverlayWindowGuard::attach(window, true),
            unmap_pending: false,
        }
    }
}

impl Render for KeeperView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.unmap_pending {
            self.unmap_pending = true;
            cx.spawn(async move |this, cx| {
                let _ = this.update(cx, |view, _cx| {
                    view.unmap_pending = false;
                    view.window_guard.unmap_keeper_surface();
                });
            })
            .detach();
        }
        div().size_full().bg(rgba(0x0000_0000))
    }
}

pub struct DaemonState {
    pub config: AppConfig,
    pub controller: Arc<dyn OverlayController>,
    pub items: Vec<PlayerSnapshot>,
    pub saved_target: Option<SavedTarget>,
    pub popup: Option<WindowHandle<MediaOverlayView>>,
    pub popup_visible: bool,
    pub popup_opened_at: Option<Instant>,
    pub last_refresh: Instant,
    pub toast: Option<(String, Instant)>,
    pub quit_on_close: bool,
}

impl Global for DaemonState {}

impl DaemonState {
    fn new(
        config: AppConfig,
        controller: Arc<dyn OverlayController>,
        quit_on_close: bool,
    ) -> Self {
        let items = controller.discover();
        let saved_target = items.first().map(SavedTarget::from);
        Self {
            config,
            controller,
            items,
            saved_target,
            popup: None,
            popup_visible: false,
            popup_opened_at: None,
            last_refresh: Instant::now(),
            toast: None,
            quit_on_close,
        }
    }

    fn is_popup_visible(&self) -> bool {
        self.popup.is_some() && self.popup_visible
    }

    fn active_toast(&self) -> Option<&str> {
        self.toast.as_ref().and_then(|(msg, until)| {
            if Instant::now() < *until {
                Some(msg.as_str())
            } else {
                None
            }
        })
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now() + Duration::from_secs(2)));
    }

    fn apply_discovered(&mut self, items: Vec<PlayerSnapshot>) {
        self.items = items;
        self.last_refresh = Instant::now();

        if let Some(saved) = &mut self.saved_target {
            if let Some(idx) = saved.find_index(&self.items) {
                let live = &self.items[idx];
                saved.id = live.id.clone();
                if !live.backend_id.is_empty() {
                    saved.backend_id = live.backend_id.clone();
                }
                saved.app_name = live.app_name.clone();
                #[cfg(feature = "volume")]
                {
                    if live.sink_input_id.is_some() {
                        saved.sink_input_id = live.sink_input_id;
                    }
                    if let Some(vol) = live.volume {
                        saved.last_volume = vol;
                    }
                    saved.muted = live.muted;
                }
            }
        } else {
            self.saved_target = self.items.first().map(SavedTarget::from);
        }
    }

    fn select_by_id(&mut self, id: &str) {
        if let Some(item) = self.items.iter().find(|i| i.id == id).cloned() {
            eprintln!(
                "[media-ctl] saved target source: {} (backend={})",
                item.app_name, item.backend_id
            );
            self.saved_target = Some(SavedTarget::from(&item));
        }
    }

    fn cycle_source(&mut self, forward: bool) -> Option<usize> {
        let next_idx = cycle_source_index(&self.items, self.saved_target.as_ref(), forward)?;
        let id = self.items[next_idx].id.clone();
        self.select_by_id(&id);
        Some(next_idx)
    }
}

pub struct MediaOverlayView {
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    cursor: usize,
    opened_at: Instant,
    unmaximize_fallback_scheduled: bool,
    window_guard: OverlayWindowGuard,
    _bounds_subscription: Subscription,
}

impl MediaOverlayView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let window_guard = OverlayWindowGuard::attach(window, false);
        let state = cx.global::<DaemonState>();
        let cursor = state
            .saved_target
            .as_ref()
            .and_then(|s| s.find_index(&state.items))
            .unwrap_or(0);
        let scroll_handle = ScrollHandle::new();
        let offset = scroll_offset_for_cursor(cursor, state.items.len(), 0.0);
        if offset > 0.0 {
            scroll_handle.set_offset(point(px(0.0), px(-offset)));
        }
        let bounds_subscription = cx.observe_window_bounds(window, |view, window, cx| {
            view.window_guard.ensure_taskbar_hidden();
            let count = cx.global::<DaemonState>().items.len();
            sync_popup_window_size(window, count);
            #[cfg(windows)]
            win_window::center_popup(window, false);
            cx.notify();
        });
        Self {
            focus_handle: cx.focus_handle(),
            scroll_handle,
            cursor,
            opened_at: Instant::now(),
            unmaximize_fallback_scheduled: false,
            window_guard,
            _bounds_subscription: bounds_subscription,
        }
    }

    fn ensure_cursor_visible(&mut self, item_count: usize) {
        if item_count == 0 {
            self.cursor = 0;
            self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
            return;
        }
        if self.cursor >= item_count {
            self.cursor = item_count - 1;
        }
        let current_top = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let target_top = scroll_offset_for_cursor(self.cursor, item_count, current_top);
        if (target_top - current_top).abs() > f32::EPSILON {
            self.scroll_handle.set_offset(point(px(0.0), px(-target_top)));
        }
    }
}

impl Focusable for MediaOverlayView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn with_alpha(color: u32, alpha: u8) -> u32 {
    (color & 0xffff_ff00) | (alpha as u32)
}

fn snap_bounds_to_device_pixels(bounds: Bounds<gpui::Pixels>, scale: f32) -> Bounds<gpui::Pixels> {
    if scale <= 0.0 {
        return bounds;
    }
    let left = (f32::from(bounds.origin.x) * scale).ceil() / scale;
    let top = (f32::from(bounds.origin.y) * scale).ceil() / scale;
    let right = ((f32::from(bounds.right()) * scale).floor() / scale).max(left);
    let bottom = ((f32::from(bounds.bottom()) * scale).floor() / scale).max(top);
    Bounds::from_corners(point(px(left), px(top)), point(px(right), px(bottom)))
}

fn snap_border_width(width: f32, scale: f32) -> f32 {
    if scale > 0.0 {
        (width * scale).round().max(1.0) / scale
    } else {
        width.max(1.0)
    }
}

fn rounded_quad_frame(
    bg: u32,
    border_color: u32,
    border_width: f32,
    radius: f32,
) -> impl IntoElement {
    let bg = rgba(bg);
    let border = rgba(border_color);
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = window.scale_factor();
            let snapped = snap_bounds_to_device_pixels(bounds, scale);
            let snapped_border = snap_border_width(border_width, scale);
            window.paint_quad(quad(
                snapped,
                Corners::all(px(radius)),
                bg,
                Edges::all(px(snapped_border)),
                border,
                BorderStyle::Solid,
            ));
        },
    )
    .absolute()
    .inset_0()
}

fn status_icon_path(status: PlaybackStatus) -> &'static str {
    match status {
        PlaybackStatus::Playing => assets::ICON_PLAY,
        PlaybackStatus::Paused => assets::ICON_PAUSE,
        PlaybackStatus::Stopped | PlaybackStatus::Unknown => assets::ICON_STOP,
    }
}

fn dismiss_popup(view: &mut MediaOverlayView, window: &mut Window, cx: &mut App) {
    let quit = cx.global::<DaemonState>().quit_on_close;
    #[cfg(windows)]
    if !quit {
        let st = cx.global_mut::<DaemonState>();
        st.popup_visible = false;
        st.popup_opened_at = None;
        win_window::hide_popup(window);
        return;
    }

    {
        let st = cx.global_mut::<DaemonState>();
        st.popup = None;
        st.popup_visible = false;
        st.popup_opened_at = None;
    }
    view.window_guard.release();
    window.remove_window();
    if quit {
        cx.quit();
    }
}

impl Render for MediaOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if should_defer_maximized_frame(
            window.is_fullscreen(),
            window.is_maximized(),
            self.opened_at.elapsed(),
        ) {
            let count = cx.global::<DaemonState>().items.len();
            sync_popup_window_size(window, count);
            if !self.unmaximize_fallback_scheduled {
                self.unmaximize_fallback_scheduled = true;
                let remaining = UNMAXIMIZE_GRACE_PERIOD.saturating_sub(self.opened_at.elapsed());
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(remaining).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
            return div()
                .track_focus(&self.focus_handle)
                .size_full()
                .bg(rgba(0x0000_0000));
        }

        let state = cx.global::<DaemonState>();
        let theme = state.config.theme;
        let kb = state.config.keybindings.clone();
        let items = state.items.clone();
        let saved_target = state.saved_target.clone();

        if !items.is_empty() && self.cursor >= items.len() {
            self.cursor = items.len() - 1;
        }
        let cursor = self.cursor;

        let active_badge = saved_target
            .as_ref()
            .map(|s| format!("Target: {}", s.app_name));
        let toast = state.active_toast().map(ToOwned::to_owned);

        let mut list = div()
            .id("media-list")
            .flex_1()
            .min_h(px(0.0))
            .p(px(LIST_INSET))
            .overflow_y_scroll()
            .track_scroll(&self.scroll_handle)
            .flex()
            .flex_col()
            .gap(px(ROW_GAP));

        if items.is_empty() {
            list = list.child(
                div()
                    .h(px(ROW_HEIGHT))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .px(px(14.0))
                    .rounded(px(10.0))
                    .bg(rgba(theme.surface))
                    .text_color(rgba(theme.text_muted))
                    .text_size(px(13.0))
                    .child("No active media players or audio streams"),
            );
        } else {
            let saved_idx = saved_target.as_ref().and_then(|s| s.find_index(&items));
            for (idx, item) in items.iter().enumerate() {
                let is_saved = saved_idx == Some(idx);
                let is_focused = idx == cursor;
                let item_id = item.id.clone();

                let status_color = match item.status {
                    PlaybackStatus::Playing => rgba(theme.playing),
                    PlaybackStatus::Paused => rgba(theme.paused),
                    _ => rgba(theme.text_muted),
                };

                let subtitle = if item.metadata.artist.is_empty() {
                    item.app_name.clone()
                } else {
                    format!("{} · {}", item.app_name, item.metadata.artist)
                };

                #[cfg(feature = "volume")]
                let is_muted = item.muted;
                #[cfg(not(feature = "volume"))]
                let is_muted = false;

                let (time_label, progress_ratio) = match (item.position_us(), item.length_us()) {
                    (Some(pos), Some(len)) if len > 0 => {
                        let ratio = (pos.max(0) as f32 / len as f32).clamp(0.0, 1.0);
                        (
                            format!("{} / {}", format_time_us(pos), format_time_us(len)),
                            Some(ratio),
                        )
                    }
                    (Some(pos), None) if pos > 0 => (format_time_us(pos), None),
                    _ if is_muted => ("Muted".to_string(), None),
                    _ => ("Live".to_string(), None),
                };

                let bar_width: f32 = 82.0;
                let bar_fill_w = progress_ratio
                    .map(|r| (r * bar_width).round())
                    .unwrap_or(0.0);

                let icon_box = if let Some(path) = &item.icon_path {
                    div()
                        .size(px(40.0))
                        .rounded(px(10.0))
                        .overflow_hidden()
                        .bg(rgba(theme.border))
                        .flex_shrink_0()
                        .child(
                            img(path.clone())
                                .size(px(40.0))
                                .object_fit(ObjectFit::Cover),
                        )
                } else {
                    div()
                        .size(px(40.0))
                        .rounded(px(10.0))
                        .bg(if is_saved || is_focused {
                            rgba(with_alpha(theme.accent, 0x38))
                        } else {
                            rgba(theme.border)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .text_size(px(18.0))
                        .text_color(rgba(theme.text))
                        .child(SharedString::from(item.icon_glyph.clone()))
                };

                let row_border_color = if is_focused {
                    theme.border_focus
                } else if is_saved {
                    theme.border_active
                } else {
                    theme.border
                };

                let row = div()
                    .id(SharedString::from(format!("media-row-{idx}")))
                    .relative()
                    .h(px(ROW_HEIGHT))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(13.0))
                    .py(px(11.0))
                    .rounded(px(11.0))
                    .bg(if is_focused {
                        rgba(theme.surface_hover)
                    } else if is_saved {
                        rgba(theme.surface_active)
                    } else {
                        rgba(theme.surface)
                    })
                    .hover(move |s| s.bg(rgba(theme.surface_hover)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |view, _ev, window, cx| {
                        cx.global_mut::<DaemonState>().select_by_id(&item_id);
                        dismiss_popup(view, window, cx);
                    }))
                    .child(rounded_quad_frame(
                        0x0000_0000,
                        row_border_color,
                        ROW_BORDER,
                        11.0,
                    ))
                    .child(icon_box)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        svg()
                                            .path(status_icon_path(item.status))
                                            .size(px(12.0))
                                            .text_color(status_color)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(13.5))
                                            .text_color(rgba(theme.text))
                                            .child(SharedString::from(
                                                item.display_title().to_string(),
                                            )),
                                    )
                                    .when(is_saved, |el| {
                                        el.child(
                                            svg()
                                                .path(assets::ICON_ACTIVE)
                                                .size(px(13.0))
                                                .text_color(rgba(theme.playing))
                                                .flex_shrink_0(),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.5))
                                    .text_color(rgba(theme.text_muted))
                                    .child(SharedString::from(format!(
                                        "{} · {}",
                                        item.status.label(),
                                        subtitle
                                    ))),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap(px(5.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if is_focused || is_saved {
                                        rgba(theme.text)
                                    } else {
                                        rgba(theme.text_muted)
                                    })
                                    .child(SharedString::from(time_label)),
                            )
                            .child(
                                div()
                                    .w(px(bar_width))
                                    .h(px(4.5))
                                    .rounded(px(99.0))
                                    .bg(rgba(theme.progress_bg))
                                    .overflow_hidden()
                                    .when(progress_ratio.is_some(), |el| {
                                        el.child(
                                            div()
                                                .h(px(4.5))
                                                .w(px(bar_fill_w))
                                                .rounded(px(99.0))
                                                .bg(if is_saved {
                                                    rgba(theme.progress_fill_active)
                                                } else if is_focused {
                                                    rgba(theme.accent)
                                                } else {
                                                    rgba(theme.progress_fill)
                                                }),
                                        )
                                    }),
                            ),
                    );

                list = list.child(row);
            }
        }

        let footer_hints = format!(
            "{} Play · {}/{} Track · {}/{} ±{}s · {} Reload",
            kb.play_pause.display,
            kb.next.display,
            kb.previous.display,
            kb.seek_backward.display,
            kb.seek_forward.display,
            state.config.seek_step_secs,
            kb.reload_config.display,
        );

        let card = div()
            .relative()
            .w(px(CARD_WIDTH))
            .h(px(card_height(items.len())))
            .flex_shrink_0()
            .p(px(CARD_PADDING + CARD_BORDER))
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .child(rounded_quad_frame(
                theme.bg,
                theme.border,
                CARD_BORDER,
                CARD_RADIUS,
            ))
            .child(
                div()
                    .h(px(HEADER_HEIGHT))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(2.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                img(assets::ICON_APP)
                                    .size(px(18.0))
                                    .rounded(px(4.0))
                                    .flex_shrink_0(),
                            )
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .text_color(rgba(theme.text))
                                    .child("Media Source"),
                            )
                            .when_some(active_badge, |el, msg| {
                                el.child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(1.5))
                                        .rounded(px(6.0))
                                        .bg(rgba(with_alpha(theme.playing, 0x26)))
                                        .text_size(px(10.5))
                                        .text_color(rgba(theme.playing))
                                        .child(SharedString::from(msg)),
                                )
                            })
                            .when_some(toast, |el, msg| {
                                el.child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(1.5))
                                        .rounded(px(6.0))
                                        .bg(rgba(with_alpha(theme.accent, 0x26)))
                                        .text_size(px(10.5))
                                        .text_color(rgba(theme.accent))
                                        .child(SharedString::from(msg)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("close-btn")
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .text_size(px(11.0))
                            .text_color(rgba(theme.text_muted))
                            .hover(move |s| {
                                s.bg(rgba(theme.surface_hover))
                                    .text_color(rgba(theme.text))
                            })
                            .cursor_pointer()
                            .on_click(cx.listener(|view, _, window, cx| {
                                dismiss_popup(view, window, cx);
                            }))
                            .child("Esc"),
                    ),
            )
            .child(list)
            .child(
                div()
                    .h(px(FOOTER_HEIGHT))
                    .flex_shrink_0()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(rgba(theme.border))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.5))
                    .text_color(rgba(theme.text_muted))
                    .child(SharedString::from(footer_hints))
                    .child(SharedString::from(kb.toggle_overlay.display)),
            );

        let root = div()
            .track_focus(&self.focus_handle)
            .key_context("MediaOverlay")
            .on_action(cx.listener(|view, _: &MoveDownAction, _, cx| {
                let len = cx.global::<DaemonState>().items.len();
                if len > 0 {
                    view.cursor = (view.cursor + 1) % len;
                    view.ensure_cursor_visible(len);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|view, _: &MoveUpAction, _, cx| {
                let len = cx.global::<DaemonState>().items.len();
                if len > 0 {
                    view.cursor = (view.cursor + len - 1) % len;
                    view.ensure_cursor_visible(len);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|view, _: &ConfirmSelectAction, window, cx| {
                let selected_id = cx
                    .global::<DaemonState>()
                    .items
                    .get(view.cursor)
                    .map(|i| i.id.clone());
                if let Some(id) = selected_id {
                    cx.global_mut::<DaemonState>().select_by_id(&id);
                }
                dismiss_popup(view, window, cx);
            }))
            .on_action(cx.listener(|_, _: &PlayPauseAction, _, cx| {
                handle_command(OverlayCommand::PlayPause, cx);
            }))
            .on_action(cx.listener(|_, _: &NextTrackAction, _, cx| {
                handle_command(OverlayCommand::NextTrack, cx);
            }))
            .on_action(cx.listener(|_, _: &PrevTrackAction, _, cx| {
                handle_command(OverlayCommand::PrevTrack, cx);
            }))
            .on_action(cx.listener(|_, _: &SeekForwardAction, _, cx| {
                handle_command(OverlayCommand::SeekForward, cx);
            }))
            .on_action(cx.listener(|_, _: &SeekBackwardAction, _, cx| {
                handle_command(OverlayCommand::SeekBackward, cx);
            }))
            .on_action(cx.listener(|_, _: &NextSourceAction, _, cx| {
                handle_command(OverlayCommand::NextSource, cx);
            }))
            .on_action(cx.listener(|_, _: &PrevSourceAction, _, cx| {
                handle_command(OverlayCommand::PrevSource, cx);
            }))
            .on_action(cx.listener(|_, _: &ReloadConfigAction, _, cx| {
                handle_command(OverlayCommand::ReloadConfig, cx);
            }))
            .on_action(cx.listener(|view, _: &HideOverlayAction, window, cx| {
                dismiss_popup(view, window, cx);
            }));

        #[cfg(feature = "volume")]
        let root = root
            .on_action(cx.listener(|_, _: &VolumeUpAction, _, cx| {
                handle_command(OverlayCommand::VolumeUp, cx);
            }))
            .on_action(cx.listener(|_, _: &VolumeDownAction, _, cx| {
                handle_command(OverlayCommand::VolumeDown, cx);
            }));

        root.size_full()
            .flex()
            .items_center()
            .justify_center()
            .p(px(WINDOW_MARGIN))
            .bg(rgba(0x0000_0000))
            .child(card)
    }
}

fn list_height(item_count: usize) -> f32 {
    let visible = item_count.clamp(1, MAX_VISIBLE_ITEMS);
    LIST_INSET * 2.0 + visible as f32 * ROW_HEIGHT + visible.saturating_sub(1) as f32 * ROW_GAP
}

fn card_height(item_count: usize) -> f32 {
    CHROME_HEIGHT + list_height(item_count)
}

fn overlay_width() -> f32 {
    CARD_WIDTH + WINDOW_MARGIN * 2.0
}

fn overlay_height(item_count: usize) -> f32 {
    WINDOW_MARGIN * 2.0 + card_height(item_count)
}

fn overlay_size(item_count: usize) -> gpui::Size<gpui::Pixels> {
    size(px(overlay_width()), px(overlay_height(item_count)))
}

fn scroll_offset_for_cursor(cursor: usize, item_count: usize, current_scroll_top: f32) -> f32 {
    if item_count <= MAX_VISIBLE_ITEMS {
        return 0.0;
    }
    let clamped_cursor = cursor.min(item_count - 1);
    let viewport_h = list_height(item_count);
    let content_h =
        LIST_INSET * 2.0 + item_count as f32 * ROW_HEIGHT + (item_count - 1) as f32 * ROW_GAP;
    let max_scroll = (content_h - viewport_h).max(0.0);

    let pitch = ROW_HEIGHT + ROW_GAP;
    let item_top = clamped_cursor as f32 * pitch;
    let item_bottom = item_top + ROW_HEIGHT + LIST_INSET * 2.0;

    let mut scroll_top = current_scroll_top.clamp(0.0, max_scroll);
    if item_top < scroll_top {
        scroll_top = item_top;
    } else if item_bottom > scroll_top + viewport_h {
        scroll_top = item_bottom - viewport_h;
    }
    scroll_top.clamp(0.0, max_scroll)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopupSizeAction {
    None,
    ExitFullscreen,
    #[cfg(target_os = "linux")]
    Unmaximize,
    Resize(gpui::Size<gpui::Pixels>),
}

fn plan_popup_size_action(
    is_fullscreen: bool,
    is_maximized: bool,
    current_size: gpui::Size<gpui::Pixels>,
    item_count: usize,
) -> PopupSizeAction {
    if is_fullscreen {
        return PopupSizeAction::ExitFullscreen;
    }
    #[cfg(target_os = "linux")]
    if is_maximized {
        return PopupSizeAction::Unmaximize;
    }
    #[cfg(not(target_os = "linux"))]
    let _ = is_maximized;

    let target = overlay_size(item_count);
    if current_size != target {
        PopupSizeAction::Resize(target)
    } else {
        PopupSizeAction::None
    }
}

fn should_defer_maximized_frame(is_fullscreen: bool, is_maximized: bool, elapsed: Duration) -> bool {
    (is_fullscreen || is_maximized) && elapsed < UNMAXIMIZE_GRACE_PERIOD
}

#[cfg(any(windows, test))]
fn centered_origin(work: (i32, i32, i32, i32), win_size: (i32, i32)) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    let work_w = (right - left).max(0);
    let work_h = (bottom - top).max(0);
    let win_w = win_size.0.max(0);
    let win_h = win_size.1.max(0);
    let x = left + (work_w - win_w).max(0) / 2;
    let y = top + (work_h - win_h).max(0) / 2;
    (x, y)
}

fn sync_popup_window_size(window: &mut Window, item_count: usize) {
    match plan_popup_size_action(
        window.is_fullscreen(),
        window.is_maximized(),
        window.viewport_size(),
        item_count,
    ) {
        PopupSizeAction::None => {}
        PopupSizeAction::ExitFullscreen => window.toggle_fullscreen(),
        #[cfg(target_os = "linux")]
        PopupSizeAction::Unmaximize => window.zoom_window(),
        PopupSizeAction::Resize(target) => {
            window.resize(target);
            #[cfg(windows)]
            win_window::center_popup(window, false);
        }
    }
}

#[cfg(windows)]
mod win_window {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::atomic::{AtomicIsize, Ordering};

    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{
        DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmExtendFrameIntoClientArea,
        DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
        MONITORINFO, MonitorFromPoint, MonitorFromWindow,
    };
    use windows::Win32::UI::Controls::MARGINS;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
        HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, SW_HIDE, SW_SHOW, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_BORDER, WS_CAPTION, WS_DLGFRAME,
        WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };

    use super::centered_origin;

    static PREV_FOREGROUND: AtomicIsize = AtomicIsize::new(0);

    fn hwnd_from_window(window: &Window) -> Option<HWND> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(HWND(win32.hwnd.get() as *mut c_void)),
            _ => None,
        }
    }

    unsafe fn target_monitor(hwnd: HWND, prefer_active: bool) -> HMONITOR {
        if prefer_active {
            // SAFETY: Win32 window/cursor queries on valid handles or out-pointers.
            unsafe {
                let fg = GetForegroundWindow();
                if !fg.0.is_null()
                    && fg != hwnd
                    && IsWindow(Some(fg)).as_bool()
                    && IsWindowVisible(fg).as_bool()
                    && !IsIconic(fg).as_bool()
                {
                    return MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
                }
                let mut cursor = POINT::default();
                if GetCursorPos(&mut cursor).is_ok() {
                    return MonitorFromPoint(cursor, MONITOR_DEFAULTTOPRIMARY);
                }
            }
        }
        // SAFETY: hwnd is a valid live Win32 window handle owned by this process.
        unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) }
    }

    unsafe fn compute_centered_pos(hwnd: HWND, prefer_active: bool) -> Option<(i32, i32, RECT)> {
        // SAFETY: hwnd is a valid live Win32 window handle; structs are initialized with cbSize.
        unsafe {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).ok()?;
            let win_w = rect.right - rect.left;
            let win_h = rect.bottom - rect.top;
            if win_w <= 0 || win_h <= 0 {
                return None;
            }
            let hmon = target_monitor(hwnd, prefer_active);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(hmon, &mut info).as_bool() {
                return None;
            }
            let work = (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            );
            let (x, y) = centered_origin(work, (win_w, win_h));
            Some((x, y, rect))
        }
    }

    pub(super) fn center_popup(window: &Window, prefer_active: bool) {
        let Some(hwnd) = hwnd_from_window(window) else {
            return;
        };
        // SAFETY: hwnd is a valid live Win32 window handle owned by this process.
        unsafe {
            if let Some((x, y, rect)) = compute_centered_pos(hwnd, prefer_active)
                && (rect.left != x || rect.top != y)
            {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    /// Strips the native Windows frame, 1px DWM border, and rectangular DWM drop shadow
    /// so only the GPUI-rendered rounded card is visible on the transparent DirectComposition surface.
    pub(super) fn configure_borderless_popup(window: &Window) {
        let Some(hwnd) = hwnd_from_window(window) else {
            return;
        };
        // SAFETY: hwnd is a valid live Win32 window handle owned by this process.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let stripped = style
                & !(WS_CAPTION.0 as isize
                    | WS_THICKFRAME.0 as isize
                    | WS_BORDER.0 as isize
                    | WS_DLGFRAME.0 as isize
                    | WS_SYSMENU.0 as isize
                    | WS_MINIMIZEBOX.0 as isize
                    | WS_MAXIMIZEBOX.0 as isize);
            SetWindowLongPtrW(hwnd, GWL_STYLE, stripped | (WS_POPUP.0 as isize));

            let ncrp: u32 = DWMNCRP_DISABLED.0 as u32;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                (&raw const ncrp).cast(),
                size_of::<u32>() as u32,
            );

            let corner: u32 = DWMWCP_DONOTROUND.0 as u32;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const corner).cast(),
                size_of::<u32>() as u32,
            );

            let border_none: u32 = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&raw const border_none).cast(),
                size_of::<u32>() as u32,
            );

            let margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    pub(super) fn show_and_focus_popup(window: &Window) {
        let Some(hwnd) = hwnd_from_window(window) else {
            return;
        };
        // SAFETY: hwnd is a valid live Win32 window handle owned by this process.
        // Note: we deliberately avoid GPUI's `window.activate_window()` on Windows because
        // GPUI injects a synthetic `SendInput(VK_MENU)` (Alt press/release) which conflicts
        // with physical Alt+M and stalls Explorer Win+<num> shortcuts.
        unsafe {
            let prev = GetForegroundWindow();
            if !prev.0.is_null() && prev != hwnd {
                PREV_FOREGROUND.store(prev.0 as isize, Ordering::Release);
            }
            if let Some((x, y, _)) = compute_centered_pos(hwnd, true) {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_SHOWWINDOW,
                );
            } else {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                );
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    pub(super) fn hide_popup(window: &Window) {
        let Some(hwnd) = hwnd_from_window(window) else {
            return;
        };
        // SAFETY: hwnd is a valid live Win32 window handle owned by this process.
        unsafe {
            let prev = PREV_FOREGROUND.swap(0, Ordering::AcqRel);
            if prev != 0 && GetForegroundWindow() == hwnd {
                let prev_hwnd = HWND(prev as *mut c_void);
                if IsWindow(Some(prev_hwnd)).as_bool() && IsWindowVisible(prev_hwnd).as_bool() {
                    let _ = SetForegroundWindow(prev_hwnd);
                }
            }
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn popup_window_options(cx: &mut App, show: bool, focus: bool) -> WindowOptions {
    let count = cx.global::<DaemonState>().items.len();
    let win_size = overlay_size(count);
    let primary_display = cx.primary_display().map(|d| d.id());
    let bounds = WindowBounds::Windowed(Bounds::centered(primary_display, win_size, cx));

    WindowOptions {
        window_bounds: Some(bounds),
        titlebar: None,
        focus,
        show,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        display_id: primary_display,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: Some(overlay_size(1)),
        app_id: Some("media-overlay".into()),
        ..Default::default()
    }
}

#[cfg(windows)]
fn prewarm_popup_window(cx: &mut App) {
    let opts = popup_window_options(cx, false, false);
    match cx.open_window(opts, |window, cx| {
        win_window::configure_borderless_popup(window);
        win_window::center_popup(window, false);
        cx.new(|cx| MediaOverlayView::new(window, cx))
    }) {
        Ok(handle) => {
            let st = cx.global_mut::<DaemonState>();
            st.popup = Some(handle);
            st.popup_visible = false;
            st.popup_opened_at = None;
        }
        Err(err) => {
            eprintln!("[media-ctl] failed to pre-warm popup window: {err:#}");
        }
    }
}

fn open_popup_window(cx: &mut App) {
    if let Some(handle) = cx.global::<DaemonState>().popup {
        let count = cx.global::<DaemonState>().items.len();
        let saved_idx = cx
            .global::<DaemonState>()
            .saved_target
            .as_ref()
            .and_then(|s| s.find_index(&cx.global::<DaemonState>().items))
            .unwrap_or(0);
        let was_visible = cx.global::<DaemonState>().popup_visible;

        let alive = handle
            .update(cx, |view, window, cx| {
                if !was_visible {
                    view.cursor = saved_idx;
                    view.opened_at = Instant::now();
                    view.ensure_cursor_visible(count);
                    sync_popup_window_size(window, count);
                }
                #[cfg(windows)]
                {
                    win_window::configure_borderless_popup(window);
                    win_window::show_and_focus_popup(window);
                }
                #[cfg(not(windows))]
                {
                    cx.activate(true);
                    window.activate_window();
                }
                window.focus(&view.focus_handle);
                view.window_guard.ensure_taskbar_hidden();
                cx.notify();
            })
            .is_ok();
        if alive {
            let st = cx.global_mut::<DaemonState>();
            st.popup_visible = true;
            if !was_visible {
                st.popup_opened_at = Some(Instant::now());
                spawn_live_progress_ticker(cx);
            }
            return;
        }
        let st = cx.global_mut::<DaemonState>();
        st.popup = None;
        st.popup_visible = false;
    }

    let opts = popup_window_options(cx, true, true);

    match cx.open_window(opts, |window, cx| {
        #[cfg(windows)]
        win_window::configure_borderless_popup(window);
        cx.new(|cx| MediaOverlayView::new(window, cx))
    }) {
        Ok(handle) => {
            let st = cx.global_mut::<DaemonState>();
            st.popup = Some(handle);
            st.popup_visible = true;
            st.popup_opened_at = Some(Instant::now());
            let _ = handle.update(cx, |view, window, cx| {
                #[cfg(windows)]
                win_window::show_and_focus_popup(window);
                #[cfg(not(windows))]
                {
                    cx.activate(true);
                    window.activate_window();
                }
                #[cfg(windows)]
                let _ = cx;
                window.focus(&view.focus_handle);
                view.window_guard.ensure_taskbar_hidden();
            });
            spawn_live_progress_ticker(cx);
        }
        Err(err) => {
            eprintln!("[media-ctl] failed to open popup window: {err:#}");
        }
    }
}

fn spawn_live_progress_ticker(cx: &mut App) {
    let controller = cx.global::<DaemonState>().controller.clone();
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_secs(1))
                .await;

            let is_open = cx
                .update(|cx| cx.global::<DaemonState>().is_popup_visible())
                .unwrap_or(false);
            if !is_open {
                break;
            }

            let ctrl = controller.clone();
            let items = cx
                .background_executor()
                .spawn(async move { ctrl.discover() })
                .await;

            let still_open = cx
                .update(|cx| {
                    let count = items.len();
                    cx.global_mut::<DaemonState>().apply_discovered(items);
                    if cx.global::<DaemonState>().is_popup_visible()
                        && let Some(handle) = cx.global::<DaemonState>().popup
                    {
                        handle
                            .update(cx, |view, window, cx| {
                                sync_popup_window_size(window, count);
                                view.ensure_cursor_visible(count);
                                cx.notify();
                            })
                            .is_ok()
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !still_open {
                break;
            }
        }
    })
    .detach();
}

fn close_popup_window(cx: &mut App) -> bool {
    #[cfg(windows)]
    {
        let st = cx.global_mut::<DaemonState>();
        if !st.quit_on_close {
            if !st.is_popup_visible() {
                return false;
            }
            st.popup_visible = false;
            st.popup_opened_at = None;
            if let Some(handle) = st.popup {
                return handle
                    .update(cx, |_view, window, _cx| {
                        win_window::hide_popup(window);
                    })
                    .is_ok();
            }
            return false;
        }
    }

    let (handle, opened_at) = {
        let st = cx.global_mut::<DaemonState>();
        st.popup_visible = false;
        (st.popup.take(), st.popup_opened_at.take())
    };
    let Some(handle) = handle else {
        return false;
    };
    let remaining = opened_at
        .map(|t| POPUP_MIN_LIFETIME.saturating_sub(t.elapsed()))
        .unwrap_or_default();
    if remaining.is_zero() {
        return handle
            .update(cx, |view, window, _cx| {
                view.window_guard.release();
                window.remove_window();
            })
            .is_ok();
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(remaining).await;
        let _ = cx.update(|cx| {
            let _ = handle.update(cx, |view, window, _cx| {
                view.window_guard.release();
                window.remove_window();
            });
        });
    })
    .detach();
    true
}

fn spawn_async_refresh(cx: &mut App) {
    let controller = cx.global::<DaemonState>().controller.clone();
    cx.spawn(async move |cx| {
        let items = cx
            .background_executor()
            .spawn(async move { controller.discover() })
            .await;

        let _ = cx.update(|cx| {
            let count = items.len();
            cx.global_mut::<DaemonState>().apply_discovered(items);
            if let Some(handle) = cx.global::<DaemonState>().popup {
                let _ = handle.update(cx, |view, window, cx| {
                    sync_popup_window_size(window, count);
                    view.ensure_cursor_visible(count);
                    cx.notify();
                });
            }
        });
    })
    .detach();
}

fn handle_command(cmd: OverlayCommand, cx: &mut App) {
    match cmd {
        OverlayCommand::ToggleOverlay => {
            if !close_popup_window(cx) {
                open_popup_window(cx);
                spawn_async_refresh(cx);
            }
        }
        OverlayCommand::ShowOverlay => {
            open_popup_window(cx);
            spawn_async_refresh(cx);
        }
        OverlayCommand::HideOverlay => {
            let _ = close_popup_window(cx);
        }
        OverlayCommand::Select(id) => {
            cx.global_mut::<DaemonState>().select_by_id(&id);
            let _ = close_popup_window(cx);
        }
        OverlayCommand::RefreshSnapshots(items) => {
            let count = items.len();
            cx.global_mut::<DaemonState>().apply_discovered(items);
            if let Some(handle) = cx.global::<DaemonState>().popup {
                let _ = handle.update(cx, |view, window, cx| {
                    sync_popup_window_size(window, count);
                    view.ensure_cursor_visible(count);
                    cx.notify();
                });
            }
        }
        OverlayCommand::PlayPause => {
            let controller = cx.global::<DaemonState>().controller.clone();
            if let Some(target) = resolve_saved_target(cx) {
                if let Err(err) = controller.toggle_playback(&target) {
                    eprintln!("[media-ctl] play-pause error: {err:#}");
                }
                if cx.global::<DaemonState>().is_popup_visible() {
                    spawn_async_refresh(cx);
                }
            }
        }
        OverlayCommand::NextTrack => {
            let controller = cx.global::<DaemonState>().controller.clone();
            if let Some(target) = resolve_saved_target(cx) {
                if let Err(err) = controller.next_track(&target) {
                    eprintln!("[media-ctl] next error: {err:#}");
                }
                if cx.global::<DaemonState>().is_popup_visible() {
                    spawn_async_refresh(cx);
                }
            }
        }
        OverlayCommand::PrevTrack => {
            let controller = cx.global::<DaemonState>().controller.clone();
            if let Some(target) = resolve_saved_target(cx) {
                if let Err(err) = controller.prev_track(&target) {
                    eprintln!("[media-ctl] previous error: {err:#}");
                }
                if cx.global::<DaemonState>().is_popup_visible() {
                    spawn_async_refresh(cx);
                }
            }
        }
        OverlayCommand::SeekForward => {
            let secs = cx.global::<DaemonState>().config.seek_step_secs;
            let controller = cx.global::<DaemonState>().controller.clone();
            if let Some(target) = resolve_saved_target(cx) {
                if let Err(err) = controller.seek(&target, secs) {
                    eprintln!("[media-ctl] seek forward error: {err:#}");
                }
                if cx.global::<DaemonState>().is_popup_visible() {
                    spawn_async_refresh(cx);
                }
            }
        }
        OverlayCommand::SeekBackward => {
            let secs = cx.global::<DaemonState>().config.seek_step_secs;
            let controller = cx.global::<DaemonState>().controller.clone();
            if let Some(target) = resolve_saved_target(cx) {
                if let Err(err) = controller.seek(&target, -secs) {
                    eprintln!("[media-ctl] seek backward error: {err:#}");
                }
                if cx.global::<DaemonState>().is_popup_visible() {
                    spawn_async_refresh(cx);
                }
            }
        }
        OverlayCommand::ReloadConfig => {
            let (new_cfg, warnings) = config::load_config_with_warnings();
            let new_kb = new_cfg.keybindings.clone();
            let controller = {
                let st = cx.global_mut::<DaemonState>();
                st.config = new_cfg;
                if warnings.is_empty() {
                    st.set_toast("Config reloaded");
                } else {
                    st.set_toast(format!(
                        "Config reloaded ({} warning{})",
                        warnings.len(),
                        if warnings.len() == 1 { "" } else { "s" }
                    ));
                }
                st.controller.clone()
            };
            controller.on_config_reloaded(&new_kb);
            bind_overlay_keys(cx, &new_kb);
            if let Some(handle) = cx.global::<DaemonState>().popup {
                let _ = handle.update(cx, |_view, _window, cx| {
                    cx.notify();
                });
            }
            eprintln!("[media-ctl] config reloaded");
        }
        #[cfg(feature = "volume")]
        OverlayCommand::VolumeUp => {
            let step = cx.global::<DaemonState>().config.volume_step;
            handle_volume(step, cx);
        }
        #[cfg(feature = "volume")]
        OverlayCommand::VolumeDown => {
            let step = cx.global::<DaemonState>().config.volume_step;
            handle_volume(-step, cx);
        }
        OverlayCommand::NextSource => handle_cycle_source(true, cx),
        OverlayCommand::PrevSource => handle_cycle_source(false, cx),
        OverlayCommand::BenchOpen(reply_tx) => {
            let _ = close_popup_window(cx);
            let t0 = Instant::now();
            open_popup_window(cx);
            let elapsed_us = t0.elapsed().as_micros() as u64;
            cx.spawn(async move |cx| {
                cx.background_executor().timer(POPUP_MIN_LIFETIME).await;
                let _ = cx.update(|cx| {
                    let _ = close_popup_window(cx);
                });
                let _ = reply_tx.send(elapsed_us);
            })
            .detach();
        }
    }
}

#[cfg(feature = "volume")]
fn handle_volume(delta: i32, cx: &mut App) {
    let controller = cx.global::<DaemonState>().controller.clone();
    if cx.global::<DaemonState>().saved_target.is_none() {
        let items = controller.discover();
        cx.global_mut::<DaemonState>().apply_discovered(items);
    }

    let first_attempt = {
        let st = cx.global_mut::<DaemonState>();
        st.saved_target
            .as_mut()
            .map(|target| controller.adjust_volume(target, delta))
    };

    if matches!(first_attempt, Some(Err(_))) {
        let items = controller.discover();
        let st = cx.global_mut::<DaemonState>();
        st.apply_discovered(items);
        if let Some(target) = st.saved_target.as_mut()
            && let Err(err) = controller.adjust_volume(target, delta)
        {
            eprintln!("[media-ctl] volume error: {err:#}");
        }
    }

    let updated = {
        let st = cx.global_mut::<DaemonState>();
        if let Some(target) = st.saved_target.as_ref() {
            let vol = target.last_volume;
            let muted = target.muted;
            if let Some(idx) = target.find_index(&st.items) {
                st.items[idx].volume = Some(vol);
                st.items[idx].muted = muted;
            }
            true
        } else {
            false
        }
    };

    if updated && let Some(handle) = cx.global::<DaemonState>().popup {
        let _ = handle.update(cx, |_view, _window, cx| {
            cx.notify();
        });
    }
}

fn handle_cycle_source(forward: bool, cx: &mut App) {
    let controller = cx.global::<DaemonState>().controller.clone();
    let items = controller.discover();
    let (new_idx, selected_item) = {
        let st = cx.global_mut::<DaemonState>();
        st.items = items;
        st.last_refresh = Instant::now();
        let idx = st.cycle_source(forward);
        let item = idx.and_then(|i| st.items.get(i).cloned());
        (idx, item)
    };

    let count = cx.global::<DaemonState>().items.len();
    if let Some(handle) = cx.global::<DaemonState>().popup {
        let _ = handle.update(cx, |view, window, cx| {
            sync_popup_window_size(window, count);
            if let Some(idx) = new_idx {
                view.cursor = idx;
            }
            view.ensure_cursor_visible(count);
            cx.notify();
        });
    } else if let Some(item) = selected_item {
        cx.background_executor()
            .spawn(async move {
                controller.notify_source_selected(&item);
            })
            .detach();
    }
}

fn resolve_saved_target(cx: &mut App) -> Option<SavedTarget> {
    let controller = cx.global::<DaemonState>().controller.clone();
    let st = cx.global_mut::<DaemonState>();
    if st.saved_target.is_none() {
        let items = controller.discover();
        st.apply_discovered(items);
    }
    st.saved_target.clone()
}

fn bind_overlay_keys(cx: &mut App, kb: &ResolvedKeybindings) {
    cx.clear_key_bindings();
    let bindings = vec![
        KeyBinding::new("down", MoveDownAction, Some("MediaOverlay")),
        KeyBinding::new("j", MoveDownAction, Some("MediaOverlay")),
        KeyBinding::new("up", MoveUpAction, Some("MediaOverlay")),
        KeyBinding::new("k", MoveUpAction, Some("MediaOverlay")),
        KeyBinding::new("enter", ConfirmSelectAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.play_pause.gpui_key, PlayPauseAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.next.gpui_key, NextTrackAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.previous.gpui_key, PrevTrackAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.seek_forward.gpui_key, SeekForwardAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.seek_backward.gpui_key, SeekBackwardAction, Some("MediaOverlay")),
        #[cfg(feature = "volume")]
        KeyBinding::new(&kb.volume_up.gpui_key, VolumeUpAction, Some("MediaOverlay")),
        #[cfg(feature = "volume")]
        KeyBinding::new(&kb.volume_down.gpui_key, VolumeDownAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.next_source.gpui_key, NextSourceAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.previous_source.gpui_key, PrevSourceAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.reload_config.gpui_key, ReloadConfigAction, Some("MediaOverlay")),
        KeyBinding::new("escape", HideOverlayAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.toggle_overlay.gpui_key, HideOverlayAction, Some("MediaOverlay")),
    ];
    cx.bind_keys(bindings);
}

/// Runs the pre-warmed GPUI overlay daemon driven by `OverlayCommand` messages over `rx`.
pub fn run_prewarmed_overlay_daemon(
    rx: Receiver<OverlayCommand>,
    config: AppConfig,
    controller: Arc<dyn OverlayController>,
) {
    gpui::Application::new()
        .with_assets(assets::EmbeddedAssets)
        .run(move |cx: &mut App| {
            let kb = config.keybindings.clone();
            cx.set_global(DaemonState::new(config, controller, false));
            bind_overlay_keys(cx, &kb);

            let keeper_opts = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    gpui::point(px(0.0), px(0.0)),
                    size(px(1.0), px(1.0)),
                ))),
                titlebar: None,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some("media-overlay-keeper".into()),
                ..Default::default()
            };
            let _keeper = cx.open_window(keeper_opts, |window, cx| {
                cx.new(|_| KeeperView::new(window))
            });

            #[cfg(windows)]
            prewarm_popup_window(cx);

            eprintln!("[media-ctl] pre-warmed GPUI overlay daemon running");

            cx.spawn(async move |cx| {
                while let Ok(cmd) = rx.recv().await {
                    let _ = cx.update(|cx| {
                        handle_command(cmd, cx);
                    });
                }
            })
            .detach();
        });
}

/// Launches a standalone one-shot GPUI overlay popup that exits when dismissed.
pub fn run_standalone_overlay(config: AppConfig, controller: Arc<dyn OverlayController>) {
    gpui::Application::new()
        .with_assets(assets::EmbeddedAssets)
        .run(move |cx: &mut App| {
            let kb = config.keybindings.clone();
            cx.set_global(DaemonState::new(config, controller, true));
            bind_overlay_keys(cx, &kb);
            open_popup_window(cx);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_height_fits_up_to_three_items_and_caps_above_three() {
        let outer = WINDOW_MARGIN * 2.0;
        let inset = LIST_INSET * 2.0;

        assert_eq!(list_height(0), inset + ROW_HEIGHT);
        assert_eq!(list_height(1), inset + ROW_HEIGHT);
        assert_eq!(list_height(2), inset + 2.0 * ROW_HEIGHT + ROW_GAP);
        assert_eq!(list_height(3), inset + 3.0 * ROW_HEIGHT + 2.0 * ROW_GAP);
        assert_eq!(list_height(4), list_height(3));
        assert_eq!(list_height(10), list_height(3));

        assert_eq!(overlay_width(), CARD_WIDTH + outer);
        assert_eq!(overlay_height(0), outer + CHROME_HEIGHT + list_height(1));
        assert_eq!(
            overlay_height(3),
            outer + CHROME_HEIGHT + inset + 3.0 * ROW_HEIGHT + 2.0 * ROW_GAP
        );
        assert_eq!(overlay_height(4), overlay_height(3));

        let sz = overlay_size(3);
        assert_eq!(sz.width, px(CARD_WIDTH + outer));
        assert_eq!(sz.height, px(overlay_height(3)));
        const {
            assert!(WINDOW_MARGIN > 0.0);
            assert!(LIST_INSET > 0.0);
            assert!(CARD_BORDER >= 2.0);
            assert!(ROW_BORDER >= 1.5);
        }
    }

    #[test]
    fn scroll_offset_keeps_cursor_fully_visible_across_navigation_and_wrap() {
        let pitch = ROW_HEIGHT + ROW_GAP;
        for count in 0..=MAX_VISIBLE_ITEMS {
            for cursor in 0..=count {
                assert_eq!(scroll_offset_for_cursor(cursor, count, 0.0), 0.0);
                assert_eq!(scroll_offset_for_cursor(cursor, count, 99.0), 0.0);
            }
        }

        let mut offset = 0.0;
        offset = scroll_offset_for_cursor(0, 5, offset);
        assert_eq!(offset, 0.0);
        offset = scroll_offset_for_cursor(2, 5, offset);
        assert_eq!(offset, 0.0);
        offset = scroll_offset_for_cursor(3, 5, offset);
        assert_eq!(offset, pitch);
        offset = scroll_offset_for_cursor(4, 5, offset);
        assert_eq!(offset, 2.0 * pitch);
        offset = scroll_offset_for_cursor(0, 5, offset);
        assert_eq!(offset, 0.0);
        offset = scroll_offset_for_cursor(4, 5, offset);
        assert_eq!(offset, 2.0 * pitch);
        offset = scroll_offset_for_cursor(2, 5, offset);
        assert_eq!(offset, 2.0 * pitch);
        offset = scroll_offset_for_cursor(1, 5, offset);
        assert_eq!(offset, pitch);
        offset = scroll_offset_for_cursor(0, 5, offset);
        assert_eq!(offset, 0.0);
    }

    #[test]
    fn status_icon_maps_each_playback_state() {
        assert_eq!(status_icon_path(PlaybackStatus::Playing), assets::ICON_PLAY);
        assert_eq!(status_icon_path(PlaybackStatus::Paused), assets::ICON_PAUSE);
        assert_eq!(status_icon_path(PlaybackStatus::Stopped), assets::ICON_STOP);
        assert_eq!(status_icon_path(PlaybackStatus::Unknown), assets::ICON_STOP);
    }

    #[test]
    fn device_pixel_snapping_aligns_bounds_and_border_across_scales() {
        let raw = Bounds::new(point(px(10.3), px(10.7)), size(px(489.4), px(315.6)));
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let snapped = snap_bounds_to_device_pixels(raw, scale);
            assert!(f32::from(snapped.origin.x) >= f32::from(raw.origin.x) - 1e-4);
            assert!(f32::from(snapped.origin.y) >= f32::from(raw.origin.y) - 1e-4);
            assert!(f32::from(snapped.right()) <= f32::from(raw.right()) + 1e-4);
            assert!(f32::from(snapped.bottom()) <= f32::from(raw.bottom()) + 1e-4);

            for edge in [
                f32::from(snapped.origin.x),
                f32::from(snapped.origin.y),
                f32::from(snapped.right()),
                f32::from(snapped.bottom()),
            ] {
                let dp = edge * scale;
                assert!((dp - dp.round()).abs() < 1e-4);
            }

            for border in [ROW_BORDER, CARD_BORDER] {
                let snapped_w = snap_border_width(border, scale);
                let dp_w = snapped_w * scale;
                assert!(dp_w >= 1.0 - 1e-4);
                assert!((dp_w - dp_w.round()).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn plan_popup_size_action_exits_fullscreen_and_maximized_before_resizing() {
        let fullscreen_size = size(px(1536.0), px(864.0));
        let expected = overlay_size(3);

        assert_eq!(
            plan_popup_size_action(true, false, fullscreen_size, 3),
            PopupSizeAction::ExitFullscreen
        );
        assert_eq!(
            plan_popup_size_action(true, true, fullscreen_size, 3),
            PopupSizeAction::ExitFullscreen
        );

        #[cfg(target_os = "linux")]
        assert_eq!(
            plan_popup_size_action(false, true, fullscreen_size, 3),
            PopupSizeAction::Unmaximize
        );

        assert_eq!(
            plan_popup_size_action(false, false, fullscreen_size, 3),
            PopupSizeAction::Resize(expected)
        );
        assert_eq!(
            plan_popup_size_action(false, false, expected, 3),
            PopupSizeAction::None
        );
    }

    #[test]
    fn should_defer_maximized_frame_suppresses_only_during_grace_period() {
        assert!(!should_defer_maximized_frame(false, false, Duration::ZERO));
        assert!(should_defer_maximized_frame(false, true, Duration::ZERO));
        assert!(should_defer_maximized_frame(
            true,
            false,
            Duration::from_millis(50)
        ));
        assert!(!should_defer_maximized_frame(
            false,
            true,
            UNMAXIMIZE_GRACE_PERIOD
        ));
        assert!(!should_defer_maximized_frame(
            true,
            true,
            UNMAXIMIZE_GRACE_PERIOD + Duration::from_millis(10)
        ));
    }

    #[test]
    fn card_height_and_min_size_stay_consistent_across_item_counts() {
        let min_sz = overlay_size(1);
        for count in 0..=6 {
            let sz = overlay_size(count);
            assert_eq!(
                overlay_height(count),
                card_height(count) + WINDOW_MARGIN * 2.0
            );
            assert_eq!(sz.width, min_sz.width);
            assert!(sz.height >= min_sz.height);
        }
    }

    #[test]
    fn centered_origin_centers_across_primary_offset_and_small_monitors() {
        // Primary 1920x1080 with 40px taskbar
        assert_eq!(centered_origin((0, 0, 1920, 1040), (510, 340)), (705, 350));
        // Secondary monitor to the left (negative coordinates)
        assert_eq!(
            centered_origin((-1920, 0, 0, 1040), (510, 340)),
            (-1215, 350)
        );
        // Secondary monitor to the right and vertically offset
        assert_eq!(
            centered_origin((1920, 200, 4480, 1600), (510, 340)),
            (2945, 730)
        );
        // Window larger than monitor work area clamps to top-left of work area
        assert_eq!(centered_origin((100, 50, 400, 300), (510, 340)), (100, 50));
    }
}
