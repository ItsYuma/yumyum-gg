//! GPU-accelerated vector charts rendered with GPUI's `canvas` + `PathBuilder`.

use std::f32::consts::{PI, TAU};

use gpui::{AnyElement, PathBuilder, Rgba, canvas, div, point, prelude::*, px};
use yumyum_core::{GoldDiffPoint, MatchSummary, QueueType, compute_kda_ratio};

use crate::theme;
use crate::ui::shadcn;
use crate::ui::widgets::t;

/// Computes normalized `win_ratio` in `[0.0, 1.0]` for the win-rate donut.
pub fn donut_win_ratio(wins: u32, losses: u32) -> f32 {
    let total = wins.saturating_add(losses);
    if total == 0 {
        0.0
    } else {
        (wins as f32 / total as f32).clamp(0.0, 1.0)
    }
}

/// Renders a GPU-drawn circular Win/Loss donut chart with centered win-rate percentage.
pub fn winrate_donut_chart(wins: u32, losses: u32, size: f32) -> AnyElement {
    let total = wins.saturating_add(losses);
    let ratio = donut_win_ratio(wins, losses);
    let wr = ratio * 100.0;
    let label = if total == 0 {
        "—".to_string()
    } else {
        format!("{wr:.0}%")
    };

    let bg_ring = if total == 0 {
        theme::muted_bg()
    } else {
        theme::red_chaos()
    };
    let fg_ring = theme::green_win();
    let label_color = if total == 0 {
        theme::muted_fg()
    } else {
        theme::winrate_color(wr)
    };

    div()
        .relative()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    if w <= 2.0 || h <= 2.0 {
                        return;
                    }
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let cx = ox + w * 0.5;
                    let cy = oy + h * 0.5;
                    let stroke_w = (w.min(h) * 0.13).clamp(4.0, 8.0);
                    let radius = (w.min(h) * 0.5 - stroke_w * 0.5 - 1.0).max(2.0);
                    let segments = 64usize;

                    let mut bg = PathBuilder::stroke(px(stroke_w));
                    for i in 0..=segments {
                        let angle = -PI * 0.5 + TAU * (i as f32 / segments as f32);
                        let pt =
                            point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
                        if i == 0 {
                            bg.move_to(pt);
                        } else {
                            bg.line_to(pt);
                        }
                    }
                    bg.close();
                    if let Ok(path) = bg.build() {
                        window.paint_path(path, bg_ring);
                    }

                    if ratio > 0.001 {
                        let arc_segs = ((segments as f32 * ratio).ceil() as usize).max(2);
                        let mut fg = PathBuilder::stroke(px(stroke_w));
                        for i in 0..=arc_segs {
                            let frac = (i as f32 / arc_segs as f32) * ratio;
                            let angle = -PI * 0.5 + TAU * frac;
                            let pt =
                                point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
                            if i == 0 {
                                fg.move_to(pt);
                            } else {
                                fg.line_to(pt);
                            }
                        }
                        if ratio >= 0.999 {
                            fg.close();
                        }
                        if let Ok(path) = fg.build() {
                            window.paint_path(path, fg_ring);
                        }
                    }
                },
            )
            .size_full(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_xs()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(label_color)
                        .child(t(label)),
                ),
        )
        .into_any_element()
}

