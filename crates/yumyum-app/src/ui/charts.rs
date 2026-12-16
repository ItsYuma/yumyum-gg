//! GPU-accelerated vector charts rendered with GPUI's `canvas` + `PathBuilder`.

use std::f32::consts::{PI, TAU};
use std::path::PathBuf;

use gpui::{
    AnyElement, ObjectFit, PathBuilder, Rgba, canvas, div, img, point, prelude::*, px, rgb,
};
use yumyum_core::{
    GoldDiffPoint, LpSnapshot, MatchSummary, QueueType, RankedEntry, compute_kda_ratio,
};

use crate::theme;
use crate::ui::shadcn;
use crate::ui::t;

/// Computes normalized `win_ratio` in `[0.0, 1.0]` for the win-rate donut.
pub fn donut_win_ratio(wins: u32, losses: u32) -> f32 {
    let total = wins.saturating_add(losses);
    if total == 0 {
        0.0
    } else {
        (wins as f32 / total as f32).clamp(0.0, 1.0)
    }
}

/// Renders a GPU-drawn circular Win/Loss donut chart.
pub fn winrate_donut_chart(wins: u32, losses: u32, size: f32) -> AnyElement {
    let total = wins.saturating_add(losses);
    let ratio = donut_win_ratio(wins, losses);

    let bg_ring = if total == 0 {
        theme::accent()
    } else {
        theme::profile_loss()
    };
    let fg_ring = theme::profile_win();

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
                    let stroke_w = (w.min(h) * 0.125).clamp(5.0, 9.0);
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
    div()
        .w(px(width))
        .h(px(height))
        .flex_shrink_0()
        .child(trend_sparkline_canvas(
            values, baseline, line_color, fill_color,
        ))
        .into_any_element()
}

/// Renders a flex-filling GPU-drawn sparkline chart (`w_full` × fixed `height`).
pub fn trend_sparkline_chart_fill(
    values: Vec<(f32, bool)>,
    baseline: Option<f32>,
    line_color: Rgba,
    fill_color: Rgba,
    height: f32,
) -> AnyElement {
    div()
        .w_full()
        .h(px(height))
        .child(trend_sparkline_canvas(
            values, baseline, line_color, fill_color,
        ))
        .into_any_element()
}

fn trend_sparkline_canvas(
    values: Vec<(f32, bool)>,
    baseline: Option<f32>,
    line_color: Rgba,
    fill_color: Rgba,
) -> AnyElement {
    let p = theme::palette();
    let baseline_color = theme::with_alpha(p.border, 0.9);
    let win_dot = theme::profile_win();
    let loss_dot = theme::profile_loss();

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

                let mut line = PathBuilder::stroke(px(1.5));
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

            let dot_r = 2.0;
            let dot_segs = 12usize;
            for &(x, y, is_win) in &points {
                let cx = ox + x;
                let cy = oy + y;
                let mut dot = PathBuilder::fill();
                for s in 0..dot_segs {
                    let angle = TAU * (s as f32 / dot_segs as f32);
                    let pt = point(px(cx + dot_r * angle.cos()), px(cy + dot_r * angle.sin()));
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
    .size_full()
    .into_any_element()
}

const DETAIL_CHART_PAD: f32 = 8.0;

/// Compact win-rate sparkline for a tier-list row. `win_rates` are percents.
///
/// A dashed line marks 50%. The stroke is green when the series rises by more
/// than 0.25 points, or when the only point is at least 51.5%. It is red when
/// the series falls by more than 0.25, or when the only point is below 48.5%.
#[allow(dead_code)]
pub fn patch_trend_sparkline(win_rates: Vec<f32>, width: f32, height: f32) -> AnyElement {
    let width = finite_extent(width);
    let height = finite_extent(height);
    let line = patch_trend_color(&win_rates);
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
                    if w <= 2.0 || h <= 2.0 {
                        return;
                    }
                    paint_rate_series(
                        window,
                        PlotBounds {
                            origin_x: f32::from(bounds.origin.x),
                            origin_y: f32::from(bounds.origin.y),
                            width: w,
                            height: h,
                        },
                        &win_rates,
                        Some(50.0),
                        SeriesStyle {
                            line,
                            fill: with_opacity(line, 0.2),
                            pad: (h.min(w) * 0.16).clamp(1.5, 4.0),
                            smooth: false,
                            dot_radius: 2.2,
                            stroke: 1.6,
                        },
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Full-width patch chart for the champion detail page.
///
/// `points` are `(patch label, value)` from oldest to newest. `height` is the
/// plot, not the header or the patch labels underneath it.
#[allow(dead_code, clippy::too_many_arguments)]
pub fn patch_trend_detail_chart(
    title: &str,
    points: Vec<(String, f32)>,
    baseline: Option<f32>,
    unit: &str,
    line_color: Rgba,
    fill_color: Rgba,
    height: f32,
) -> AnyElement {
    let values: Vec<f32> = points.iter().map(|(_, value)| *value).collect();
    let labels: Vec<String> = points.iter().map(|(label, _)| label.clone()).collect();
    let latest = values.last().copied().filter(|value| value.is_finite());
    let delta = latest_delta(&values);
    let title = title.to_string();
    let unit = unit.to_string();
    let style = SeriesStyle {
        line: line_color,
        fill: fill_color,
        pad: DETAIL_CHART_PAD,
        smooth: true,
        dot_radius: 3.25,
        stroke: 2.0,
    };

    let mut column = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(detail_chart_header(&title, latest, delta, &unit))
        .child(
            div().w_full().h(px(finite_extent(height))).child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let w = f32::from(bounds.size.width);
                        let h = f32::from(bounds.size.height);
                        if w <= 2.0 || h <= 2.0 {
                            return;
                        }
                        paint_rate_series(
                            window,
                            PlotBounds {
                                origin_x: f32::from(bounds.origin.x),
                                origin_y: f32::from(bounds.origin.y),
                                width: w,
                                height: h,
                            },
                            &values,
                            baseline,
                            style,
                        );
                    },
                )
                .size_full(),
            ),
        );
    if !labels.is_empty() {
        column = column.child(detail_axis(&labels));
    }
    column.into_any_element()
}

/// Horizontal matchup bar around a 50% tick.
///
/// Win rates of at least 50% fill green to the right of center. Lower rates
/// fill red to the left. `win_rate_pct` is a percent.
#[allow(dead_code)]
pub fn matchup_winrate_bar(win_rate_pct: f32) -> AnyElement {
    let (deficit, surplus) = matchup_bar_spans(win_rate_pct);
    div()
        .w_full()
        .h(px(8.))
        .rounded(px(999.))
        .overflow_hidden()
        .flex()
        .bg(theme::secondary())
        .child(center_anchored_half(deficit, theme::red_chaos(), false))
        .child(
            div()
                .w(px(1.))
                .h_full()
                .flex_shrink_0()
                .bg(theme::foreground()),
        )
        .child(center_anchored_half(surplus, theme::green_win(), true))
        .into_any_element()
}

fn patch_trend_color(win_rates: &[f32]) -> Rgba {
    let (Some(&first), Some(&last)) = (win_rates.first(), win_rates.last()) else {
        return theme::blue_order();
    };
    if !first.is_finite() || !last.is_finite() {
        return theme::blue_order();
    }
    if win_rates.len() == 1 {
        if first >= 51.5 {
            theme::green_win()
        } else if first < 48.5 {
            theme::red_chaos()
        } else {
            theme::blue_order()
        }
    } else if last > first + 0.25 {
        theme::green_win()
    } else if last < first - 0.25 {
        theme::red_chaos()
    } else {
        theme::blue_order()
    }
}

/// Left-of-center and right-of-center spans, each in `0..=50`.
fn matchup_bar_spans(win_rate_pct: f32) -> (f32, f32) {
    let win_rate = if win_rate_pct.is_finite() {
        win_rate_pct.clamp(0.0, 100.0)
    } else {
        50.0
    };
    ((50.0 - win_rate).max(0.0), (win_rate - 50.0).max(0.0))
}

fn center_anchored_half(amount: f32, color: Rgba, fill_starts_at_center: bool) -> AnyElement {
    let empty = (50.0 - amount).max(0.01);
    let mut track = div().flex_1().h_full().flex();
    let spacer = div().h_full().flex_grow(empty);
    if fill_starts_at_center {
        if amount > 0.0 {
            track = track.child(div().h_full().flex_grow(amount).bg(color));
        }
        track = track.child(spacer);
    } else {
        track = track.child(spacer);
        if amount > 0.0 {
            track = track.child(div().h_full().flex_grow(amount).bg(color));
        }
    }
    track.into_any_element()
}

fn detail_chart_header(
    title: &str,
    latest: Option<f32>,
    delta: Option<f32>,
    unit: &str,
) -> AnyElement {
    let latest_text = match latest {
        Some(value) => format_stat(value, unit),
        None => "—".to_string(),
    };
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_sm()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t(title.to_string())),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .flex_shrink_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme::foreground())
                        .child(t(latest_text)),
                )
                .when_some(delta, |row, delta| row.child(delta_badge(delta, unit))),
        )
        .into_any_element()
}

