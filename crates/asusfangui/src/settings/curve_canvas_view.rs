//! Interactive 2D vector curve canvas painter consuming live `ThemePalette` tokens.

use std::rc::Rc;

use gpui::{
    bounds, canvas, div, point, prelude::*, px, quad, rgb, rgba, size, BorderStyle, Context,
    Corners, Edges, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder, TextAlign,
    TextRun, Window,
};

use super::{is_editable_profile, profile_display_name, SettingsView};
use crate::curve_canvas::{
    compute_plot_rect, data_to_plot, factory_reference_polyline, forbidden_floor_polygon,
    hit_test_point, plot_to_data, PLOT_PAD_LEFT, TEMP_MIN,
};
use crate::theme::ThemePalette;

const CANVAS_HEIGHT_PX: f32 = 250.0;
const Y_GRID_TICKS: [i32; 5] = [0, 25, 50, 75, 100];
const X_GRID_TICKS: [i32; 6] = [0, 20, 40, 60, 80, 100];

fn build_stroke_polyline(
    pts: &[(f32, f32)],
    width: f32,
    dash: Option<&[f32]>,
) -> Option<gpui::Path> {
    if pts.len() < 2 {
        return None;
    }
    let mut builder = PathBuilder::stroke(px(width));
    if let Some(d) = dash {
        let pixels: Vec<_> = d.iter().map(|&v| px(v)).collect();
        builder = builder.dash_array(&pixels);
    }
    builder.move_to(point(px(pts[0].0), px(pts[0].1)));
    for &(x, y) in &pts[1..] {
        builder.line_to(point(px(x), px(y)));
    }
    builder.build().ok()
}

fn build_fill_polygon(pts: &[(f32, f32)]) -> Option<gpui::Path> {
    if pts.len() < 3 {
        return None;
    }
    let mut builder = PathBuilder::fill();
    builder.move_to(point(px(pts[0].0), px(pts[0].1)));
    for &(x, y) in &pts[1..] {
        builder.line_to(point(px(x), px(y)));
    }
    builder.close();
    builder.build().ok()
}

fn paint_axis_label(
    window: &mut Window,
    cx: &mut gpui::App,
    text: String,
    origin: (f32, f32),
    align: TextAlign,
    align_width: f32,
    color: Hsla,
) {
    let font = window.text_style().font();
    let run = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.into(), px(10.0), &[run], None);
    let _ = line.paint(
        point(px(origin.0), px(origin.1)),
        px(12.0),
        align,
        Some(px(align_width)),
        window,
        cx,
    );
}