/// Normalizes `(value, is_win)` points into local `(x, y, is_win)` canvas coordinates.
pub fn normalize_series(
    values: &[(f32, bool)],
    baseline: Option<f32>,
    width: f32,
    height: f32,
    pad: f32,
) -> (Vec<(f32, f32, bool)>, Option<f32>) {
    let inner_w = width - pad * 2.0;
    let inner_h = height - pad * 2.0;
    if values.is_empty() || inner_w <= 0.0 || inner_h <= 0.0 {
        return (Vec::new(), None);
    }

    let mut min_v = f32::INFINITY;
    let mut max_v = f32::NEG_INFINITY;
    for &(v, _) in values {
        if v.is_finite() {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    if let Some(b) = baseline
        && b.is_finite()
    {
        min_v = min_v.min(b);
        max_v = max_v.max(b);
    }
    if !min_v.is_finite() || !max_v.is_finite() {
        return (Vec::new(), None);
    }
    if (max_v - min_v).abs() < 1e-4 {
        min_v -= 1.0;
        max_v += 1.0;
    }
    let span = max_v - min_v;

    let count = values.len();
    let points = values
        .iter()
        .enumerate()
        .map(|(i, &(v, is_win))| {
            let safe_v = if v.is_finite() { v } else { min_v };
            let x = if count == 1 {
                pad + inner_w * 0.5
            } else {
                pad + inner_w * (i as f32 / (count - 1) as f32)
            };
            let y = pad + inner_h * (1.0 - ((safe_v - min_v) / span).clamp(0.0, 1.0));
            (x, y, is_win)
        })
        .collect();

    let base_y = baseline
        .filter(|b| b.is_finite())
        .map(|b| pad + inner_h * (1.0 - ((b - min_v) / span).clamp(0.0, 1.0)));

    (points, base_y)
}

/// Renders a GPU-drawn sparkline chart with optional baseline, translucent fill, and win/loss dots.
pub fn trend_sparkline_chart(
    values: Vec<(f32, bool)>,
    baseline: Option<f32>,
    line_color: Rgba,
    fill_color: Rgba,
    width: f32,
    height: f32,
) -> AnyElement {
    let p = theme::palette();
    let baseline_color = theme::with_alpha(p.border, 0.9);
    let win_dot = theme::green_win();
    let loss_dot = theme::red_chaos();

    div()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    let pad = 5.0;
                    let (points, base_y) = normalize_series(&values, baseline, w, h, pad);
                    if points.is_empty() {
                        return;
                    }
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);

                    if let Some(y_b) = base_y {
                        let mut base = PathBuilder::stroke(px(1.0));
                        base.move_to(point(px(ox + pad), px(oy + y_b)));
                        base.line_to(point(px(ox + w - pad), px(oy + y_b)));
                        if let Ok(path) = base.build() {
                            window.paint_path(path, baseline_color);
                        }
                    }

                    if points.len() >= 2 {
                        let bottom_y = oy + h - pad;
                        let mut area = PathBuilder::fill();
                        area.move_to(point(px(ox + points[0].0), px(bottom_y)));
                        for &(x, y, _) in &points {
                            area.line_to(point(px(ox + x), px(oy + y)));
                        }
                        if let Some(&(last_x, _, _)) = points.last() {
                            area.line_to(point(px(ox + last_x), px(bottom_y)));
                        }
                        area.close();
                        if let Ok(path) = area.build() {
                            window.paint_path(path, fill_color);
                        }

                        let mut line = PathBuilder::stroke(px(2.0));
                        for (idx, &(x, y, _)) in points.iter().enumerate() {
                            let pt = point(px(ox + x), px(oy + y));
                            if idx == 0 {
                                line.move_to(pt);
                            } else {
                                line.line_to(pt);
                            }
                        }
                        if let Ok(path) = line.build() {
                            window.paint_path(path, line_color);
                        }
                    }

                    let dot_r = 2.6;
                    let dot_segs = 12usize;
                    for &(x, y, is_win) in &points {
                        let cx = ox + x;
                        let cy = oy + y;
                        let mut dot = PathBuilder::fill();
                        for s in 0..dot_segs {
                            let angle = TAU * (s as f32 / dot_segs as f32);
                            let pt =
                                point(px(cx + dot_r * angle.cos()), px(cy + dot_r * angle.sin()));
                            if s == 0 {
                                dot.move_to(pt);
                            } else {
                                dot.line_to(pt);
                            }
                        }
                        dot.close();
                        if let Ok(path) = dot.build() {
                            window.paint_path(path, if is_win { win_dot } else { loss_dot });
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Renders a responsive GPU-drawn gold difference area chart (green above 0, red below 0).
pub fn gold_diff_timeline_chart(frames: Vec<GoldDiffPoint>, height: f32) -> AnyElement {
    let p = theme::palette();
    let zero_col = theme::with_alpha(p.border, 0.95);
    let pos_line = theme::green_win();
    let neg_line = theme::red_chaos();
    let pos_fill = theme::with_alpha(p.positive, 0.22);
    let neg_fill = theme::with_alpha(p.destructive, 0.22);

    let max_abs = frames
        .iter()
        .map(|pt| pt.diff.unsigned_abs())
        .max()
        .unwrap_or(500)
        .max(500) as f32;
    let final_diff = frames.last().map(|pt| pt.diff).unwrap_or(0);
    let max_min = frames
        .last()
        .map(|pt| pt.minute.round() as u32)
        .unwrap_or(0);

    let fmt_k = |v: i32| -> String {
        let sign = if v > 0 {
            "+"
        } else if v < 0 {
            "-"
        } else {
            ""
        };
        let abs = v.unsigned_abs();
        if abs >= 1000 {
            format!("{sign}{:.1}k", abs as f32 / 1000.0)
        } else {
            format!("{sign}{abs}")
        }
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.))
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t("Gold Difference vs. Lane Opponent")),
                )
                .child(
                    div()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(if final_diff >= 0 { pos_line } else { neg_line })
                        .child(t(format!("End: {}g", fmt_k(final_diff)))),
                ),
        )
        .child(
            div()
                .w_full()
                .h(px(height))
                .rounded(px(8.))
                .bg(theme::with_alpha(p.muted, 0.4))
                .border_1()
                .border_color(theme::border())
                .overflow_hidden()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let w = f32::from(bounds.size.width);
                            let h = f32::from(bounds.size.height);
                            let pad_x = 8.0;
                            let pad_y = 8.0;
                            let inner_w = w - pad_x * 2.0;
                            let inner_h = h - pad_y * 2.0;
                            if frames.len() < 2 || inner_w <= 2.0 || inner_h <= 2.0 {
                                return;
                            }
                            let ox = f32::from(bounds.origin.x);
                            let oy = f32::from(bounds.origin.y);
                            let mid_y = oy + pad_y + inner_h * 0.5;

                            // Zero baseline
                            let mut base = PathBuilder::stroke(px(1.0));
                            base.move_to(point(px(ox + pad_x), px(mid_y)));
                            base.line_to(point(px(ox + w - pad_x), px(mid_y)));
                            if let Ok(path) = base.build() {
                                window.paint_path(path, zero_col);
                            }

                            let count = frames.len();
                            let coords: Vec<(f32, f32, i32)> = frames
                                .iter()
                                .enumerate()
                                .map(|(i, pt)| {
                                    let x = ox + pad_x + inner_w * (i as f32 / (count - 1) as f32);
                                    let norm = (pt.diff as f32 / max_abs).clamp(-1.0, 1.0);
                                    let y = mid_y - norm * (inner_h * 0.46);
                                    (x, y, pt.diff)
                                })
                                .collect();

                            // Fill trapezoids per segment relative to zero baseline
                            for seg in coords.windows(2) {
                                let (x0, y0, d0) = seg[0];
                                let (x1, y1, d1) = seg[1];
                                let positive = (d0 + d1) >= 0;
                                let mut area = PathBuilder::fill();
                                area.move_to(point(px(x0), px(mid_y)));
                                area.line_to(point(px(x0), px(y0)));
                                area.line_to(point(px(x1), px(y1)));
                                area.line_to(point(px(x1), px(mid_y)));
                                area.close();
                                if let Ok(path) = area.build() {
                                    window.paint_path(
                                        path,
                                        if positive { pos_fill } else { neg_fill },
                                    );
                                }

                                let mut stroke = PathBuilder::stroke(px(2.0));
                                stroke.move_to(point(px(x0), px(y0)));
                                stroke.line_to(point(px(x1), px(y1)));
                                if let Ok(path) = stroke.build() {
                                    window.paint_path(
                                        path,
                                        if positive { pos_line } else { neg_line },
                                    );
                                }
                            }
                        },
                    )
                    .size_full(),
                ),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(10.))
                .text_color(theme::muted_fg())
                .child(t("0m"))
                .child(t(format!("{}m", max_min / 2)))
                .child(t(format!("{max_min}m"))),
        )
        .into_any_element()
}

