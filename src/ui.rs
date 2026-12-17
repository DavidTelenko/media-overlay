use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, BorderStyle, Bounds, Context, Corners, Edges, FocusHandle, Focusable, Global,
    InteractiveElement, IntoElement, KeyBinding, ObjectFit, ParentElement, Render, ScrollHandle,
    SharedString, StatefulInteractiveElement, Styled, StyledImage, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle, WindowKind,
    WindowOptions, actions, canvas, div, img, point, px, quad, rgba, size, svg,
};

use crate::assets;
use crate::config::{self, AppConfig, ResolvedKeybindings};
use crate::ipc::DaemonCommand;
use crate::media::{self, MediaInput, PlaybackStatus, SavedSource};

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
// Card padding + card border + flex gaps between header/list/footer + header + footer.
const CHROME_HEIGHT: f32 =
    CARD_PADDING * 2.0 + CARD_BORDER * 2.0 + CARD_GAP * 2.0 + HEADER_HEIGHT + FOOTER_HEIGHT;
// Guard against GPUI 0.2.2's WaylandWindow::drop race where destroying a window before
// the compositor's initial wp_fractional_scale_v1 event arrives panics in blade-graphics.
const POPUP_MIN_LIFETIME: Duration = Duration::from_millis(250);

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
        VolumeUpAction,
        VolumeDownAction,
        NextSourceAction,
        PrevSourceAction,
        ReloadConfigAction,
    ]
);

/// Minimal invisible 1x1 keeper window that keeps GPUI's Wayland + Vulkan context pre-warmed.
struct KeeperView;

impl Render for KeeperView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(rgba(0x00000000))
    }
}

pub struct DaemonState {
    pub config: AppConfig,
    pub shortcuts_reload_tx: Sender<ResolvedKeybindings>,
    pub items: Vec<MediaInput>,
    pub saved_source: Option<SavedSource>,
    pub popup: Option<WindowHandle<MediaOverlayView>>,
    pub popup_opened_at: Option<Instant>,
    pub last_refresh: Instant,
    pub toast: Option<(String, Instant)>,
}

impl Global for DaemonState {}

