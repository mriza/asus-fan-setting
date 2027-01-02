//! Battery charge limit status, slider, and explicit Apply flow.

use std::rc::Rc;

use gpui::{
    bounds, canvas, div, point, prelude::*, px, quad, rgb, size, BorderStyle, Context, Corners,
    Edges, MouseButton, MouseDownEvent, MouseMoveEvent,
};
use serde::Deserialize;

use super::SettingsView;
use crate::app::{format_command_error, run_privileged_cmd, run_privileged_cmd_with_stdin};
use crate::backend::{await_blocking_task, spawn_blocking_task};
use crate::theme::ThemePalette;
use crate::widgets::button_primary;

const MIN_CHARGE_LIMIT: u8 = 40;
const MAX_CHARGE_LIMIT: u8 = 100;
const SLIDER_THUMB_RADIUS: f32 = 7.0;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(super) struct BatteryLimitResponse {
    pub ok: bool,
    pub supported_batteries: usize,
    pub current_threshold: Option<u8>,
    pub saved_threshold: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum BatteryLimitUiState {
    Loading,
    ReadOnly,
    Unsupported,
    Available(BatteryLimitResponse),
    Error(String),
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SliderTrackRect {
    pub origin_x: f32,
    pub width: f32,
}

pub(super) fn parse_battery_limit_response(raw: &str) -> Result<BatteryLimitResponse, String> {
    let response = serde_json::from_str::<BatteryLimitResponse>(raw)
        .map_err(|err| format!("Invalid battery limit response: {err}"))?;
    if !response.ok {
        return Err("Battery limit command reported failure".into());
    }
    Ok(response)
}

pub(super) fn initial_slider_threshold(response: &BatteryLimitResponse) -> u8 {
    response
        .saved_threshold
        .or(response.current_threshold)
        .unwrap_or(MAX_CHARGE_LIMIT)
        .clamp(MIN_CHARGE_LIMIT, MAX_CHARGE_LIMIT)
}

fn slider_value_label(value: u8) -> String {
    if value == MAX_CHARGE_LIMIT {
        "100% · Off".into()
    } else {
        format!("{value}%")
    }
}

pub(super) fn slider_threshold_from_position(x: f32, width: f32) -> u8 {
    if !x.is_finite() || !width.is_finite() || width <= 0.0 {
        return MIN_CHARGE_LIMIT;
    }
    let ratio = x.clamp(0.0, width) / width;
    let span = (MAX_CHARGE_LIMIT - MIN_CHARGE_LIMIT) as f32;
    (MIN_CHARGE_LIMIT as f32 + (ratio * span).round()) as u8
}

fn apply_button_label(applying: bool) -> &'static str {
    if applying {
        "Applying…"
    } else {
        "Apply"
    }
}

fn battery_limit_feedback_line(
    applying: bool,
    feedback: &Option<(bool, String)>,
) -> Option<(bool, String)> {
    if applying {
        Some((false, "Applying battery charge limit…".into()))
    } else {
        feedback.clone()
    }
}

fn format_battery_status_error(raw: &str) -> String {
    format_command_error("Could not read battery charge-limit status", raw)
}

fn battery_apply_confirmed(response: &BatteryLimitResponse, threshold: u8) -> bool {
    response.supported_batteries > 0
        && response.current_threshold == Some(threshold)
        && response.saved_threshold == Some(threshold)
}

fn battery_count_label(count: usize) -> String {
    if count == 1 {
        "1 compatible battery".into()
    } else {
        format!("{count} compatible batteries")
    }
}

impl SettingsView {
    pub(super) fn load_battery_limit_status(&mut self, cx: &mut Context<Self>) {
        if !self.app.read(cx).can_control_hardware {
            self.battery_limit_state = BatteryLimitUiState::ReadOnly;
            cx.notify();
            return;
        }
        let rx = spawn_blocking_task("asusfangui-battery-limit-status", || {
            run_privileged_cmd(&["battery-limit-status"])
                .and_then(|raw| parse_battery_limit_response(&raw))
        });
        cx.spawn(async move |weak, cx| {
            let result = await_blocking_task(
                rx,
                cx.background_executor(),
                std::time::Duration::from_millis(30),
            )
            .await
            .unwrap_or_else(|err| Err(err.to_string()));
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Ok(response) => {
                        this.battery_limit_selected = initial_slider_threshold(&response);
                        this.battery_limit_state = if response.supported_batteries == 0 {
                            BatteryLimitUiState::Unsupported
                        } else {
                            BatteryLimitUiState::Available(response)
                        };
                    }
                    Err(err) => {
                        this.battery_limit_state =
                            BatteryLimitUiState::Error(format_battery_status_error(&err));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn handle_battery_slider_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.battery_limit_is_available() || self.battery_limit_applying {
            return;
        }
        self.battery_limit_dragging = true;
        self.update_battery_slider(event.position.x.into(), cx);
    }

    pub(super) fn handle_battery_slider_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        if !self.battery_limit_dragging {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.stop_battery_slider_drag(cx);
            return;
        }
        self.update_battery_slider(event.position.x.into(), cx);
    }

    pub(super) fn stop_battery_slider_drag(&mut self, cx: &mut Context<Self>) {
        if self.battery_limit_dragging {
            self.battery_limit_dragging = false;
            cx.notify();
        }
    }

    fn battery_limit_is_available(&self) -> bool {
        matches!(self.battery_limit_state, BatteryLimitUiState::Available(_))
    }

    fn update_battery_slider(&mut self, screen_x: f32, cx: &mut Context<Self>) {
        let Some(track) = self.battery_limit_track_rect.get() else {
            return;
        };
        let inset = SLIDER_THUMB_RADIUS;
        let next = slider_threshold_from_position(
            screen_x - track.origin_x - inset,
            (track.width - inset * 2.0).max(0.0),
        );
        if next != self.battery_limit_selected {
            self.battery_limit_selected = next;
            self.battery_limit_feedback = None;
            cx.notify();
        }
    }

    pub(super) fn apply_battery_charge_limit(&mut self, cx: &mut Context<Self>) {
        if !self.app.read(cx).can_control_hardware
            || !self.battery_limit_is_available()
            || self.battery_limit_applying
        {
            return;
        }

        let threshold = self
            .battery_limit_selected
            .clamp(MIN_CHARGE_LIMIT, MAX_CHARGE_LIMIT);
        self.battery_limit_applying = true;
        self.battery_limit_feedback = None;
        cx.notify();

        let rx = spawn_blocking_task("asusfangui-apply-battery-limit", move || {
            let payload = threshold.to_string();
            run_privileged_cmd_with_stdin(&["set-battery-limit"], payload.as_bytes())
                .and_then(|raw| parse_battery_limit_response(&raw))
        });
        cx.spawn(async move |weak, cx| {
            let result = await_blocking_task(
                rx,
                cx.background_executor(),
                std::time::Duration::from_millis(30),
            )
            .await
            .unwrap_or_else(|err| Err(err.to_string()));
            let _ = weak.update(cx, |this, cx| {
                this.battery_limit_applying = false;
                match result {
                    Ok(response) if battery_apply_confirmed(&response, threshold) => {
                        this.battery_limit_state = BatteryLimitUiState::Available(response);
                        this.battery_limit_feedback = Some((
                            false,
                            if threshold == MAX_CHARGE_LIMIT {
                                "Saved — the charge limit is off; firmware default restored on boot/wake.".into()
                            } else {
                                format!("Saved — charging will stop at {threshold}% and restore on boot/wake.")
                            },
                        ));
                    }
                    Ok(_) => {
                        this.battery_limit_feedback = Some((
                            true,
                            "The system did not confirm the requested battery charge limit.".into(),
                        ));
                    }
                    Err(err) => {
                        this.battery_limit_feedback = Some((
                            true,
                            format_command_error("Apply failed", &err),
                        ));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_battery_charge_limit_card(
        &self,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let enabled = self.battery_limit_is_available() && !self.battery_limit_applying;
        let selected = self
            .battery_limit_selected
            .clamp(MIN_CHARGE_LIMIT, MAX_CHARGE_LIMIT);
        let track_rect = Rc::clone(&self.battery_limit_track_rect);
        let thumb_value = selected;
        let p = *palette;
        let track = canvas(
            move |bounds, _, _| {
                track_rect.set(Some(SliderTrackRect {
                    origin_x: bounds.origin.x.into(),
                    width: bounds.size.width.into(),
                }));
                bounds
            },
            move |el_bounds, _, window, _| {
                let origin_x: f32 = el_bounds.origin.x.into();
                let origin_y: f32 = el_bounds.origin.y.into();
                let width: f32 = el_bounds.size.width.into();
                let height: f32 = el_bounds.size.height.into();
                let inset = SLIDER_THUMB_RADIUS;
                let usable_width = (width - inset * 2.0).max(0.0);
                let ratio = (thumb_value - MIN_CHARGE_LIMIT) as f32
                    / (MAX_CHARGE_LIMIT - MIN_CHARGE_LIMIT) as f32;
                let center_x = origin_x + inset + usable_width * ratio;
                let center_y = origin_y + height / 2.0;
                let track_y = center_y - 2.0;
                let track_x = origin_x + inset;
                let track_w = usable_width;

                window.paint_quad(quad(
                    bounds(point(px(track_x), px(track_y)), size(px(track_w), px(4.0))),
                    Corners::all(px(2.0)),
                    rgb(p.border_subtle),
                    Edges::default(),
                    rgb(p.border_subtle),
                    BorderStyle::Solid,
                ));
                window.paint_quad(quad(
                    bounds(
                        point(px(track_x), px(track_y)),
                        size(px((center_x - track_x).max(0.0)), px(4.0)),
                    ),
                    Corners::all(px(2.0)),
                    rgb(p.bg_btn_primary),
                    Edges::default(),
                    rgb(p.bg_btn_primary),
                    BorderStyle::Solid,
                ));
                window.paint_quad(quad(
                    bounds(
                        point(px(center_x - inset), px(center_y - inset)),
                        size(px(inset * 2.0), px(inset * 2.0)),
                    ),
                    Corners::all(px(inset)),
                    rgb(p.bg_btn_primary),
                    Edges::all(px(2.0)),
                    rgb(p.bg_root),
                    BorderStyle::Solid,
                ));
            },
        )
        .w_full()
        .h(px(28.0));

        let mut slider = div()
            .id("battery-charge-limit-slider")
            .w_full()
            .h(px(28.0))
            .child(track);
        if enabled {
            slider = slider
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event, _, cx| {
                        this.handle_battery_slider_mouse_down(event, cx);
                    }),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.stop_battery_slider_drag(cx)),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.stop_battery_slider_drag(cx)),
                );
        }

        let status_text = match &self.battery_limit_state {
            BatteryLimitUiState::Loading => "Checking battery charge-limit support…".to_string(),
            BatteryLimitUiState::ReadOnly => {
                "Read-only mode — hardware control requires sudo, wheel, or asusfan group membership.".to_string()
            }
            BatteryLimitUiState::Unsupported => {
                "This system does not expose a battery charge threshold.".to_string()
            }
            BatteryLimitUiState::Error(message) => message.clone(),
            BatteryLimitUiState::Available(status) => match status.current_threshold {
                Some(value) => format!(
                    "Current threshold: {value}%. {}.",
                    battery_count_label(status.supported_batteries)
                ),
                None => format!(
                    "Compatible batteries have different current thresholds ({} found).",
                    status.supported_batteries
                ),
            },
        };
        let feedback =
            battery_limit_feedback_line(self.battery_limit_applying, &self.battery_limit_feedback)
                .map(|(is_error, message)| {
                    div()
                        .text_xs()
                        .text_color(rgb(if is_error {
                            palette.text_error
                        } else {
                            palette.text_success
                        }))
                        .child(message)
                });
        let saved_hint = match &self.battery_limit_state {
            BatteryLimitUiState::Available(status) => match status.saved_threshold {
                Some(value) => format!("Saved limit: {value}% (restored on boot and wake)."),
                None => "No saved limit yet; Apply stores this setting for boot and wake.".into(),
            },
            _ => String::new(),
        };

        div()
            .flex()
            .flex_col()
            .gap_2p5()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(palette.border_subtle))
            .bg(rgb(palette.bg_card))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child("Battery Charge Limit"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(palette.text_primary))
                            .child(slider_value_label(selected)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette.text_secondary))
                    .child(
                    "Choose the maximum charge level, then press Apply. 100% disables the limit.",
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(slider.flex_1())
                    .child(
                        button_primary(
                            "btn-apply-battery-limit",
                            apply_button_label(self.battery_limit_applying),
                            enabled,
                            palette,
                        )
                        .when(enabled, |button| {
                            button.on_click(cx.listener(|this, _, _, cx| {
                                this.apply_battery_charge_limit(cx);
                            }))
                        }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .justify_between()
                    .text_xs()
                    .text_color(rgb(palette.text_muted))
                    .child("40%")
                    .child("100% · Off"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(
                        if matches!(self.battery_limit_state, BatteryLimitUiState::Error(_))
                            || self.battery_limit_applying
                        {
                            palette.text_error
                        } else {
                            palette.text_muted
                        },
                    ))
                    .child(status_text),
            )
            .when(!saved_hint.is_empty(), |el| {
                el.child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette.text_muted))
                        .child(saved_hint),
                )
            })
            .when_some(feedback, |el, message| el.child(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(
        supported_batteries: usize,
        current_threshold: Option<u8>,
        saved_threshold: Option<u8>,
    ) -> BatteryLimitResponse {
        BatteryLimitResponse {
            ok: true,
            supported_batteries,
            current_threshold,
            saved_threshold,
        }
    }

    #[test]
    fn initial_slider_value_prefers_saved_then_current_then_default() {
        assert_eq!(
            initial_slider_threshold(&response(1, Some(60), Some(80))),
            80
        );
        assert_eq!(initial_slider_threshold(&response(1, Some(60), None)), 60);
        assert_eq!(initial_slider_threshold(&response(0, None, None)), 100);
    }

    #[test]
    fn slider_position_maps_to_integer_percent_and_clamps_to_40_through_100() {
        assert_eq!(slider_threshold_from_position(0.0, 120.0), 40);
        assert_eq!(slider_threshold_from_position(60.0, 120.0), 70);
        assert_eq!(slider_threshold_from_position(120.0, 120.0), 100);
        assert_eq!(slider_threshold_from_position(-10.0, 120.0), 40);
        assert_eq!(slider_threshold_from_position(140.0, 120.0), 100);
        assert_eq!(slider_threshold_from_position(50.0, 0.0), 40);
    }

    #[test]
    fn hundred_percent_is_labeled_as_the_disabled_limit() {
        assert_eq!(slider_value_label(80), "80%");
        assert_eq!(slider_value_label(100), "100% · Off");
    }

    #[test]
    fn applying_state_has_visible_button_and_feedback_text() {
        assert_eq!(apply_button_label(false), "Apply");
        assert_eq!(apply_button_label(true), "Applying…");
        assert_eq!(
            battery_limit_feedback_line(true, &None),
            Some((false, "Applying battery charge limit…".to_string()))
        );
        assert_eq!(battery_limit_feedback_line(false, &None), None);
        assert_eq!(
            battery_limit_feedback_line(false, &Some((true, "Apply failed".into()))),
            Some((true, "Apply failed".to_string()))
        );
    }

    #[test]
    fn status_error_is_formatted_without_raw_json() {
        let cleaned = format_battery_status_error(
            r#"{"ok":false,"error":"StateError","message":"permission denied"}"#,
        );
        assert_eq!(
            cleaned,
            "Could not read battery charge-limit status: permission denied"
        );
    }

    #[test]
    fn apply_success_requires_both_live_and_saved_threshold() {
        assert!(battery_apply_confirmed(
            &response(1, Some(80), Some(80)),
            80
        ));
        assert!(!battery_apply_confirmed(&response(1, Some(80), None), 80));
        assert!(!battery_apply_confirmed(
            &response(1, Some(60), Some(80)),
            80
        ));
    }

    #[test]
    fn battery_count_label_handles_singular_and_plural() {
        assert_eq!(battery_count_label(1), "1 compatible battery");
        assert_eq!(battery_count_label(2), "2 compatible batteries");
    }

    #[test]
    fn parser_accepts_success_payload_and_rejects_failed_or_malformed_payloads() {
        let parsed = parse_battery_limit_response(
            r#"{"ok":true,"supported_batteries":1,"current_threshold":80,"saved_threshold":80}"#,
        )
        .unwrap();
        assert_eq!(parsed, response(1, Some(80), Some(80)));

        assert!(parse_battery_limit_response(
            r#"{"ok":false,"supported_batteries":0,"current_threshold":null,"saved_threshold":null}"#,
        )
        .is_err());
        assert!(parse_battery_limit_response("not json").is_err());
    }
}