/// Compact labeled horizontal metric bar for expanded match details.
pub fn stat_bar_row(label: &str, value_text: String, ratio: f32, fill: Rgba) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .text_xs()
                .child(
                    div()
                        .text_color(theme::muted_fg())
                        .child(t(label.to_string())),
                )
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(value_text)),
                ),
        )
        .child(shadcn::progress_bar(ratio.clamp(0.0, 1.0) * 100.0, fill))
        .into_any_element()
}

/// Builds a cumulative LP trend series (oldest → newest) from ranked non-remake matches
/// with non-zero tracked LP deltas, returning `(points, net_lp)`.
pub fn compute_lp_trend_points(matches: &[&MatchSummary]) -> (Vec<(f32, bool)>, i32) {
    let mut cum = 0i32;
    let mut points = Vec::new();
    for m in matches.iter().rev() {
        if !matches!(m.queue, QueueType::RankedSolo | QueueType::RankedFlex) || m.is_remake {
            continue;
        }
        let Some(lp) = m.lp_delta.filter(|&delta| delta != 0) else {
            continue;
        };
        cum += lp;
        points.push((cum as f32, m.win));
    }
    (points, cum)
}

/// Builds a chronological (oldest → newest) KDA series capped at 12.0 across non-remake games.
pub fn compute_kda_trend_points(matches: &[&MatchSummary]) -> Vec<(f32, bool)> {
    matches
        .iter()
        .rev()
        .filter(|m| !m.is_remake)
        .map(|m| {
            let ratio =
                compute_kda_ratio(m.kills as f32, m.deaths as f32, m.assists as f32).min(12.0);
            (ratio, m.win)
        })
        .collect()
}