fn delta_badge(delta: f32, unit: &str) -> AnyElement {
    let shown = rounded_tenth(delta);
    let (bg, fg, border) = if shown > 0.0 {
        let hex = theme::palette().positive;
        (
            theme::with_alpha(hex, 0.12),
            theme::green_win(),
            theme::with_alpha(hex, 0.28),
        )
    } else if shown < 0.0 {
        let hex = theme::red_chaos_hex();
        (
            theme::with_alpha(hex, 0.12),
            theme::red_chaos(),
            theme::with_alpha(hex, 0.28),
        )
    } else {
        (theme::secondary(), theme::muted_fg(), theme::border())
    };
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(999.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_size(px(11.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(fg)
        .child(t(format_signed_value(shown, unit)))
        .into_any_element()
}

fn detail_axis(labels: &[String]) -> AnyElement {
    let mut row = div()
        .w_full()
        .px(px(DETAIL_CHART_PAD))
        .flex()
        .items_center()
        .text_size(px(10.))
        .text_color(theme::muted_fg());
    if labels.len() <= 1 {
        row = row.justify_center();
    } else {
        row = row.justify_between();
    }
    for label in labels {
        row = row.child(div().child(t(label.clone())));
    }
    row.into_any_element()
}

fn format_stat(value: f32, unit: &str) -> String {
    format!("{:.1}{unit}", rounded_tenth(value))
}

fn format_signed_value(value: f32, unit: &str) -> String {
    let value = rounded_tenth(value);
    if value > 0.0 {
        format!("+{value:.1}{unit}")
    } else if value < 0.0 {
        format!("{value:.1}{unit}")
    } else {
        format!("0.0{unit}")
    }
}

fn rounded_tenth(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

fn latest_delta(values: &[f32]) -> Option<f32> {
    if values.len() < 2 {
        return None;
    }
    let latest = values[values.len() - 1];
    let previous = values[values.len() - 2];
    if latest.is_finite() && previous.is_finite() {
        Some(latest - previous)
    } else {
        None
    }
}

fn finite_extent(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn with_opacity(color: Rgba, opacity: f32) -> Rgba {
    let mut color = color;
    color.a = opacity.clamp(0.0, 1.0);
    color
}

#[derive(Clone, Copy)]
struct SeriesStyle {
    line: Rgba,
    fill: Rgba,
    pad: f32,
    smooth: bool,
    dot_radius: f32,
    stroke: f32,
}

/// Circular score gauge with centered tabular number.
///
/// Sweep = `score / 100 * 360°` clockwise from 12 o'clock. Scores >= 85 use gold;
/// otherwise `color` (typically `theme::outcome_ink`).
pub fn score_ring(score: u32, size: f32, color: Rgba) -> AnyElement {
    let ratio = (score as f32 / 100.0).clamp(0.0, 1.0);
    let ring_col = if score >= 85 { theme::gold() } else { color };
    let track_col = theme::accent();
    let (font_size, weight) = if size >= 56.0 {
        (22.0, gpui::FontWeight::BOLD)
    } else {
        (13.0, gpui::FontWeight::SEMIBOLD)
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
                    let cx = f32::from(bounds.origin.x) + w * 0.5;
                    let cy = f32::from(bounds.origin.y) + h * 0.5;
                    let stroke_w = (w.min(h) * 0.09).clamp(2.8, 6.0);
                    let radius = (w.min(h) * 0.5 - stroke_w * 0.5 - 0.5).max(2.0);
                    let segs = 40usize;

                    let mut bg = PathBuilder::stroke(px(stroke_w));
                    for i in 0..=segs {
                        let angle = -PI * 0.5 + TAU * (i as f32 / segs as f32);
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
                        window.paint_path(path, track_col);
                    }

                    if ratio > 0.01 {
                        let arc_segs = ((segs as f32 * ratio).ceil() as usize).max(2);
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
                            window.paint_path(path, ring_col);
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
                .font_family(theme::mono())
                .text_size(px(font_size))
                .font_weight(weight)
                .text_color(theme::foreground())
                .child(t(score.to_string())),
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

pub const RANK_TIERS: [&str; 10] = [
    "IRON",
    "BRONZE",
    "SILVER",
    "GOLD",
    "PLATINUM",
    "EMERALD",
    "DIAMOND",
    "MASTER",
    "GRANDMASTER",
    "CHALLENGER",
];

/// Converts a tier, division, and LP into a continuous absolute LP value (400 LP per tier).
pub fn rank_to_abs_lp(tier: &str, division: &str, lp: i32) -> Option<i32> {
    let base = match tier.trim().to_ascii_uppercase().as_str() {
        "IRON" => 0,
        "BRONZE" => 400,
        "SILVER" => 800,
        "GOLD" => 1200,
        "PLATINUM" => 1600,
        "EMERALD" => 2000,
        "DIAMOND" => 2400,
        "MASTER" | "GRANDMASTER" | "CHALLENGER" => return Some(2800 + lp.max(0)),
        _ => return None,
    };
    let div = match division.trim().to_ascii_uppercase().as_str() {
        "I" => 300,
        "II" => 200,
        "III" => 100,
        _ => 0,
    };
    Some(base + div + lp.clamp(0, 100))
}

/// Signature color for each League rank tier index (`0 = IRON` .. `9 = CHALLENGER`).
pub const fn tier_color_hex(tier_idx: usize) -> u32 {
    match tier_idx {
        0 => 0x78716C, // Iron
        1 => 0xC27849, // Bronze
        2 => 0x94A3B8, // Silver
        3 => 0xF5B942, // Gold
        4 => 0x38BDF8, // Platinum
        5 => 0x34D399, // Emerald
        6 => 0x60A5FA, // Diamond
        7 => 0xA855F7, // Master
        8 => 0xF43F5E, // Grandmaster
        _ => 0xFDE047, // Challenger
    }
}

fn tier_short_badge(tier_idx: usize) -> &'static str {
    match tier_idx {
        0 => "I",
        1 => "B",
        2 => "S",
        3 => "G",
        4 => "P",
        5 => "E",
        6 => "D",
        7 => "M",
        8 => "GM",
        _ => "C",
    }
}

fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// Returns a smooth tier-colored stroke color for any continuous absolute LP value.
fn abs_lp_stroke_color(abs_lp: f32) -> Rgba {
    let clamped = abs_lp.max(0.0);
    let tier_idx = ((clamped / 400.0).floor() as usize).min(RANK_TIERS.len() - 1);
    let within = clamped - (tier_idx as f32 * 400.0);
    let cur = rgb(tier_color_hex(tier_idx));
    if within > 340.0 && tier_idx + 1 < RANK_TIERS.len() {
        let next = rgb(tier_color_hex(tier_idx + 1));
        lerp_rgba(cur, next, (within - 340.0) / 60.0)
    } else {
        cur
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LpTimeframe {
    D7,
    D30,
    D90,
    Split,
}

impl LpTimeframe {
    pub const ALL: [Self; 4] = [Self::D7, Self::D30, Self::D90, Self::Split];

    pub const fn label(self) -> &'static str {
        match self {
            Self::D7 => "7D",
            Self::D30 => "30D",
            Self::D90 => "90D",
            Self::Split => "Split",
        }
    }

    pub const fn window_secs(self) -> Option<i64> {
        match self {
            Self::D7 => Some(7 * 86_400),
            Self::D30 => Some(30 * 86_400),
            Self::D90 => Some(90 * 86_400),
            Self::Split => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DivisionMarker {
    pub tier_idx: usize,
    pub tier_name: &'static str,
    pub short_label: String,
    pub abs_lp: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LpYAxis {
    pub min_lp: f32,
    pub max_lp: f32,
    /// Ordered highest → lowest (2–3 markers).
    pub markers: Vec<DivisionMarker>,
}

/// Default LP History timeframe: `90D` when `> 30d` of history exists, else `30D`.
pub fn default_lp_timeframe(points: &[RankLpPoint]) -> LpTimeframe {
    if let (Some(first), Some(last)) = (points.first(), points.last())
        && first.epoch_secs > 0
        && last.epoch_secs > first.epoch_secs
        && last.epoch_secs - first.epoch_secs > 30 * 86_400
    {
        return LpTimeframe::D90;
    }
    LpTimeframe::D30
}

/// Filters chronological LP points to the selected timeframe window, keeping one
/// anchor point at/before the cutoff when available so curves span cleanly.
pub fn filter_lp_points_by_timeframe(
    points: &[RankLpPoint],
    timeframe: LpTimeframe,
) -> Vec<RankLpPoint> {
    let Some(window_secs) = timeframe.window_secs() else {
        return points.to_vec();
    };
    let Some(latest) = points.last() else {
        return Vec::new();
    };
    if latest.epoch_secs <= 0 {
        return points.to_vec();
    }
    let cutoff = latest.epoch_secs - window_secs;
    let first_inside = points
        .iter()
        .position(|pt| pt.epoch_secs >= cutoff)
        .unwrap_or(points.len().saturating_sub(1));
    let start = first_inside.saturating_sub(1);
    let filtered = points[start..].to_vec();
    if filtered.len() < 2 && points.len() >= 2 {
        points[points.len() - 2..].to_vec()
    } else {
        filtered
    }
}

/// Net LP delta across a filtered chronological slice.
pub fn series_net_delta(points: &[RankLpPoint]) -> Option<i32> {
    if points.len() < 2 {
        return None;
    }
    let first = points.first()?;
    let last = points.last()?;
    Some((last.abs_lp - first.abs_lp).round() as i32)
}

/// Converts a continuous absolute LP value into `(tier_idx, tier_name, short_badge)`
/// such as `(5, "EMERALD", "E3")` or `(7, "MASTER", "M 100")`.
pub fn abs_lp_to_division(abs_lp: f32) -> (usize, &'static str, String) {
    let lp = abs_lp.max(0.0).round() as i32;
    if lp >= 2800 {
        let apex_lp = lp - 2800;
        let label = if apex_lp == 0 {
            "M".to_string()
        } else {
            format!("M {apex_lp}")
        };
        return (7, RANK_TIERS[7], label);
    }
    let tier_idx = ((lp / 400) as usize).min(6);
    let rem = lp % 400;
    let div_num = match rem / 100 {
        3 => "1",
        2 => "2",
        1 => "3",
        _ => "4",
    };
    (
        tier_idx,
        RANK_TIERS[tier_idx],
        format!("{}{}", tier_short_badge(tier_idx), div_num),
    )
}

/// Formats an absolute LP value into a full human-readable rank string
/// (e.g. `"Emerald III 64 LP"`, `"Master 120 LP"`).
pub fn format_abs_lp_rank(abs_lp: f32) -> String {
    let lp = abs_lp.max(0.0).round() as i32;
    if lp >= 2800 {
        return format!("Master {} LP", lp - 2800);
    }
    let tier_idx = ((lp / 400) as usize).min(6);
    let tier_title = match tier_idx {
        0 => "Iron",
        1 => "Bronze",
        2 => "Silver",
        3 => "Gold",
        4 => "Platinum",
        5 => "Emerald",
        _ => "Diamond",
    };
    let rem = lp % 400;
    let (div_roman, div_lp) = match rem / 100 {
        3 => ("I", rem - 300),
        2 => ("II", rem - 200),
        1 => ("III", rem - 100),
        _ => ("IV", rem),
    };
    format!("{tier_title} {div_roman} {div_lp} LP")
}

/// Auto-zooms the Y-axis around the active window's LP range (`±50 LP` padded
/// to `100 LP` division boundaries, or `±100 LP` centered when all points match)
/// and selects 2–3 relevant division/tier markers.
pub fn compute_lp_y_axis(points: &[RankLpPoint]) -> LpYAxis {
    let (data_min, data_max) = if points.is_empty() {
        (1200.0_f32, 1400.0_f32)
    } else {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for pt in points {
            if pt.abs_lp.is_finite() {
                lo = lo.min(pt.abs_lp);
                hi = hi.max(pt.abs_lp);
            }
        }
        if !lo.is_finite() || !hi.is_finite() {
            (1200.0, 1400.0)
        } else {
            (lo, hi)
        }
    };

    let (min_lp, max_lp) = if (data_max - data_min).abs() < 1.0 {
        let center = data_min.max(0.0);
        let lo = (center - 100.0).max(0.0);
        (lo, lo + 200.0)
    } else {
        let lo = (((data_min - 50.0).max(0.0)) / 100.0).floor() * 100.0;
        let hi = (((data_max + 50.0) / 100.0).ceil() * 100.0).max(lo + 200.0);
        (lo, hi)
    };

    let span = max_lp - min_lp;
    let raw_boundaries: Vec<f32> = {
        let step = if span <= 300.0 {
            100.0
        } else if span <= 600.0 {
            200.0
        } else {
            400.0
        };
        let first = (min_lp / step).ceil() * step;
        let mut out = Vec::new();
        let mut cur = first;
        while cur <= max_lp + 0.5 {
            out.push(cur);
            cur += step;
        }
        out
    };

    // Select 2–3 evenly spaced division markers (ordered highest -> lowest)
    let chosen_lps: Vec<f32> = if raw_boundaries.len() <= 3 {
        raw_boundaries
    } else {
        let last = raw_boundaries.len() - 1;
        vec![
            raw_boundaries[0],
            raw_boundaries[last / 2],
            raw_boundaries[last],
        ]
    };

    let markers = chosen_lps
        .into_iter()
        .rev()
        .map(|abs_lp| {
            let (tier_idx, tier_name, short_label) = abs_lp_to_division(abs_lp);
            DivisionMarker {
                tier_idx,
                tier_name,
                short_label,
                abs_lp,
            }
        })
        .collect();

    LpYAxis {
        min_lp,
        max_lp,
        markers,
    }
}

/// Formats a Unix timestamp (seconds) as `"Today"` or `"Mon DD"` (e.g. `"Nov 28"`).
pub fn format_epoch_short_date(epoch_secs: i64, now_epoch_secs: i64) -> String {
    if epoch_secs <= 0 {
        return "—".to_string();
    }
    if now_epoch_secs > 0 && (now_epoch_secs - epoch_secs).abs() < 18 * 3600 {
        return "Today".to_string();
    }
    let days = epoch_secs.div_euclid(86_400);
    let (_, month, day) = civil_from_days(days);
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mon = MONTHS[(month.saturating_sub(1) as usize).min(11)];
    format!("{mon} {day}")
}

/// Howard Hinnant's civil-from-days algorithm (Gregorian calendar).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = y + i64::from(m <= 2);
    (year, m, d)
}

/// Computes 3–4 evenly spaced bottom X-axis date ticks aligned to plot bounds.
pub fn compute_lp_date_ticks(points: &[RankLpPoint], now_epoch_secs: i64) -> Vec<String> {
    if points.is_empty() {
        return Vec::new();
    }
    let has_ts = points.iter().any(|pt| pt.epoch_secs > 0);
    if !has_ts {
        return Vec::new();
    }
    let n = points.len();
    let tick_count = if n >= 4 { 4 } else { n.max(2) };
    let mut ticks = Vec::with_capacity(tick_count);
    for i in 0..tick_count {
        let idx = if tick_count == 1 {
            0
        } else {
            ((i * (n - 1)) as f32 / (tick_count - 1) as f32).round() as usize
        }
        .min(n - 1);
        ticks.push(format_epoch_short_date(
            points[idx].epoch_secs,
            now_epoch_secs,
        ));
    }
    ticks
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RankLpPoint {
    pub abs_lp: f32,
    pub epoch_secs: i64,
}

#[derive(Debug, Clone)]
pub struct RankProgressionSeries {
    pub points: Vec<RankLpPoint>,
    #[allow(dead_code)]
    pub delta_30d: Option<i32>,
    #[allow(dead_code)]
    pub delta_7d: Option<i32>,
    /// `(tier_idx, tier_name, abs_lp_boundary)` ordered highest → lowest.
    #[allow(dead_code)]
    pub tier_bands: Vec<(usize, &'static str, f32)>,
    #[allow(dead_code)]
    pub min_lp: f32,
    #[allow(dead_code)]
    pub max_lp: f32,
}

fn window_lp_delta(points: &[RankLpPoint], window_secs: i64) -> Option<i32> {
    if points.len() < 2 {
        return None;
    }
    let latest = points.last()?;
    if latest.epoch_secs <= 0 {
        let first = points.first()?;
        return Some((latest.abs_lp - first.abs_lp).round() as i32);
    }
    let cutoff = latest.epoch_secs - window_secs;
    // Prefer the latest snapshot at/before the cutoff, otherwise the earliest snapshot inside the window.
    let anchor = points
        .iter()
        .rev()
        .find(|pt| pt.epoch_secs <= cutoff)
        .or_else(|| points.iter().find(|pt| pt.epoch_secs >= cutoff))?;
    if std::ptr::eq(anchor, latest) {
        return None;
    }
    Some((latest.abs_lp - anchor.abs_lp).round() as i32)
}

/// Builds a continuous rank/LP progression series (oldest → newest) with 30d/7d deltas
/// and surrounding rank tier bands for Y-axis emblems and dashed guide lines.
pub fn compute_rank_progression(
    matches: &[MatchSummary],
    history: &[LpSnapshot],
    current_rank: Option<&RankedEntry>,
    queue: QueueType,
) -> RankProgressionSeries {
    let extract_history = |q: QueueType| -> Vec<RankLpPoint> {
        history
            .iter()
            .filter(|row| row.queue_id == q.queue_id())
            .rev()
            .filter_map(|row| {
                let abs = rank_to_abs_lp(&row.tier, &row.division, row.lp)?;
                Some(RankLpPoint {
                    abs_lp: abs as f32,
                    epoch_secs: row.recorded_at_epoch,
                })
            })
            .collect()
    };

    let mut points = extract_history(queue);
    if points.len() < 2 && queue == QueueType::RankedSolo {
        let flex_pts = extract_history(QueueType::RankedFlex);
        if flex_pts.len() >= 2 {
            points = flex_pts;
        }
    }

    // Fallback: reconstruct backwards from current rank + match LP deltas when snapshot history is short.
    if points.len() < 2
        && let Some(rank) = current_rank
        && let Some(curr_abs) = rank_to_abs_lp(&rank.tier, &rank.division, rank.lp)
    {
        let ranked_deltas: Vec<(i32, i64)> = matches
            .iter()
            .filter(|m| {
                matches!(m.queue, QueueType::RankedSolo | QueueType::RankedFlex) && !m.is_remake
            })
            .filter_map(|m| {
                let d = m.lp_delta.filter(|&v| v != 0)?;
                Some((d, m.creation_epoch_ms / 1000))
            })
            .collect();

        if !ranked_deltas.is_empty() {
            let mut running = curr_abs;
            let mut rev_pts = Vec::with_capacity(ranked_deltas.len() + 1);
            let latest_epoch = ranked_deltas.first().map(|(_, ts)| *ts).unwrap_or(0);
            rev_pts.push(RankLpPoint {
                abs_lp: running as f32,
                epoch_secs: latest_epoch,
            });
            for (delta, ts) in ranked_deltas {
                running = (running - delta).max(0);
                rev_pts.push(RankLpPoint {
                    abs_lp: running as f32,
                    epoch_secs: ts.saturating_sub(1800),
                });
            }
            rev_pts.reverse();
            points = rev_pts;
        } else if points.is_empty() {
            points.push(RankLpPoint {
                abs_lp: curr_abs as f32,
                epoch_secs: 0,
            });
        }
    }

    let delta_30d = window_lp_delta(&points, 30 * 86_400);
    let delta_7d = window_lp_delta(&points, 7 * 86_400);

    let (data_min, data_max) = if points.is_empty() {
        (1200.0_f32, 2400.0_f32)
    } else {
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for pt in &points {
            lo = lo.min(pt.abs_lp);
            hi = hi.max(pt.abs_lp);
        }
        (lo, hi)
    };

    let min_tier = ((data_min / 400.0).floor() as i32).clamp(0, (RANK_TIERS.len() - 1) as i32);
    let max_tier = ((data_max / 400.0).floor() as i32).clamp(0, (RANK_TIERS.len() - 1) as i32);

    // Frame at least 4 rank tiers (1 above and 1 below when possible), matching DPM's rank ladder.
    let mut low_tier = (min_tier - 1).max(0);
    let mut high_tier = (max_tier + 1).min((RANK_TIERS.len() - 1) as i32);
    while high_tier - low_tier < 3 {
        if high_tier + 1 < RANK_TIERS.len() as i32 {
            high_tier += 1;
        } else if low_tier > 0 {
            low_tier -= 1;
        } else {
            break;
        }
    }

    let tier_bands: Vec<(usize, &'static str, f32)> = (low_tier..=high_tier)
        .rev()
        .map(|idx| {
            let i = idx as usize;
            (i, RANK_TIERS[i], (i as f32) * 400.0)
        })
        .collect();

    let min_lp = (low_tier as f32) * 400.0 - 80.0;
    let max_lp = (high_tier as f32) * 400.0 + 120.0;

    RankProgressionSeries {
        points,
        delta_30d,
        delta_7d,
        tier_bands,
        min_lp,
        max_lp,
    }
}

/// Renders an auto-zoomed Rank & LP progression chart with 2–3 division markers,
/// horizontal dashed guide lines, bottom X-axis date ticks, translucent area fill,
/// smooth tier-colored curve, and interactive hover snapping with glowing dot + tooltip.
pub fn rank_progression_chart(
    points: Vec<RankLpPoint>,
    rank_icons: Vec<(usize, Option<PathBuf>)>,
    height: f32,
    hovered_idx: Option<usize>,
    now_epoch_secs: i64,
    on_hover: impl Fn(Option<usize>, &mut gpui::App) + Clone + 'static,
) -> AnyElement {
    let y_axis = compute_lp_y_axis(&points);
    let date_ticks = compute_lp_date_ticks(&points, now_epoch_secs);
    let dash_color = theme::border_subtle();

    let pad_y = 14.0_f32;
    let inner_h = (height - pad_y * 2.0).max(10.0);
    let min_lp = y_axis.min_lp;
    let max_lp = y_axis.max_lp;
    let span = (max_lp - min_lp).max(100.0);
    let lp_to_y = move |lp: f32| -> f32 {
        let norm = ((lp - min_lp) / span).clamp(0.0, 1.0);
        pad_y + inner_h * (1.0 - norm)
    };

    let marker_h = 16.0_f32;
    let y_axis_markers: Vec<AnyElement> = y_axis
        .markers
        .iter()
        .map(|marker| {
            let y = lp_to_y(marker.abs_lp);
            let top = (y - marker_h * 0.5).clamp(0.0, (height - marker_h).max(0.0));
            let icon_path = rank_icons
                .iter()
                .find(|(idx, _)| *idx == marker.tier_idx)
                .and_then(|(_, path)| path.clone());
            let tier_col = rgb(tier_color_hex(marker.tier_idx));
            let mut badge = div()
                .w(px(14.))
                .h(px(14.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center();
            if let Some(path) = icon_path {
                badge = badge.child(img(path).size_full().object_fit(ObjectFit::Contain));
            } else {
                badge = badge
                    .rounded(px(999.))
                    .bg(theme::with_alpha(tier_color_hex(marker.tier_idx), 0.18))
                    .border_1()
                    .border_color(theme::with_alpha(tier_color_hex(marker.tier_idx), 0.55))
                    .text_size(px(8.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(tier_col)
                    .child(t(tier_short_badge(marker.tier_idx)));
            }
            div()
                .absolute()
                .left(px(0.))
                .top(px(top))
                .h(px(marker_h))
                .flex()
                .items_center()
                .gap(px(4.))
                .child(badge)
                .child(
                    div()
                        .font_family(theme::mono())
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .text_color(theme::muted_fg())
                        .child(t(marker.short_label.clone())),
                )
                .into_any_element()
        })
        .collect();

    let tooltip_text = hovered_idx.and_then(|idx| {
        let pt = points.get(idx)?;
        let date = format_epoch_short_date(pt.epoch_secs, now_epoch_secs);
        let rank_str = format_abs_lp_rank(pt.abs_lp);
        let step_delta = if idx > 0 {
            let prev = points[idx - 1].abs_lp;
            let diff = (pt.abs_lp - prev).round() as i32;
            Some(diff)
        } else {
            None
        };
        Some((date, rank_str, step_delta))
    });

    let guide_lps: Vec<f32> = y_axis.markers.iter().map(|m| m.abs_lp).collect();
    let point_count = points.len();
    let points_for_canvas = points;

    let hit_strips: Vec<AnyElement> = (0..point_count)
        .map(|idx| {
            let cb = on_hover.clone();
            div()
                .id(("lp-hit", idx))
                .flex_1()
                .h_full()
                .on_hover(move |hovered, _, cx| {
                    if *hovered {
                        cb(Some(idx), cx);
                    }
                })
                .into_any_element()
        })
        .collect();

    let on_leave = on_hover;
    let plot_area = div()
        .id("lp-plot-area")
        .relative()
        .flex_1()
        .min_w(px(0.))
        .h(px(height))
        .on_hover(move |hovered, _, cx| {
            if !*hovered {
                on_leave(None, cx);
            }
        })
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    if w <= 8.0 || h <= 8.0 {
                        return;
                    }
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let pad_x = 6.0_f32;
                    let inner_w = (w - pad_x * 2.0).max(4.0);
                    let chart_inner_h = (h - pad_y * 2.0).max(10.0);
                    let to_y = |lp: f32| -> f32 {
                        let norm = ((lp - min_lp) / span).clamp(0.0, 1.0);
                        oy + pad_y + chart_inner_h * (1.0 - norm)
                    };

                    // Horizontal dashed division guide lines
                    for &boundary in &guide_lps {
                        let y = to_y(boundary);
                        paint_dashed_hline(
                            window,
                            ox + pad_x,
                            ox + w - pad_x,
                            y,
                            4.0,
                            5.0,
                            dash_color,
                        );
                    }

                    if points_for_canvas.is_empty() {
                        return;
                    }

                    if points_for_canvas.len() == 1 {
                        let cx = ox + pad_x + inner_w * 0.5;
                        let cy = to_y(points_for_canvas[0].abs_lp);
                        let col = abs_lp_stroke_color(points_for_canvas[0].abs_lp);
                        paint_circle(window, cx, cy, 4.0, col);
                        return;
                    }

                    // Map points to screen coordinates and build a smooth Catmull-Rom curve.
                    let count = points_for_canvas.len();
                    let raw: Vec<(f32, f32, f32)> = points_for_canvas
                        .iter()
                        .enumerate()
                        .map(|(i, pt)| {
                            let x = ox + pad_x + inner_w * (i as f32 / (count - 1) as f32);
                            let y = to_y(pt.abs_lp);
                            (x, y, pt.abs_lp)
                        })
                        .collect();

                    let steps = 6usize;
                    let mut smooth: Vec<(f32, f32, f32)> =
                        Vec::with_capacity((count - 1) * steps + 1);
                    for i in 0..count - 1 {
                        let p0 = if i == 0 { raw[0] } else { raw[i - 1] };
                        let p1 = raw[i];
                        let p2 = raw[i + 1];
                        let p3 = if i + 2 < count {
                            raw[i + 2]
                        } else {
                            raw[count - 1]
                        };
                        let y_lo = p1.1.min(p2.1);
                        let y_hi = p1.1.max(p2.1);
                        for s in 0..steps {
                            let t = s as f32 / steps as f32;
                            let x = p1.0 + (p2.0 - p1.0) * t;
                            let y = catmull_rom(p0.1, p1.1, p2.1, p3.1, t)
                                .clamp(y_lo - 4.0, y_hi + 4.0);
                            let lp = p1.2 + (p2.2 - p1.2) * t;
                            smooth.push((x, y, lp));
                        }
                    }
                    if let Some(&last) = raw.last() {
                        smooth.push(last);
                    }

                    // Flat 14% translucent fill underneath the curve
                    let bottom_y = oy + h - pad_y * 0.5;
                    let line_col = smooth
                        .last()
                        .map(|&(_, _, lp)| abs_lp_stroke_color(lp))
                        .unwrap_or_else(theme::green_win);
                    let fill_col = with_opacity(line_col, 0.14);
                    let mut area = PathBuilder::fill();
                    area.move_to(point(px(smooth[0].0), px(bottom_y)));
                    for &(x, y, _) in &smooth {
                        area.line_to(point(px(x), px(y)));
                    }
                    if let Some(&(last_x, _, _)) = smooth.last() {
                        area.line_to(point(px(last_x), px(bottom_y)));
                    }
                    area.close();
                    if let Ok(path) = area.build() {
                        window.paint_path(path, fill_col);
                    }

                    // Multi-colored tier-gradient stroke
                    for seg in smooth.windows(2) {
                        let (x0, y0, lp0) = seg[0];
                        let (x1, y1, lp1) = seg[1];
                        let col = abs_lp_stroke_color((lp0 + lp1) * 0.5);
                        let mut stroke = PathBuilder::stroke(px(2.2));
                        stroke.move_to(point(px(x0), px(y0)));
                        stroke.line_to(point(px(x1), px(y1)));
                        if let Ok(path) = stroke.build() {
                            window.paint_path(path, col);
                        }
                    }

                    // Hovered point: 6px glowing indicator + subtle vertical hairline
                    if let Some(idx) = hovered_idx
                        && let Some(&(hx, hy, hlp)) = raw.get(idx)
                    {
                        let col = abs_lp_stroke_color(hlp);
                        let mut guide = PathBuilder::stroke(px(1.0));
                        guide.move_to(point(px(hx), px(oy + pad_y * 0.5)));
                        guide.line_to(point(px(hx), px(bottom_y)));
                        if let Ok(path) = guide.build() {
                            window.paint_path(path, with_opacity(col, 0.35));
                        }
                        paint_circle(window, hx, hy, 6.5, with_opacity(col, 0.28));
                        paint_circle(window, hx, hy, 3.0, col);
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
                .items_stretch()
                .children(hit_strips),
        )
        .when_some(tooltip_text, |plot, (date, rank_str, step_delta)| {
            plot.child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(6.))
                    .px(px(8.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .bg(theme::secondary())
                    .border_1()
                    .border_color(theme::border())
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(10.))
                    .child(div().text_color(theme::muted_fg()).child(t(date)))
                    .child(div().text_color(theme::subtle_fg()).child(t("·")))
                    .child(
                        div()
                            .font_family(theme::mono())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::foreground())
                            .child(t(rank_str)),
                    )
                    .when_some(step_delta, |pill, diff| {
                        let col = theme::signed_delta_color(diff);
                        pill.child(div().text_color(theme::subtle_fg()).child(t("·")))
                            .child(
                                div()
                                    .font_family(theme::mono())
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(col)
                                    .child(t(format!("{diff:+} LP"))),
                            )
                    }),
            )
        });

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .w_full()
                .h(px(height))
                .flex()
                .items_stretch()
                .gap(px(6.))
                .child(
                    div()
                        .relative()
                        .w(px(42.))
                        .h(px(height))
                        .flex_shrink_0()
                        .children(y_axis_markers),
                )
                .child(plot_area),
        )
        .when(!date_ticks.is_empty(), |col| {
            col.child(
                div()
                    .w_full()
                    .pl(px(48.))
                    .pr(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(10.))
                    .text_color(theme::muted_fg())
                    .children(date_ticks.into_iter().map(|tick| div().child(t(tick)))),
            )
        })
        .into_any_element()
}

fn catmull_rom(p0: f32, p1: f32, p2: f32, p3: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

fn smooth_curve(points: &[(f32, f32)]) -> Vec<(f32, f32)> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let steps = 8usize;
    let count = points.len();
    let mut smooth = Vec::with_capacity((count - 1) * steps + 1);
    for index in 0..count - 1 {
        let p0 = if index == 0 {
            points[0]
        } else {
            points[index - 1]
        };
        let p1 = points[index];
        let p2 = points[index + 1];
        let p3 = if index + 2 < count {
            points[index + 2]
        } else {
            points[count - 1]
        };
        let y_lo = p1.1.min(p2.1);
        let y_hi = p1.1.max(p2.1);
        for step in 0..steps {
            let t = step as f32 / steps as f32;
            let x = p1.0 + (p2.0 - p1.0) * t;
            let y = catmull_rom(p0.1, p1.1, p2.1, p3.1, t).clamp(y_lo - 3.0, y_hi + 3.0);
            smooth.push((x, y));
        }
    }
    if let Some(&last) = points.last() {
        smooth.push(last);
    }
    smooth
}

struct PlotBounds {
    origin_x: f32,
    origin_y: f32,
    width: f32,
    height: f32,
}

fn paint_rate_series(
    window: &mut gpui::Window,
    plot: PlotBounds,
    values: &[f32],
    baseline: Option<f32>,
    style: SeriesStyle,
) {
    let PlotBounds {
        origin_x,
        origin_y,
        width,
        height,
    } = plot;
    let series: Vec<(f32, bool)> = values.iter().copied().map(|value| (value, false)).collect();
    let (points, base_y) = normalize_series(&series, baseline, width, height, style.pad);
    let plot: Vec<(f32, f32)> = points.iter().map(|(x, y, _)| (*x, *y)).collect();
    let curve = if style.smooth {
        smooth_curve(&plot)
    } else {
        plot.clone()
    };

    if curve.len() >= 2 {
        let bottom = height - style.pad;
        let mut area = PathBuilder::fill();
        area.move_to(point(px(origin_x + curve[0].0), px(origin_y + bottom)));
        for &(x, y) in &curve {
            area.line_to(point(px(origin_x + x), px(origin_y + y)));
        }
        if let Some(&(last_x, _)) = curve.last() {
            area.line_to(point(px(origin_x + last_x), px(origin_y + bottom)));
        }
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(path, style.fill);
        }
    }

    if let Some(y_baseline) = base_y {
        paint_dashed_hline(
            window,
            origin_x + style.pad,
            origin_x + width - style.pad,
            origin_y + y_baseline,
            3.0,
            3.0,
            theme::with_alpha(theme::palette().border, 0.55),
        );
    }

    if curve.len() >= 2 {
        let mut line = PathBuilder::stroke(px(style.stroke));
        for (index, &(x, y)) in curve.iter().enumerate() {
            let point = point(px(origin_x + x), px(origin_y + y));
            if index == 0 {
                line.move_to(point);
            } else {
                line.line_to(point);
            }
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, style.line);
        }
    }

    for &(x, y) in &plot {
        paint_circle(
            window,
            origin_x + x,
            origin_y + y,
            style.dot_radius,
            style.line,
        );
    }
}

fn paint_dashed_hline(
    window: &mut gpui::Window,
    x_start: f32,
    x_end: f32,
    y: f32,
    dash: f32,
    gap: f32,
    color: Rgba,
) {
    let mut x = x_start;
    let step = (dash + gap).max(2.0);
    while x < x_end {
        let seg_end = (x + dash).min(x_end);
        let mut line = PathBuilder::stroke(px(1.0));
        line.move_to(point(px(x), px(y)));
        line.line_to(point(px(seg_end), px(y)));
        if let Ok(path) = line.build() {
            window.paint_path(path, color);
        }
        x += step;
    }
}

fn paint_circle(window: &mut gpui::Window, cx: f32, cy: f32, radius: f32, color: Rgba) {
    let segs = 12usize;
    let mut dot = PathBuilder::fill();
    for s in 0..segs {
        let angle = TAU * (s as f32 / segs as f32);
        let pt = point(px(cx + radius * angle.cos()), px(cy + radius * angle.sin()));
        if s == 0 {
            dot.move_to(pt);
        } else {
            dot.line_to(pt);
        }
    }
    dot.close();
    if let Ok(path) = dot.build() {
        window.paint_path(path, color);
    }
}

/// Finite share in `0..=1`. Non-finite values sit on the even ring before clamping.
fn unit_share(share: f32) -> f32 {
    (if share.is_finite() { share } else { 0.5 }).clamp(0.0, 1.0)
}

/// Vertex radius on DPM's 100×100 radar: `14 + 26 * share`.
pub fn radar_vertex_radius(share: f32) -> f32 {
    14.0 + 26.0 * unit_share(share)
}

/// Point in a 100×100 radar. Index 0 is the top axis.
pub fn radar_vertex(share: f32, index: usize, count: usize) -> (f32, f32) {
    let count = count.max(1) as f32;
    let radius = radar_vertex_radius(share);
    let angle = -PI * 0.5 + TAU * (index as f32 / count);
    (50.0 + radius * angle.cos(), 50.0 + radius * angle.sin())
}

const RADAR_LABEL_W: f32 = 64.0;
const RADAR_LABEL_H: f32 = 26.0;

struct RadarFrame {
    outer_w: f32,
    outer_h: f32,
    origin_x: f32,
    origin_y: f32,
    labels: Vec<(f32, f32)>,
}

/// Places each axis name outside the polygon and inside the widget bounds.
fn radar_frame(size: f32, count: usize) -> RadarFrame {
    let count = count.max(3);
    let margin = 1.0;
    let mut raw = Vec::with_capacity(count);
    for index in 0..count {
        let angle = -PI * 0.5 + TAU * (index as f32 / count as f32);
        let (cos, sin) = (angle.cos(), angle.sin());
        let reach = size * 0.42 + 4.0;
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
    let outer_h = labels_bottom + shift_y;
    RadarFrame {
        outer_w,
        outer_h,
        origin_x: shift_x,
        origin_y: shift_y,
        labels: raw
            .into_iter()
            .map(|(left, top)| (left + shift_x, top + shift_y))
            .collect(),
    }
}

/// Six-axis team radar. Each value is Blue's share of that axis, in `0..=1`.
pub fn draft_radar_chart(axes: Vec<(&'static str, f32)>, size: f32) -> AnyElement {
    let count = axes.len().max(3);
    let blue: Vec<f32> = axes.iter().map(|(_, share)| unit_share(*share)).collect();
    let red: Vec<f32> = blue.iter().copied().map(|share| 1.0 - share).collect();
    let grid = theme::with_alpha(theme::palette().border, 0.9);
    let blue_fill = theme::with_alpha(theme::blue_order_hex(), 0.24);
    let blue_stroke = theme::with_alpha(theme::blue_order_hex(), 0.95);
    let red_fill = theme::with_alpha(theme::red_chaos_hex(), 0.18);
    let red_stroke = theme::with_alpha(theme::red_chaos_hex(), 0.92);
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
                            paint_radar_polygon(
                                window, ox, oy, scale, &red, red_fill, red_stroke, false,
                            );
                            paint_radar_polygon(
                                window,
                                ox,
                                oy,
                                scale,
                                &blue,
                                blue_fill,
                                blue_stroke,
                                true,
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
                    let share = unit_share(*share);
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
                                .font_family(theme::mono())
                                .text_size(px(9.))
                                .line_height(px(11.))
                                .text_color(theme::text_muted())
                                .child(t(format!("{:.0}%", share * 100.0))),
                        )
                }),
        )
        .into_any_element()
}

/// Ally-versus-enemy win share bar with configurable height. Blue is always the local side.
pub fn win_probability_track_h(blue_share: f32, height: f32) -> AnyElement {
    let share = unit_share(blue_share);
    div()
        .h(px(height))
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

/// 10px ally-versus-enemy win share. Blue is always the local side.
pub fn win_probability_track(blue_share: f32) -> AnyElement {
    win_probability_track_h(blue_share, 10.0)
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

#[allow(clippy::too_many_arguments)]
fn paint_radar_polygon(
    window: &mut gpui::Window,
    ox: f32,
    oy: f32,
    scale: f32,
    shares: &[f32],
    fill: Rgba,
    stroke: Rgba,
    draw_dots: bool,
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
    if draw_dots {
        for (index, share) in shares.iter().enumerate() {
            let (x, y) = radar_vertex(*share, index, shares.len());
            let cx = ox + x * scale;
            let cy = oy + y * scale;
            paint_circle(window, cx, cy, 2.2, stroke);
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
    fn rank_progression_computes_30d_7d_deltas_and_surrounding_tier_bands() {
        let now = 1_765_400_000_i64;
        let day = 86_400_i64;
        let snap = |tier: &str, div: &str, lp: i32, ts: i64| LpSnapshot {
            puuid_or_key: "Yuma#EUW".into(),
            game_id: GameId::Lol,
            queue_id: QueueType::RankedSolo.queue_id(),
            tier: tier.into(),
            division: div.into(),
            lp,
            wins: 50,
            losses: 40,
            recorded_at_epoch: ts,
        };
        // Newest-first history: Emerald II 64 (2264), Platinum I 80 (1980) 7d ago, Gold I 40 (1540) 30d ago.
        let history = vec![
            snap("EMERALD", "II", 64, now),
            snap("PLATINUM", "I", 80, now - 7 * day),
            snap("GOLD", "I", 40, now - 30 * day),
        ];

        let series = compute_rank_progression(&[], &history, None, QueueType::RankedSolo);
        assert_eq!(series.points.len(), 3);
        assert_eq!(series.delta_30d, Some(2264 - 1540));
        assert_eq!(series.delta_7d, Some(2264 - 1980));
        assert!(series.tier_bands.len() >= 4);
        assert_eq!(series.tier_bands.first().unwrap().1, "DIAMOND");
        assert_eq!(series.tier_bands.last().unwrap().1, "SILVER");
    }

    #[test]
    fn rank_progression_falls_back_to_match_lp_deltas_from_current_rank() {
        let m_newest = test_match(QueueType::RankedSolo, true, false, 8, 2, 6, Some(24));
        let m_older = test_match(QueueType::RankedSolo, false, false, 2, 6, 4, Some(-18));
        let rank = RankedEntry {
            queue: QueueType::RankedSolo,
            tier: "EMERALD".into(),
            division: "II".into(),
            lp: 64,
            wins: 72,
            losses: 54,
        };

        let series = compute_rank_progression(
            &[m_newest, m_older],
            &[],
            Some(&rank),
            QueueType::RankedSolo,
        );
        assert_eq!(series.points.len(), 3);
        assert_eq!(series.points.first().unwrap().abs_lp, 2258.0);
        assert_eq!(series.points.last().unwrap().abs_lp, 2264.0);
        assert_eq!(series.delta_30d, Some(6));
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
    fn non_finite_shares_use_the_even_radius_without_reshaping() {
        assert!(
            (super::radar_vertex_radius(f32::NAN) - super::radar_vertex_radius(0.5)).abs() < 1e-4
        );
        assert!((super::radar_vertex_radius(f32::INFINITY) - 27.0).abs() < 1e-4);
        assert!((super::radar_vertex_radius(f32::NEG_INFINITY) - 27.0).abs() < 1e-4);
        assert!((super::radar_vertex_radius(-0.25) - 14.0).abs() < 1e-4);
        assert!((super::radar_vertex_radius(1.0) - 40.0).abs() < 1e-4);
        let _track = super::win_probability_track_h(f32::NAN, 8.0);
        let _radar = super::draft_radar_chart(
            vec![
                ("Early", f32::NAN),
                ("Mid", f32::INFINITY),
                ("Late", 0.4),
                ("Damage", 0.6),
                ("Frontline", -0.2),
                ("Synergy", 0.5),
            ],
            158.0,
        );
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
                        PxRect {
                            x: left,
                            y: top,
                            w: label_w,
                            h: label_h,
                        },
                        PxRect {
                            x: other_left,
                            y: other_top,
                            w: label_w,
                            h: label_h,
                        },
                    ),
                    "axis {index} overlaps axis {other}"
                );
            }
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

    struct PxRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    }

    fn rects_overlap(a: PxRect, b: PxRect) -> bool {
        a.x < b.x + b.w - 1.0
            && a.x + a.w > b.x + 1.0
            && a.y < b.y + b.h - 1.0
            && a.y + a.h > b.y + 1.0
    }

    #[test]
    fn patch_trend_color_tracks_direction_and_single_points() {
        assert_eq!(patch_trend_color(&[]), theme::blue_order());
        assert_eq!(patch_trend_color(&[51.5]), theme::green_win());
        assert_eq!(patch_trend_color(&[51.49]), theme::blue_order());
        assert_eq!(patch_trend_color(&[48.5]), theme::blue_order());
        assert_eq!(patch_trend_color(&[48.49]), theme::red_chaos());
        assert_eq!(patch_trend_color(&[50.0, 50.3]), theme::green_win());
        assert_eq!(patch_trend_color(&[50.0, 50.25]), theme::blue_order());
        assert_eq!(patch_trend_color(&[50.0, 49.7]), theme::red_chaos());
        assert_eq!(patch_trend_color(&[50.0, 49.75]), theme::blue_order());
        assert_eq!(patch_trend_color(&[40.0, 60.0, 40.3]), theme::green_win());
        assert_eq!(patch_trend_color(&[60.0, 50.0, 59.7]), theme::red_chaos());
        assert_eq!(patch_trend_color(&[f32::NAN, 60.0]), theme::blue_order());
    }

    #[test]
    fn matchup_bar_splits_around_fifty() {
        assert_eq!(matchup_bar_spans(50.0), (0.0, 0.0));
        assert_eq!(matchup_bar_spans(75.0), (0.0, 25.0));
        assert_eq!(matchup_bar_spans(100.0), (0.0, 50.0));
        assert_eq!(matchup_bar_spans(25.0), (25.0, 0.0));
        assert_eq!(matchup_bar_spans(0.0), (50.0, 0.0));
        assert_eq!(matchup_bar_spans(f32::NAN), (0.0, 0.0));
        assert_eq!(matchup_bar_spans(140.0), (0.0, 50.0));
        assert_eq!(matchup_bar_spans(-5.0), (50.0, 0.0));
    }

    #[test]
    fn detail_chart_formats_latest_value_and_last_step_delta() {
        assert_eq!(format_stat(52.4, "%"), "52.4%");
        assert_eq!(format_signed_value(1.4, "%"), "+1.4%");
        assert_eq!(format_signed_value(-0.8, "%"), "-0.8%");
        assert_eq!(format_signed_value(0.0, "%"), "0.0%");
        assert_eq!(latest_delta(&[50.0, 60.0, 55.0]), Some(-5.0));
        assert_eq!(latest_delta(&[51.0]), None);
        assert_eq!(latest_delta(&[]), None);
    }

    #[test]
    fn trend_charts_build_without_a_window() {
        let _spark = patch_trend_sparkline(vec![48.0, 51.0, 52.0], 72.0, 22.0);
        let _empty = patch_trend_sparkline(vec![], 40.0, 16.0);
        let _detail = patch_trend_detail_chart(
            "Win rate",
            vec![
                ("15.22".into(), 50.0),
                ("15.23".into(), 51.4),
                ("15.24".into(), 52.1),
            ],
            Some(50.0),
            "%",
            theme::green_win(),
            theme::with_alpha(0x34D399, 0.2),
            120.0,
        );
        let _flat = patch_trend_detail_chart(
            "KDA",
            vec![],
            None,
            "",
            theme::blue_order(),
            theme::with_alpha(0x60A5FA, 0.16),
            80.0,
        );
        let _ahead = matchup_winrate_bar(56.0);
        let _behind = matchup_winrate_bar(44.0);
    }

    #[test]
    fn lp_y_axis_auto_zooms_to_division_boundaries_and_centers_flat_series() {
        let pts = vec![
            RankLpPoint {
                abs_lp: 2040.0, // Emerald IV 40 LP
                epoch_secs: 1_700_000_000,
            },
            RankLpPoint {
                abs_lp: 2146.0, // Emerald III 46 LP
                epoch_secs: 1_700_864_000,
            },
        ];
        let axis = compute_lp_y_axis(&pts);
        assert_eq!(axis.min_lp, 1900.0);
        assert_eq!(axis.max_lp, 2200.0);
        assert!(axis.markers.len() >= 2 && axis.markers.len() <= 3);
        assert_eq!(axis.markers.first().unwrap().short_label, "E2");
        assert_eq!(axis.markers.last().unwrap().short_label, "P1");

        // Flat series (0 LP delta): centered vertically with +/-100 LP bounds
        let flat = vec![
            RankLpPoint {
                abs_lp: 2150.0,
                epoch_secs: 1_700_000_000,
            },
            RankLpPoint {
                abs_lp: 2150.0,
                epoch_secs: 1_700_100_000,
            },
        ];
        let flat_axis = compute_lp_y_axis(&flat);
        assert_eq!(flat_axis.min_lp, 2050.0);
        assert_eq!(flat_axis.max_lp, 2250.0);
    }

    #[test]
    fn lp_timeframe_default_and_filtering_respects_window_bounds() {
        let now = 1_765_400_000_i64;
        let day = 86_400_i64;
        let pts = vec![
            RankLpPoint {
                abs_lp: 2000.0,
                epoch_secs: now - 60 * day,
            },
            RankLpPoint {
                abs_lp: 2080.0,
                epoch_secs: now - 25 * day,
            },
            RankLpPoint {
                abs_lp: 2120.0,
                epoch_secs: now - 5 * day,
            },
            RankLpPoint {
                abs_lp: 2164.0,
                epoch_secs: now,
            },
        ];
        assert_eq!(default_lp_timeframe(&pts), LpTimeframe::D90);
        assert_eq!(default_lp_timeframe(&pts[1..]), LpTimeframe::D30);

        let d7 = filter_lp_points_by_timeframe(&pts, LpTimeframe::D7);
        assert_eq!(d7.len(), 3); // anchor at -25d + -5d + now
        assert_eq!(series_net_delta(&d7), Some(84));

        let split = filter_lp_points_by_timeframe(&pts, LpTimeframe::Split);
        assert_eq!(split.len(), 4);
        assert_eq!(series_net_delta(&split), Some(164));

        assert_eq!(format_abs_lp_rank(2164.0), "Emerald III 64 LP");
        assert_eq!(format_abs_lp_rank(2920.0), "Master 120 LP");
        assert_eq!(format_epoch_short_date(now, now), "Today");
        let ticks = compute_lp_date_ticks(&pts, now);
        assert_eq!(ticks.len(), 4);
        assert_eq!(ticks.last().unwrap(), "Today");
    }
}