impl SettingsView {
    fn handle_canvas_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        points: &[(i32, i32)],
        editable: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(plot) = self.last_plot_rect.get() else {
            return;
        };
        let mx: f32 = event.position.x.into();
        let my: f32 = event.position.y.into();
        if let Some(idx) = hit_test_point(plot, points, mx, my) {
            self.selected_point_idx = idx;
            if editable && !self.saving {
                self.dragging_point = Some(idx);
            }
            cx.notify();
        }
    }

    pub(super) fn handle_canvas_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.dragging_point else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left)
            || self.saving
            || !is_editable_profile(&self.selected_profile)
        {
            self.dragging_point = None;
            cx.notify();
            return;
        }
        let Some(plot) = self.last_plot_rect.get() else {
            return;
        };
        let mx: f32 = event.position.x.into();
        let my: f32 = event.position.y.into();
        let (target_t, target_p) = plot_to_data(plot, mx, my);
        let changed = self.draft.as_mut().is_some_and(|draft| {
            draft.set_point_clamped(&self.selected_channel, idx, target_t, target_p)
        });
        if changed {
            self.curve_save_status = None;
            cx.notify();
        }
    }

    fn stop_dragging(&mut self, cx: &mut Context<Self>) {
        if self.dragging_point.take().is_some() {
            cx.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_curve_canvas_card(
        &self,
        points: Vec<(i32, i32)>,
        factory_pwm: Option<Vec<(i32, i32)>>,
        violating_indices: Vec<usize>,
        editable: bool,
        is_factory: bool,
        palette: &ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = *palette;
        let profile_label = profile_display_name(&self.selected_profile);
        let selected_idx = self.selected_point_idx.min(points.len().saturating_sub(1));
        let dragging_idx = self.dragging_point;

        let plot_cell = Rc::clone(&self.last_plot_rect);
        let points_for_paint = points.clone();
        let points_for_hit = points;
        let factory_for_paint = factory_pwm;

        let swatch_color = if is_factory {
            p.text_muted
        } else {
            p.canvas_active_stroke
        };
        let legend = div()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .pt_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .w(px(14.0))
                                    .h(px(2.5))
                                    .rounded_sm()
                                    .bg(rgb(swatch_color)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(p.text_secondary))
                                    .child(profile_label),
                            ),
                    )
                    .when(!is_factory, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .w(px(14.0))
                                        .h(px(8.0))
                                        .rounded_sm()
                                        .border_1()
                                        .border_color(rgb(p.text_error))
                                        .bg(rgba(p.canvas_forbidden_fill)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(p.text_muted))
                                        .child("Factory Default (min floor)"),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(p.text_muted))
                    .child(if editable {
                        "Drag handles or use controls below"
                    } else {
                        "Click handle to inspect"
                    }),
            );

        let canvas_el = canvas(
            move |el_bounds, _, _| {
                let ox: f32 = el_bounds.origin.x.into();
                let oy: f32 = el_bounds.origin.y.into();
                let w: f32 = el_bounds.size.width.into();
                let h: f32 = el_bounds.size.height.into();
                let plot = compute_plot_rect(ox, oy, w, h);
                plot_cell.set(Some(plot));
                plot
            },
            move |_el_bounds, plot, window, cx| {
                // Plot backdrop
                window.paint_quad(quad(
                    bounds(point(px(plot.x), px(plot.y)), size(px(plot.w), px(plot.h))),
                    Corners::all(px(2.0)),
                    rgb(p.bg_card_alt),
                    Edges::all(px(1.0)),
                    rgb(p.border_subtle),
                    BorderStyle::Solid,
                ));

                let label_color: Hsla = rgb(p.text_muted).into();

                // Horizontal gridlines + Y labels (0%..100%)
                for pct in Y_GRID_TICKS {
                    let (_, gy) = data_to_plot(plot, TEMP_MIN, pct as f32);
                    if pct > 0 && pct < 100 {
                        window.paint_quad(gpui::fill(
                            bounds(point(px(plot.x), px(gy)), size(px(plot.w), px(1.0))),
                            rgba(p.canvas_gridline),
                        ));
                    }
                    paint_axis_label(
                        window,
                        cx,
                        format!("{pct}%"),
                        (plot.x - PLOT_PAD_LEFT, gy - 6.0),
                        TextAlign::Right,
                        PLOT_PAD_LEFT - 6.0,
                        label_color,
                    );
                }

                // Vertical gridlines + X labels (0°C..100°C)
                for temp in X_GRID_TICKS {
                    let (gx, _) = data_to_plot(plot, temp as f32, 0.0);
                    if temp > 0 {
                        window.paint_quad(gpui::fill(
                            bounds(point(px(gx), px(plot.y)), size(px(1.0), px(plot.h))),
                            rgba(p.canvas_gridline),
                        ));
                    }
                    paint_axis_label(
                        window,
                        cx,
                        format!("{temp}°C"),
                        (gx - 18.0, plot.y + plot.h + 6.0),
                        TextAlign::Center,
                        36.0,
                        label_color,
                    );
                }

                // Forbidden floor polygon & dashed Factory Default reference line
                if !is_factory {
                    if let Some(factory) = &factory_for_paint {
                        let poly = forbidden_floor_polygon(plot, factory);
                        if let Some(path) = build_fill_polygon(&poly) {
                            window.paint_path(path, rgba(p.canvas_forbidden_fill));
                        }
                        let ref_line = factory_reference_polyline(plot, factory);
                        if let Some(path) = build_stroke_polyline(&ref_line, 1.5, Some(&[5.0, 4.0]))
                        {
                            window.paint_path(path, rgba(p.canvas_factory_dash));
                        }
                    }
                }

                // Active curve translucent fill + stroke
                if !points_for_paint.is_empty() {
                    let curve_px: Vec<(f32, f32)> = points_for_paint
                        .iter()
                        .map(|&(t, pct)| data_to_plot(plot, t as f32, pct as f32))
                        .collect();

                    if curve_px.len() >= 2 {
                        let mut fill_poly = Vec::with_capacity(curve_px.len() + 2);
                        fill_poly.push((curve_px[0].0, plot.y + plot.h));
                        fill_poly.extend_from_slice(&curve_px);
                        fill_poly.push((curve_px[curve_px.len() - 1].0, plot.y + plot.h));
                        if let Some(fill_path) = build_fill_polygon(&fill_poly) {
                            let fill_color = if is_factory {
                                p.canvas_factory_fill
                            } else {
                                p.canvas_active_fill
                            };
                            window.paint_path(fill_path, rgba(fill_color));
                        }
                        if let Some(stroke_path) = build_stroke_polyline(&curve_px, 2.5, None) {
                            let stroke_color = if is_factory {
                                p.text_muted
                            } else {
                                p.canvas_active_stroke
                            };
                            window.paint_path(stroke_path, rgb(stroke_color));
                        }
                    }

                    // Crosshair through selected point
                    if let Some(&(sx, sy)) = curve_px.get(selected_idx) {
                        let ch_color = if is_factory {
                            p.canvas_crosshair_factory
                        } else {
                            p.canvas_crosshair_active
                        };
                        window.paint_quad(gpui::fill(
                            bounds(point(px(sx), px(plot.y)), size(px(1.0), px(plot.h))),
                            rgba(ch_color),
                        ));
                        window.paint_quad(gpui::fill(
                            bounds(point(px(plot.x), px(sy)), size(px(plot.w), px(1.0))),
                            rgba(ch_color),
                        ));
                    }

                    // Circular handles
                    for (idx, &(hx, hy)) in curve_px.iter().enumerate() {
                        let is_selected = idx == selected_idx;
                        let is_dragging = dragging_idx == Some(idx);
                        let is_bad = violating_indices.contains(&idx);
                        let diameter = if is_selected || is_dragging {
                            14.0
                        } else {
                            10.0
                        };
                        let radius = diameter / 2.0;
                        let fill_hex = if is_bad {
                            p.text_error
                        } else if is_factory {
                            p.text_muted
                        } else if is_selected || is_dragging {
                            p.canvas_active_stroke
                        } else {
                            p.canvas_handle_fill
                        };
                        let border_hex = if is_selected || is_dragging {
                            p.canvas_handle_selected_ring
                        } else {
                            p.bg_root
                        };
                        let border_w = if is_selected || is_dragging { 2.0 } else { 1.5 };
                        window.paint_quad(quad(
                            bounds(
                                point(px(hx - radius), px(hy - radius)),
                                size(px(diameter), px(diameter)),
                            ),
                            Corners::all(px(radius)),
                            rgb(fill_hex),
                            Edges::all(px(border_w)),
                            rgb(border_hex),
                            BorderStyle::Solid,
                        ));
                    }
                }
            },
        )
        .w_full()
        .h(px(CANVAS_HEIGHT_PX));

        div()
            .flex()
            .flex_col()
            .rounded_md()
            .border_1()
            .border_color(rgb(p.border_subtle))
            .bg(rgb(p.bg_card))
            .overflow_hidden()
            .child(legend)
            .child(
                div()
                    .id("curve-canvas-surface")
                    .w_full()
                    .h(px(CANVAS_HEIGHT_PX))
                    .when(editable, |el| el.cursor_pointer())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event, _, cx| {
                            this.handle_canvas_mouse_down(event, &points_for_hit, editable, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.stop_dragging(cx)),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.stop_dragging(cx)),
                    )
                    .child(canvas_el),
            )
    }
}