/// Vertex radius on DPM's 100×100 radar: `14 + 26 * share`.
pub fn radar_vertex_radius(share: f32) -> f32 {
    14.0 + 26.0 * share.clamp(0.0, 1.0)
}

/// Point in a 100×100 radar. Index 0 is the top axis.
pub fn radar_vertex(share: f32, index: usize, count: usize) -> (f32, f32) {
    let count = count.max(1) as f32;
    let radius = radar_vertex_radius(share);
    let angle = -PI * 0.5 + TAU * (index as f32 / count);
    (50.0 + radius * angle.cos(), 50.0 + radius * angle.sin())
}

const RADAR_LABEL_W: f32 = 84.0;
const RADAR_LABEL_H: f32 = 26.0;
const RADAR_LEGEND_W: f32 = 116.0;
const RADAR_LEGEND_H: f32 = 14.0;

struct RadarFrame {
    outer_w: f32,
    outer_h: f32,
    origin_x: f32,
    origin_y: f32,
    labels: Vec<(f32, f32)>,
    legend: (f32, f32),
}

/// Places each axis name outside the polygon and inside the widget bounds.
fn radar_frame(size: f32, count: usize) -> RadarFrame {
    let count = count.max(3);
    let margin = 1.0;
    let mut raw = Vec::with_capacity(count);
    for index in 0..count {
        let angle = -PI * 0.5 + TAU * (index as f32 / count as f32);
        let (cos, sin) = (angle.cos(), angle.sin());
        let reach = size * 0.43 + 8.0;
        let ax = size * 0.5 + reach * cos;
        let ay = size * 0.5 + reach * sin;
        let left = if cos > 0.30 {
            ax + 3.0
        } else if cos < -0.30 {
            ax - RADAR_LABEL_W - 3.0
        } else {
            ax - RADAR_LABEL_W * 0.5
        };
        let top = if sin > 0.80 {
            ay + 3.0
        } else if sin < -0.80 {
            ay - RADAR_LABEL_H - 3.0
        } else {
            ay - RADAR_LABEL_H * 0.5
        };
        raw.push((left, top));
    }
    let min_x = raw.iter().map(|(left, _)| *left).fold(0.0_f32, f32::min) - margin;
    let min_y = raw.iter().map(|(_, top)| *top).fold(0.0_f32, f32::min) - margin;
    let max_x = raw
        .iter()
        .map(|(left, _)| *left + RADAR_LABEL_W)
        .fold(size, f32::max)
        + margin;
    let labels_bottom = raw
        .iter()
        .map(|(_, top)| *top + RADAR_LABEL_H)
        .fold(size, f32::max)
        + margin;
    let shift_x = -min_x;
    let shift_y = -min_y;
    let outer_w = max_x - min_x;
    let legend_y = labels_bottom + shift_y + 3.0;
    let outer_h = legend_y + RADAR_LEGEND_H + margin;
    RadarFrame {
        outer_w,
        outer_h,
        origin_x: shift_x,
        origin_y: shift_y,
        labels: raw
            .into_iter()
            .map(|(left, top)| (left + shift_x, top + shift_y))
            .collect(),
        legend: (((outer_w - RADAR_LEGEND_W) * 0.5).max(0.0), legend_y),
    }
}