impl DaemonState {
    fn new(config: AppConfig, shortcuts_reload_tx: Sender<ResolvedKeybindings>) -> Self {
        let items = media::discover_media();
        let saved_source = items.first().map(SavedSource::from);
        Self {
            config,
            shortcuts_reload_tx,
            items,
            saved_source,
            popup: None,
            popup_opened_at: None,
            last_refresh: Instant::now(),
            toast: None,
        }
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

    fn apply_discovered(&mut self, items: Vec<MediaInput>) {
        self.items = items;
        self.last_refresh = Instant::now();

        if let Some(saved) = &mut self.saved_source {
            if let Some(idx) = saved.find_index(&self.items) {
                let live = &self.items[idx];
                saved.id = live.id.clone();
                if live.sink_input_id.is_some() {
                    saved.sink_input_id = live.sink_input_id;
                }
                if live.mpris_bus.is_some() {
                    saved.mpris_bus = live.mpris_bus.clone();
                }
                saved.last_volume = live.volume;
                saved.muted = live.muted;
                saved.app_name = live.app_name.clone();
            }
        } else {
            self.saved_source = self.items.first().map(SavedSource::from);
        }
    }

    fn select_by_id(&mut self, id: &str) {
        if let Some(item) = self.items.iter().find(|i| i.id == id).cloned() {
            eprintln!(
                "[media-overlay] saved target source: {} (mpris={:?}, sink={:?})",
                item.app_name, item.mpris_bus, item.sink_input_id
            );
            self.saved_source = Some(SavedSource::from(&item));
        }
    }

    fn cycle_source(&mut self, forward: bool) -> Option<usize> {
        let next_idx = cycle_source_index(&self.items, self.saved_source.as_ref(), forward)?;
        let id = self.items[next_idx].id.clone();
        self.select_by_id(&id);
        Some(next_idx)
    }
}

fn cycle_source_index(
    items: &[MediaInput],
    saved_source: Option<&SavedSource>,
    forward: bool,
) -> Option<usize> {
    let len = items.len();
    if len == 0 {
        return None;
    }
    let next_idx = match saved_source.and_then(|s| s.find_index(items)) {
        Some(idx) if forward => (idx + 1) % len,
        Some(idx) => (idx + len - 1) % len,
        None if forward => 0,
        None => len - 1,
    };
    Some(next_idx)
}

pub struct MediaOverlayView {
    focus_handle: FocusHandle,
    scroll_handle: ScrollHandle,
    cursor: usize,
}

impl MediaOverlayView {
    fn new(cx: &mut Context<Self>) -> Self {
        let state = cx.global::<DaemonState>();
        let cursor = state
            .saved_source
            .as_ref()
            .and_then(|s| s.find_index(&state.items))
            .unwrap_or(0);
        let scroll_handle = ScrollHandle::new();
        let offset = scroll_offset_for_cursor(cursor, state.items.len(), 0.0);
        if offset > 0.0 {
            scroll_handle.set_offset(point(px(0.0), px(-offset)));
        }
        Self {
            focus_handle: cx.focus_handle(),
            scroll_handle,
            cursor,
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
    // Snap inward so the quad never protrudes past its layout box or parent ContentMask.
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

// Paint a rounded background/border as a single device-pixel-snapped quad instead of GPUI's
// 4-strip ContentMask border pass, which clips thin left/right borders on Wayland and blurs
// under fractional scaling.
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

impl Render for MediaOverlayView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = cx.global::<DaemonState>();
        let theme = state.config.theme;
        let kb = state.config.keybindings.clone();
        let items = state.items.clone();
        let saved_source = state.saved_source.clone();

        if !items.is_empty() && self.cursor >= items.len() {
            self.cursor = items.len() - 1;
        }
        let cursor = self.cursor;

        let active_badge = saved_source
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
            let saved_idx = saved_source.as_ref().and_then(|s| s.find_index(&items));
            for (idx, item) in items.iter().enumerate() {
                let is_saved = saved_idx == Some(idx);
                let is_focused = idx == cursor;
                let item_id = item.id.clone();

                let status_color = match item.status {
                    PlaybackStatus::Playing => rgba(theme.playing),
                    PlaybackStatus::Paused => rgba(theme.paused),
                    _ => rgba(theme.text_muted),
                };

                let subtitle = if item.artist.is_empty() {
                    item.app_name.clone()
                } else {
                    format!("{} · {}", item.app_name, item.artist)
                };

                let (time_label, progress_ratio) = match (item.position_us, item.length_us) {
                    (Some(pos), Some(len)) if len > 0 => {
                        let ratio = (pos.max(0) as f32 / len as f32).clamp(0.0, 1.0);
                        (
                            format!(
                                "{} / {}",
                                media::format_time_us(pos),
                                media::format_time_us(len)
                            ),
                            Some(ratio),
                        )
                    }
                    (Some(pos), None) if pos > 0 => (media::format_time_us(pos), None),
                    _ if item.muted => ("Muted".to_string(), None),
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
                    .on_click(cx.listener(move |_view, _ev, window, cx| {
                        cx.global_mut::<DaemonState>().select_by_id(&item_id);
                        cx.global_mut::<DaemonState>().popup = None;
                        window.remove_window();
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
                                            .child(SharedString::from(item.title.clone())),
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
            .size_full()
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
                            .on_click(cx.listener(|_, _, window, cx| {
                                cx.global_mut::<DaemonState>().popup = None;
                                window.remove_window();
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

        div()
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
                cx.global_mut::<DaemonState>().popup = None;
                window.remove_window();
            }))
            .on_action(cx.listener(|_, _: &PlayPauseAction, _, cx| {
                handle_command(DaemonCommand::PlayPause, cx);
            }))
            .on_action(cx.listener(|_, _: &NextTrackAction, _, cx| {
                handle_command(DaemonCommand::NextTrack, cx);
            }))
            .on_action(cx.listener(|_, _: &PrevTrackAction, _, cx| {
                handle_command(DaemonCommand::PrevTrack, cx);
            }))
            .on_action(cx.listener(|_, _: &SeekForwardAction, _, cx| {
                handle_command(DaemonCommand::SeekForward, cx);
            }))
            .on_action(cx.listener(|_, _: &SeekBackwardAction, _, cx| {
                handle_command(DaemonCommand::SeekBackward, cx);
            }))
            .on_action(cx.listener(|_, _: &VolumeUpAction, _, cx| {
                handle_command(DaemonCommand::VolumeUp, cx);
            }))
            .on_action(cx.listener(|_, _: &VolumeDownAction, _, cx| {
                handle_command(DaemonCommand::VolumeDown, cx);
            }))
            .on_action(cx.listener(|_, _: &NextSourceAction, _, cx| {
                handle_command(DaemonCommand::NextSource, cx);
            }))
            .on_action(cx.listener(|_, _: &PrevSourceAction, _, cx| {
                handle_command(DaemonCommand::PrevSource, cx);
            }))
            .on_action(cx.listener(|_, _: &ReloadConfigAction, _, cx| {
                handle_command(DaemonCommand::ReloadConfig, cx);
            }))
            .on_action(cx.listener(|_, _: &HideOverlayAction, window, cx| {
                cx.global_mut::<DaemonState>().popup = None;
                window.remove_window();
            }))
            .size_full()
            .p(px(WINDOW_MARGIN))
            .bg(rgba(0x0000_0000))
            .child(card)
    }
}

fn list_height(item_count: usize) -> f32 {
    let visible = item_count.clamp(1, MAX_VISIBLE_ITEMS);
    LIST_INSET * 2.0 + visible as f32 * ROW_HEIGHT + visible.saturating_sub(1) as f32 * ROW_GAP
}

fn overlay_width() -> f32 {
    CARD_WIDTH + WINDOW_MARGIN * 2.0
}

fn overlay_height(item_count: usize) -> f32 {
    WINDOW_MARGIN * 2.0 + CHROME_HEIGHT + list_height(item_count)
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
    // Include LIST_INSET above and below the focused row so its border never touches
    // the scroll container's top or bottom clip edge.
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

fn sync_popup_window_size(window: &mut Window, item_count: usize) {
    let target = overlay_size(item_count);
    if window.viewport_size() != target {
        window.resize(target);
    }
}

fn open_popup_window(cx: &mut App) {
    if let Some(handle) = cx.global::<DaemonState>().popup {
        let alive = handle
            .update(cx, |view, window, cx| {
                window.focus(&view.focus_handle);
                cx.notify();
            })
            .is_ok();
        if alive {
            return;
        }
        cx.global_mut::<DaemonState>().popup = None;
    }

    let count = cx.global::<DaemonState>().items.len();
    let win_size = overlay_size(count);
    let primary_display = cx.primary_display().map(|d| d.id());
    let bounds = WindowBounds::Windowed(Bounds::centered(primary_display, win_size, cx));

    let opts = WindowOptions {
        window_bounds: Some(bounds),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        display_id: primary_display,
        window_background: WindowBackgroundAppearance::Transparent,
        window_decorations: Some(WindowDecorations::Client),
        window_min_size: None,
        app_id: Some("media-overlay".into()),
        ..Default::default()
    };

    match cx.open_window(opts, |_window, cx| cx.new(MediaOverlayView::new)) {
        Ok(handle) => {
            let st = cx.global_mut::<DaemonState>();
            st.popup = Some(handle);
            st.popup_opened_at = Some(Instant::now());
            let _ = handle.update(cx, |view, window, _cx| {
                window.focus(&view.focus_handle);
            });
            spawn_live_progress_ticker(cx);
        }
        Err(err) => {
            eprintln!("[media-overlay] failed to open popup window: {err:#}");
        }
    }
}

fn spawn_live_progress_ticker(cx: &mut App) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_secs(1))
                .await;

            let is_open = cx
                .update(|cx| cx.global::<DaemonState>().popup.is_some())
                .unwrap_or(false);
            if !is_open {
                break;
            }

            let items = cx
                .background_executor()
                .spawn(async move { media::discover_media() })
                .await;

            let still_open = cx
                .update(|cx| {
                    let count = items.len();
                    cx.global_mut::<DaemonState>().apply_discovered(items);
                    if let Some(handle) = cx.global::<DaemonState>().popup {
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
    let (handle, opened_at) = {
        let st = cx.global_mut::<DaemonState>();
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
            .update(cx, |_view, window, _cx| {
                window.remove_window();
            })
            .is_ok();
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(remaining).await;
        let _ = cx.update(|cx| {
            let _ = handle.update(cx, |_view, window, _cx| {
                window.remove_window();
            });
        });
    })
    .detach();
    true
}

fn spawn_async_refresh(cx: &mut App) {
    cx.spawn(async move |cx| {
        let items = cx
            .background_executor()
            .spawn(async move { media::discover_media() })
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

fn handle_command(cmd: DaemonCommand, cx: &mut App) {
    match cmd {
        DaemonCommand::ToggleOverlay => {
            if !close_popup_window(cx) {
                open_popup_window(cx);
                spawn_async_refresh(cx);
            }
        }
        DaemonCommand::ShowOverlay => {
            open_popup_window(cx);
            spawn_async_refresh(cx);
        }
        DaemonCommand::HideOverlay => {
            let _ = close_popup_window(cx);
        }
        DaemonCommand::Select(id) => {
            cx.global_mut::<DaemonState>().select_by_id(&id);
            let _ = close_popup_window(cx);
        }
        DaemonCommand::PlayPause => {
            if let Some(source) = resolve_saved_source(cx) {
                if let Err(err) = media::toggle_playback_source(&source) {
                    eprintln!("[media-overlay] play-pause error: {err:#}");
                }
                if cx.global::<DaemonState>().popup.is_some() {
                    spawn_async_refresh(cx);
                }
            }
        }
        DaemonCommand::NextTrack => {
            if let Some(source) = resolve_saved_source(cx) {
                if let Err(err) = media::next_track_source(&source) {
                    eprintln!("[media-overlay] next error: {err:#}");
                }
                if cx.global::<DaemonState>().popup.is_some() {
                    spawn_async_refresh(cx);
                }
            }
        }
        DaemonCommand::PrevTrack => {
            if let Some(source) = resolve_saved_source(cx) {
                if let Err(err) = media::prev_track_source(&source) {
                    eprintln!("[media-overlay] previous error: {err:#}");
                }
                if cx.global::<DaemonState>().popup.is_some() {
                    spawn_async_refresh(cx);
                }
            }
        }
        DaemonCommand::SeekForward => {
            let secs = cx.global::<DaemonState>().config.seek_step_secs;
            if let Some(source) = resolve_saved_source(cx) {
                if let Err(err) = media::seek_source(&source, secs) {
                    eprintln!("[media-overlay] seek forward error: {err:#}");
                }
                if cx.global::<DaemonState>().popup.is_some() {
                    spawn_async_refresh(cx);
                }
            }
        }
        DaemonCommand::SeekBackward => {
            let secs = cx.global::<DaemonState>().config.seek_step_secs;
            if let Some(source) = resolve_saved_source(cx) {
                if let Err(err) = media::seek_source(&source, -secs) {
                    eprintln!("[media-overlay] seek backward error: {err:#}");
                }
                if cx.global::<DaemonState>().popup.is_some() {
                    spawn_async_refresh(cx);
                }
            }
        }
        DaemonCommand::ReloadConfig => {
            let (new_cfg, warnings) = config::load_config_with_warnings();
            let new_kb = new_cfg.keybindings.clone();
            {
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
                let _ = st.shortcuts_reload_tx.try_send(new_kb.clone());
            }
            bind_overlay_keys(cx, &new_kb);
            if let Some(handle) = cx.global::<DaemonState>().popup {
                let _ = handle.update(cx, |_view, _window, cx| {
                    cx.notify();
                });
            }
            eprintln!("[media-overlay] config reloaded");
        }
        DaemonCommand::VolumeUp => {
            let step = cx.global::<DaemonState>().config.volume_step;
            handle_volume(step, cx);
        }
        DaemonCommand::VolumeDown => {
            let step = cx.global::<DaemonState>().config.volume_step;
            handle_volume(-step, cx);
        }
        DaemonCommand::NextSource => handle_cycle_source(true, cx),
        DaemonCommand::PrevSource => handle_cycle_source(false, cx),
        DaemonCommand::BenchOpen(reply_tx) => {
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

fn handle_volume(delta: i32, cx: &mut App) {
    if cx.global::<DaemonState>().saved_source.is_none() {
        let items = media::discover_media();
        cx.global_mut::<DaemonState>().apply_discovered(items);
    }

    let first_attempt = {
        let st = cx.global_mut::<DaemonState>();
        st.saved_source
            .as_mut()
            .map(|source| media::adjust_volume_source(source, delta))
    };

    if matches!(first_attempt, Some(Err(_))) {
        let items = media::discover_media();
        let st = cx.global_mut::<DaemonState>();
        st.apply_discovered(items);
        if let Some(source) = st.saved_source.as_mut()
            && let Err(err) = media::adjust_volume_source(source, delta)
        {
            eprintln!("[media-overlay] volume error: {err:#}");
        }
    }

    let updated = {
        let st = cx.global_mut::<DaemonState>();
        if let Some(source) = st.saved_source.as_ref() {
            let vol = source.last_volume;
            let muted = source.muted;
            if let Some(idx) = source.find_index(&st.items) {
                st.items[idx].volume = vol;
                st.items[idx].muted = muted;
            }
            true
        } else {
            false
        }
    };

    if updated
        && let Some(handle) = cx.global::<DaemonState>().popup {
            let _ = handle.update(cx, |_view, _window, cx| {
                cx.notify();
            });
        }
}

fn handle_cycle_source(forward: bool, cx: &mut App) {
    let items = media::discover_media();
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
                media::notify_source_selected(&item);
            })
            .detach();
    }
}

fn resolve_saved_source(cx: &mut App) -> Option<SavedSource> {
    let st = cx.global_mut::<DaemonState>();
    if st.saved_source.is_none() {
        let items = media::discover_media();
        st.apply_discovered(items);
    }
    st.saved_source.clone()
}

fn bind_overlay_keys(cx: &mut App, kb: &ResolvedKeybindings) {
    cx.clear_key_bindings();
    cx.bind_keys([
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
        KeyBinding::new(&kb.volume_up.gpui_key, VolumeUpAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.volume_down.gpui_key, VolumeDownAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.next_source.gpui_key, NextSourceAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.previous_source.gpui_key, PrevSourceAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.reload_config.gpui_key, ReloadConfigAction, Some("MediaOverlay")),
        KeyBinding::new("escape", HideOverlayAction, Some("MediaOverlay")),
        KeyBinding::new(&kb.toggle_overlay.gpui_key, HideOverlayAction, Some("MediaOverlay")),
    ]);
}

pub fn run_prewarmed_gpui_daemon(
    rx: Receiver<DaemonCommand>,
    config: AppConfig,
    shortcuts_reload_tx: Sender<ResolvedKeybindings>,
) {
    gpui::Application::new()
        .with_assets(assets::EmbeddedAssets)
        .run(move |cx: &mut App| {
        let kb = config.keybindings.clone();
        cx.set_global(DaemonState::new(config, shortcuts_reload_tx));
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
            is_minimizable: true,
            window_background: WindowBackgroundAppearance::Transparent,
            window_decorations: Some(WindowDecorations::Client),
            app_id: Some("media-overlay-keeper".into()),
            ..Default::default()
        };
        let _keeper = cx.open_window(keeper_opts, |_window, cx| cx.new(|_| KeeperView));

        eprintln!("[media-overlay] pre-warmed GPUI daemon running");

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

#[cfg(test)]
mod tests {
    use super::*;

    fn mock_input(id: &str, app_key: &str, bus: &str) -> MediaInput {
        MediaInput {
            id: id.into(),
            app_key: app_key.into(),
            app_name: app_key.into(),
            title: id.into(),
            artist: String::new(),
            status: PlaybackStatus::Playing,
            volume: 100,
            muted: false,
            sink_input_id: None,
            mpris_bus: Some(bus.into()),
            position_us: None,
            length_us: None,
            icon_path: None,
            icon_glyph: "♪".into(),
        }
    }

    #[test]
    fn cycle_source_index_handles_empty_and_single() {
        assert_eq!(cycle_source_index(&[], None, true), None);
        assert_eq!(cycle_source_index(&[], None, false), None);

        let one = vec![mock_input("mpris:a", "spotify", "org.mpris.MediaPlayer2.spotify")];
        let saved = SavedSource::from(&one[0]);
        assert_eq!(cycle_source_index(&one, Some(&saved), true), Some(0));
        assert_eq!(cycle_source_index(&one, Some(&saved), false), Some(0));
    }

    #[test]
    fn cycle_source_index_wraps_forward_and_backward() {
        let items = vec![
            mock_input("mpris:a", "spotify", "org.mpris.MediaPlayer2.spotify"),
            mock_input("mpris:b", "browser", "org.mpris.MediaPlayer2.chromium"),
            mock_input("mpris:c", "mpv", "org.mpris.MediaPlayer2.mpv"),
        ];

        // No saved source: forward picks first, backward picks last.
        assert_eq!(cycle_source_index(&items, None, true), Some(0));
        assert_eq!(cycle_source_index(&items, None, false), Some(2));

        // Forward cycling wraps around 0 -> 1 -> 2 -> 0.
        let s0 = SavedSource::from(&items[0]);
        let s1 = SavedSource::from(&items[1]);
        let s2 = SavedSource::from(&items[2]);
        assert_eq!(cycle_source_index(&items, Some(&s0), true), Some(1));
        assert_eq!(cycle_source_index(&items, Some(&s1), true), Some(2));
        assert_eq!(cycle_source_index(&items, Some(&s2), true), Some(0));

        // Backward cycling wraps around 0 -> 2 -> 1 -> 0.
        assert_eq!(cycle_source_index(&items, Some(&s0), false), Some(2));
        assert_eq!(cycle_source_index(&items, Some(&s2), false), Some(1));
        assert_eq!(cycle_source_index(&items, Some(&s1), false), Some(0));

        // Stale saved source (no longer in items): forward -> 0, backward -> last.
        let stale = SavedSource::from(&mock_input(
            "mpris:gone",
            "vlc",
            "org.mpris.MediaPlayer2.vlc",
        ));
        assert_eq!(cycle_source_index(&items, Some(&stale), true), Some(0));
        assert_eq!(cycle_source_index(&items, Some(&stale), false), Some(2));
    }

    #[test]
    fn cycle_source_index_iterates_all_entries_beyond_visible_limit_and_shared_app_keys() {
        // 5 items (> MAX_VISIBLE_ITEMS = 3), with two distinct entries sharing app_key = "browser".
        let items = vec![
            mock_input(
                "mpris:org.mpris.MediaPlayer2.plasma-browser-integration",
                "browser",
                "org.mpris.MediaPlayer2.plasma-browser-integration",
            ),
            mock_input(
                "mpris:org.mpris.MediaPlayer2.kdeconnect",
                "kdeconnect",
                "org.mpris.MediaPlayer2.kdeconnect",
            ),
            mock_input(
                "mpris:org.mpris.MediaPlayer2.spotify",
                "spotify",
                "org.mpris.MediaPlayer2.spotify",
            ),
            mock_input(
                "mpris:org.mpris.MediaPlayer2.chromium.instance279484",
                "browser",
                "org.mpris.MediaPlayer2.chromium.instance279484",
            ),
            mock_input(
                "mpris:org.mpris.MediaPlayer2.TelegramDesktop",
                "telegramdesktop",
                "org.mpris.MediaPlayer2.TelegramDesktop",
            ),
        ];
        assert!(items.len() > MAX_VISIBLE_ITEMS);

        // Forward cycling visits every single entry and wraps back to 0.
        let mut saved = Some(SavedSource::from(&items[0]));
        let mut forward_visited = Vec::new();
        for _ in 0..items.len() {
            let idx = cycle_source_index(&items, saved.as_ref(), true).unwrap();
            forward_visited.push(idx);
            saved = Some(SavedSource::from(&items[idx]));
        }
        assert_eq!(forward_visited, vec![1, 2, 3, 4, 0]);

        // Backward cycling visits every single entry in reverse and wraps back to 0.
        let mut backward_visited = Vec::new();
        for _ in 0..items.len() {
            let idx = cycle_source_index(&items, saved.as_ref(), false).unwrap();
            backward_visited.push(idx);
            saved = Some(SavedSource::from(&items[idx]));
        }
        assert_eq!(backward_visited, vec![4, 3, 2, 1, 0]);
    }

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
            overlay_height(1),
            outer + CHROME_HEIGHT + inset + ROW_HEIGHT
        );
        assert_eq!(
            overlay_height(2),
            outer + CHROME_HEIGHT + inset + 2.0 * ROW_HEIGHT + ROW_GAP
        );
        assert_eq!(
            overlay_height(3),
            outer + CHROME_HEIGHT + inset + 3.0 * ROW_HEIGHT + 2.0 * ROW_GAP
        );
        assert_eq!(overlay_height(4), overlay_height(3));
        assert_eq!(overlay_height(8), overlay_height(3));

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

        // Three or fewer items never scroll.
        for count in 0..=MAX_VISIBLE_ITEMS {
            for cursor in 0..=count {
                assert_eq!(scroll_offset_for_cursor(cursor, count, 0.0), 0.0);
                assert_eq!(scroll_offset_for_cursor(cursor, count, 99.0), 0.0);
            }
        }

        // Five items: stepping down 0 -> 1 -> 2 -> 3 -> 4 -> 0 (wrap).
        let mut offset = 0.0;
        offset = scroll_offset_for_cursor(0, 5, offset);
        assert_eq!(offset, 0.0);
        offset = scroll_offset_for_cursor(1, 5, offset);
        assert_eq!(offset, 0.0);
        offset = scroll_offset_for_cursor(2, 5, offset);
        assert_eq!(offset, 0.0);
        // Item 3 scrolls viewport down by one row pitch so items 1..=3 are fully visible.
        offset = scroll_offset_for_cursor(3, 5, offset);
        assert_eq!(offset, pitch);
        // Item 4 scrolls viewport down by two row pitches so items 2..=4 are fully visible.
        offset = scroll_offset_for_cursor(4, 5, offset);
        assert_eq!(offset, 2.0 * pitch);
        // Wrapping back to 0 returns to the top.
        offset = scroll_offset_for_cursor(0, 5, offset);
        assert_eq!(offset, 0.0);
        // Wrapping up from 0 to 4 jumps to show the bottom 3 items.
        offset = scroll_offset_for_cursor(4, 5, offset);
        assert_eq!(offset, 2.0 * pitch);
        // Stepping up while still inside viewport (4 -> 3 -> 2) does not jump unnecessarily.
        offset = scroll_offset_for_cursor(3, 5, offset);
        assert_eq!(offset, 2.0 * pitch);
        offset = scroll_offset_for_cursor(2, 5, offset);
        assert_eq!(offset, 2.0 * pitch);
        // Stepping up past top of viewport (2 -> 1 -> 0) scrolls up one row at a time.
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
            // Snapped bounds must stay strictly inside raw bounds (never protrude past ContentMask).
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
                assert!(
                    (dp - dp.round()).abs() < 1e-4,
                    "edge {edge} at scale {scale} not aligned to device pixel ({dp})"
                );
            }

            for border in [ROW_BORDER, CARD_BORDER] {
                let snapped_w = snap_border_width(border, scale);
                let dp_w = snapped_w * scale;
                assert!(dp_w >= 1.0 - 1e-4);
                assert!(
                    (dp_w - dp_w.round()).abs() < 1e-4,
                    "border {border} at scale {scale} not aligned to device pixel ({dp_w})"
                );
            }
        }
    }
}