/// Six-axis team radar. Each value is Blue's share of that axis, in `0..=1`.
pub fn draft_radar_chart(axes: Vec<(&'static str, f32)>, size: f32) -> AnyElement {
    let count = axes.len().max(3);
    let blue: Vec<f32> = axes
        .iter()
        .map(|(_, share)| share.clamp(0.0, 1.0))
        .collect();
    let red: Vec<f32> = blue.iter().copied().map(|share| 1.0 - share).collect();
    let grid = theme::with_alpha(theme::palette().border, 0.9);
    let blue_fill = theme::with_alpha(theme::BLUE_ORDER, 0.24);
    let blue_stroke = theme::with_alpha(theme::BLUE_ORDER, 0.95);
    let red_fill = theme::with_alpha(theme::RED_CHAOS, 0.18);
    let red_stroke = theme::with_alpha(theme::RED_CHAOS, 0.92);
    let frame = radar_frame(size, count);

    div()
        .relative()
        .w(px(frame.outer_w))
        .h(px(frame.outer_h))
        .flex_shrink_0()
        .child(
            div()
                .absolute()
                .left(px(frame.origin_x))
                .top(px(frame.origin_y))
                .w(px(size))
                .h(px(size))
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            let width = f32::from(bounds.size.width);
                            let height = f32::from(bounds.size.height);
                            if width < 8.0 || height < 8.0 {
                                return;
                            }
                            let scale = width.min(height) / 100.0;
                            let ox = f32::from(bounds.origin.x);
                            let oy = f32::from(bounds.origin.y);
                            paint_radar_grid(window, ox, oy, scale, count, grid);
                            paint_radar_polygon(window, ox, oy, scale, &red, red_fill, red_stroke);
                            paint_radar_polygon(
                                window,
                                ox,
                                oy,
                                scale,
                                &blue,
                                blue_fill,
                                blue_stroke,
                            );
                        },
                    )
                    .size_full(),
                ),
        )
        .children(
            frame
                .labels
                .into_iter()
                .zip(axes.iter())
                .map(|((left, top), (label, share))| {
                    let share = share.clamp(0.0, 1.0);
                    div()
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(RADAR_LABEL_W))
                        .h(px(RADAR_LABEL_H))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_size(px(10.))
                                .line_height(px(12.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme::foreground())
                                .child(t(label.to_ascii_uppercase())),
                        )
                        .child(
                            div()
                                .text_size(px(9.))
                                .line_height(px(11.))
                                .text_color(theme::text_muted())
                                .child(t(format!("{:.0}%", share * 100.0))),
                        )
                }),
        )
        .child(
            div()
                .absolute()
                .left(px(frame.legend.0))
                .top(px(frame.legend.1))
                .w(px(RADAR_LEGEND_W))
                .h(px(RADAR_LEGEND_H))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(radar_legend_dot(theme::blue_order(), "Blue"))
                .child(radar_legend_dot(theme::red_chaos(), "Red")),
        )
        .into_any_element()
}

fn radar_legend_dot(color: Rgba, label: &str) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .w(px(7.))
                .h(px(7.))
                .rounded(px(999.))
                .bg(color)
                .flex_shrink_0(),
        )
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .child(t(label.to_string())),
        )
        .into_any_element()
}

/// 10px ally-versus-enemy win share. Blue is always the local side.
pub fn win_probability_track(blue_share: f32) -> AnyElement {
    let share = blue_share.clamp(0.0, 1.0);
    div()
        .h(px(10.))
        .w_full()
        .rounded(px(999.))
        .overflow_hidden()
        .flex()
        .bg(theme::red_chaos())
        .child(
            div()
                .h_full()
                .flex_grow((share * 100.0).max(0.01))
                .bg(theme::blue_order()),
        )
        .child(div().h_full().flex_grow(((1.0 - share) * 100.0).max(0.01)))
        .into_any_element()
}

fn paint_radar_grid(
    window: &mut gpui::Window,
    ox: f32,
    oy: f32,
    scale: f32,
    sides: usize,
    color: Rgba,
) {
    let sides = sides.max(3);
    for factor in [0.33_f32, 0.66, 1.0] {
        let radius = 40.0 * factor;
        let mut ring = PathBuilder::stroke(px(1.0));
        for index in 0..=sides {
            let angle = -PI * 0.5 + TAU * (index as f32 / sides as f32);
            let point = point(
                px(ox + (50.0 + radius * angle.cos()) * scale),
                px(oy + (50.0 + radius * angle.sin()) * scale),
            );
            if index == 0 {
                ring.move_to(point);
            } else {
                ring.line_to(point);
            }
        }
        ring.close();
        if let Ok(path) = ring.build() {
            window.paint_path(path, color);
        }
    }
    for index in 0..sides {
        let angle = -PI * 0.5 + TAU * (index as f32 / sides as f32);
        let mut spoke = PathBuilder::stroke(px(1.0));
        spoke.move_to(point(px(ox + 50.0 * scale), px(oy + 50.0 * scale)));
        spoke.line_to(point(
            px(ox + (50.0 + 40.0 * angle.cos()) * scale),
            px(oy + (50.0 + 40.0 * angle.sin()) * scale),
        ));
        if let Ok(path) = spoke.build() {
            window.paint_path(path, color);
        }
    }
}

fn paint_radar_polygon(
    window: &mut gpui::Window,
    ox: f32,
    oy: f32,
    scale: f32,
    shares: &[f32],
    fill: Rgba,
    stroke: Rgba,
) {
    if shares.len() < 3 {
        return;
    }
    let mut shape = PathBuilder::fill();
    let mut outline = PathBuilder::stroke(px(1.6));
    for (index, share) in shares.iter().enumerate() {
        let (x, y) = radar_vertex(*share, index, shares.len());
        let point = point(px(ox + x * scale), px(oy + y * scale));
        if index == 0 {
            shape.move_to(point);
            outline.move_to(point);
        } else {
            shape.line_to(point);
            outline.line_to(point);
        }
    }
    shape.close();
    outline.close();
    if let Ok(path) = shape.build() {
        window.paint_path(path, fill);
    }
    if let Ok(path) = outline.build() {
        window.paint_path(path, stroke);
    }
    for (index, share) in shares.iter().enumerate() {
        let (x, y) = radar_vertex(*share, index, shares.len());
        let cx = ox + x * scale;
        let cy = oy + y * scale;
        let mut dot = PathBuilder::fill();
        let radius = 2.6;
        for step in 0..=8 {
            let angle = TAU * (step as f32 / 8.0);
            let point = point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
            if step == 0 {
                dot.move_to(point);
            } else {
                dot.line_to(point);
            }
        }
        dot.close();
        if let Ok(path) = dot.build() {
            window.paint_path(path, stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yumyum_core::{GameId, Role};

    fn test_match(
        queue: QueueType,
        win: bool,
        is_remake: bool,
        kills: u32,
        deaths: u32,
        assists: u32,
        lp_delta: Option<i32>,
    ) -> MatchSummary {
        MatchSummary {
            match_id: "M1".into(),
            game_id: GameId::Lol,
            queue,
            champion_id: 103,
            champion_name: "Ahri".into(),
            role: Role::Mid,
            win,
            is_remake,
            kills,
            deaths,
            assists,
            cs: 200,
            jungle_cs: 0,
            gold: 13000,
            damage: 25000,
            vision_score: 20,
            kill_participation: 60.0,
            level: 16,
            duration_secs: 1800,
            creation_epoch_ms: 0,
            items: Vec::new(),
            trinket_id: 0,
            summoner_spells: [4, 12],
            keystone_id: 8112,
            sub_style_id: 8200,
            max_multikill: 0,
            version: String::new(),
            lp_delta,
            carry_score: None,
            participants: Vec::new(),
        }
    }

    #[test]
    fn lp_trend_accumulates_oldest_to_newest_and_skips_untracked_or_remakes() {
        let m_newest = test_match(QueueType::RankedSolo, true, false, 8, 2, 6, Some(19));
        let m_untracked = test_match(QueueType::RankedSolo, true, false, 4, 2, 3, Some(0));
        let m_aram = test_match(QueueType::Aram, true, false, 10, 2, 12, Some(25));
        let m_remake = test_match(QueueType::RankedSolo, false, true, 0, 0, 0, Some(-15));
        let m_mid = test_match(QueueType::RankedSolo, true, false, 7, 3, 5, Some(19));
        let m_oldest = test_match(QueueType::RankedSolo, false, false, 2, 6, 4, Some(-22));

        let slice = [
            &m_newest,
            &m_untracked,
            &m_aram,
            &m_remake,
            &m_mid,
            &m_oldest,
        ];
        let (pts, net) = compute_lp_trend_points(&slice);
        assert_eq!(net, 16);
        assert_eq!(pts, vec![(-22.0, false), (-3.0, true), (16.0, true)]);
    }

    #[test]
    fn kda_trend_orders_chronologically_and_caps_perfect_games() {
        let newest = test_match(QueueType::RankedSolo, true, false, 15, 0, 10, None);
        let remake = test_match(QueueType::RankedSolo, false, true, 0, 1, 0, None);
        let oldest = test_match(QueueType::RankedSolo, false, false, 2, 4, 2, None);

        let pts = compute_kda_trend_points(&[&newest, &remake, &oldest]);
        assert_eq!(pts.len(), 2);
        assert!((pts[0].0 - 1.0).abs() < 1e-4);
        assert!(!pts[0].1);
        assert!((pts[1].0 - 12.0).abs() < 1e-4);
        assert!(pts[1].1);
    }

    #[test]
    fn normalize_series_handles_empty_single_and_flat_data_safely() {
        assert_eq!(
            normalize_series(&[], Some(0.0), 150.0, 44.0, 5.0).0.len(),
            0
        );

        let (single, base) = normalize_series(&[(5.0, true)], Some(5.0), 150.0, 44.0, 5.0);
        assert_eq!(single.len(), 1);
        assert!((single[0].0 - 75.0).abs() < 1e-4);
        assert!((single[0].1 - 22.0).abs() < 1e-4);
        assert!((base.unwrap() - 22.0).abs() < 1e-4);

        let (flat, _) = normalize_series(&[(3.0, true), (3.0, false)], None, 100.0, 50.0, 5.0);
        assert_eq!(flat.len(), 2);
        assert!(flat.iter().all(|(x, y, _)| x.is_finite() && y.is_finite()));
        assert!((flat[0].1 - flat[1].1).abs() < 1e-4);
    }

    #[test]
    fn donut_win_ratio_clamps_bounds() {
        assert_eq!(donut_win_ratio(0, 0), 0.0);
        assert_eq!(donut_win_ratio(0, 5), 0.0);
        assert_eq!(donut_win_ratio(5, 0), 1.0);
        assert!((donut_win_ratio(1, 3) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn radar_geometry_matches_the_14_plus_26_share_radius() {
        assert!((super::radar_vertex_radius(0.0) - 14.0).abs() < 1e-4);
        assert!((super::radar_vertex_radius(0.5) - 27.0).abs() < 1e-4);
        assert!((super::radar_vertex_radius(1.0) - 40.0).abs() < 1e-4);
        let (x, y) = super::radar_vertex(1.0, 0, 6);
        assert!((x - 50.0).abs() < 1e-3);
        assert!(y < 20.0, "the first axis points up, y={y}");
        let tie = yumyum_core::axis_share(0.0, 0.0);
        assert!((super::radar_vertex_radius(tie) - 27.0).abs() < 1e-3);
        let (shifted_blue, shifted_red) = yumyum_core::synergy_shift(-0.04, -0.01);
        let share = yumyum_core::axis_share(shifted_blue, shifted_red);
        assert!(share < 0.5);
        assert!(super::radar_vertex_radius(share) < super::radar_vertex_radius(1.0 - share));
    }

    #[test]
    fn radar_labels_stay_inside_the_frame_and_clear_the_polygon() {
        let size = 158.0;
        let frame = super::radar_frame(size, 6);
        let label_w = super::RADAR_LABEL_W;
        let label_h = super::RADAR_LABEL_H;
        let center_x = frame.origin_x + size * 0.5;
        let center_y = frame.origin_y + size * 0.5;
        let radius = size * 0.40;
        assert_eq!(frame.labels.len(), 6);
        assert!(
            frame.outer_w <= 340.0 && frame.outer_h <= 270.0,
            "frame {}x{} is too large for the draft analytics card",
            frame.outer_w,
            frame.outer_h
        );
        for (index, (left, top)) in frame.labels.iter().copied().enumerate() {
            assert!(
                left >= -0.5 && top >= -0.5,
                "axis {index} origin {left},{top}"
            );
            assert!(
                left + label_w <= frame.outer_w + 0.5 && top + label_h <= frame.outer_h + 0.5,
                "axis {index} extends outside {:.1}x{:.1}",
                frame.outer_w,
                frame.outer_h
            );
            let clearance = rect_clearance(left, top, label_w, label_h, center_x, center_y);
            assert!(
                clearance + 0.01 >= radius + 3.0,
                "axis {index} clearance {clearance:.2} overlaps the polygon"
            );
        }
        for index in 0..frame.labels.len() {
            for other in (index + 1)..frame.labels.len() {
                let (left, top) = frame.labels[index];
                let (other_left, other_top) = frame.labels[other];
                assert!(
                    !rects_overlap(
                        left, top, label_w, label_h, other_left, other_top, label_w, label_h,
                    ),
                    "axis {index} overlaps axis {other}"
                );
            }
        }
        let (legend_x, legend_y) = frame.legend;
        assert!(legend_x >= -0.5 && legend_y >= -0.5);
        assert!(legend_x + super::RADAR_LEGEND_W <= frame.outer_w + 0.5);
        assert!(legend_y + super::RADAR_LEGEND_H <= frame.outer_h + 0.5);
        for (left, top) in frame.labels {
            assert!(
                !rects_overlap(
                    left,
                    top,
                    label_w,
                    label_h,
                    legend_x,
                    legend_y,
                    super::RADAR_LEGEND_W,
                    super::RADAR_LEGEND_H,
                ),
                "legend overlaps a label"
            );
        }
    }

    fn rect_clearance(left: f32, top: f32, w: f32, h: f32, px: f32, py: f32) -> f32 {
        let dx = if px < left {
            left - px
        } else if px > left + w {
            px - (left + w)
        } else {
            0.0
        };
        let dy = if py < top {
            top - py
        } else if py > top + h {
            py - (top + h)
        } else {
            0.0
        };
        (dx * dx + dy * dy).sqrt()
    }

    fn rects_overlap(
        ax: f32,
        ay: f32,
        aw: f32,
        ah: f32,
        bx: f32,
        by: f32,
        bw: f32,
        bh: f32,
    ) -> bool {
        ax < bx + bw - 1.0 && ax + aw > bx + 1.0 && ay < by + bh - 1.0 && ay + ah > by + 1.0
    }
}
