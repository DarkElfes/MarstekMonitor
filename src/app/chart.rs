//! The power chart: battery, grid and PV over the last ten minutes, with the values under the pointer.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use marstek_monitor::monitor::Data;

use crate::{format, theme};

const SPAN: Duration = Duration::from_secs(10 * 60);
const HEIGHT: Pixels = px(170.);
const AXIS_WIDTH: Pixels = px(48.);
/// Room for half a label above the top line and below the bottom one.
const PAD: Pixels = px(8.);

type Series = (&'static str, fn() -> Hsla);
const SERIES: [Series; 3] = [("Battery", theme::battery), ("Grid", theme::grid), ("PV", theme::pv)];

struct Sample {
    time: Instant,
    values: [Option<f64>; 3],
}

pub struct PowerChart {
    samples: VecDeque<Sample>,
    /// Pointer position over the plot, 0..1 of its width.
    hover: Option<f32>,
    plot: Rc<Cell<Bounds<Pixels>>>,
}

/// The value range as its grid lines, both ends included.
struct Scale {
    ticks: Vec<f64>,
}

impl Scale {
    fn new(values: impl Iterator<Item = f64>) -> Self {
        let (min, max) = values.fold((0f64, 100f64), |(min, max), v| (min.min(v), max.max(v)));
        let steps = [50., 100., 200., 250., 500., 1000., 2000., 2500., 5000., 10000.];
        let count = |step: f64| (max / step).ceil() - (min / step).floor();
        let step = steps.into_iter().find(|step| count(*step) <= 4.).unwrap_or((max - min) / 2.);
        let (first, last) = ((min / step).floor() as i32, (max / step).ceil() as i32);
        Self { ticks: (first..=last).map(|i| f64::from(i) * step).collect() }
    }

    /// 0 at the top, 1 at the bottom.
    fn position(&self, value: f64) -> f32 {
        let (min, max) = (self.ticks[0], self.ticks[self.ticks.len() - 1]);
        ((max - value) / (max - min)) as f32
    }
}

impl PowerChart {
    pub fn new() -> Self {
        Self { samples: VecDeque::new(), hover: None, plot: Rc::default() }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
    }

    pub fn push(&mut self, time: Instant, data: &Data) {
        if self.samples.back().is_some_and(|s| s.time >= time) {
            return;
        }
        let grid = data.meter.filter(|m| m.connected).and_then(|m| m.total);
        let pv = data.pv.and_then(|pv| pv.power);
        self.samples.push_back(Sample { time, values: [data.battery_power, grid, pv] });
        while self.samples.front().is_some_and(|s| time - s.time > SPAN) {
            self.samples.pop_front();
        }
    }

    fn plot(&self, scale: &Scale, now: Instant, cx: &App) -> impl IntoElement + use<> {
        let x = move |time: Instant| 1. - (now - time).as_secs_f32() / SPAN.as_secs_f32();
        // runs of known values, so that a gap in the data stays a gap in the line
        let mut lines: Vec<(Hsla, Vec<Point<f32>>)> = Vec::new();
        for (i, (_, color)) in SERIES.iter().enumerate().rev() {
            let mut run = Vec::new();
            for sample in self.samples.iter().filter(|s| x(s.time) >= 0.) {
                match sample.values[i] {
                    Some(value) => run.push(point(x(sample.time), scale.position(value))),
                    None => lines.push((color(), std::mem::take(&mut run))),
                }
            }
            lines.push((color(), run));
        }
        let hovered = self.hovered(now).map(|s| {
            let dots = SERIES.iter().zip(s.values).filter_map(|((_, color), v)| Some((color(), scale.position(v?))));
            (x(s.time), dots.collect::<Vec<_>>())
        });
        let grid: Vec<(f32, bool)> = scale.ticks.iter().map(|v| (scale.position(*v), *v == 0.)).collect();

        let (border, ring, surface) = (cx.theme().border, cx.theme().ring, cx.theme().group_box);
        let bounds_cell = self.plot.clone();
        canvas(
            move |bounds, _, _| bounds_cell.set(bounds),
            move |bounds, (), window, _| {
                let height = bounds.size.height - PAD * 2.;
                let at =
                    |p: Point<f32>| point(bounds.left() + bounds.size.width * p.x, bounds.top() + PAD + height * p.y);
                for (y, zero) in grid {
                    let line = Bounds::new(at(point(0., y)), size(bounds.size.width, px(1.)));
                    window.paint_quad(fill(line, if zero { ring.opacity(0.7) } else { border }));
                }
                if let Some((x, _)) = &hovered {
                    window.paint_quad(fill(Bounds::new(at(point(*x, 0.)), size(px(1.), height)), ring));
                }
                let dot = |window: &mut Window, center: Point<Pixels>, color: Hsla| {
                    let square = |r: Pixels| Bounds::new(center - point(r, r), size(r * 2., r * 2.));
                    window.paint_quad(fill(square(px(6.)), surface).corner_radii(px(6.)));
                    window.paint_quad(fill(square(px(4.)), color).corner_radii(px(4.)));
                };
                for (color, run) in lines {
                    let mut path = PathBuilder::stroke(px(2.));
                    match run[..] {
                        [] => continue,
                        [only] => {
                            dot(window, at(only), color);
                            continue;
                        }
                        [first, ref rest @ ..] => {
                            path.move_to(at(first));
                            rest.iter().for_each(|p| path.line_to(at(*p)));
                        }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color);
                    }
                }
                if let Some((x, dots)) = hovered {
                    for (color, y) in dots {
                        dot(window, at(point(x, y)), color);
                    }
                }
            },
        )
        .size_full()
    }

    /// The sample nearest to the pointer.
    fn hovered(&self, now: Instant) -> Option<&Sample> {
        let ago = SPAN.as_secs_f32() * (1. - self.hover?);
        let distance = |s: &Sample| ((now - s.time).as_secs_f32() - ago).abs();
        self.samples.iter().min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    fn tooltip(&self, now: Instant, cx: &App) -> Option<impl IntoElement + use<>> {
        let sample = self.hovered(now)?;
        let age = now - sample.time;
        let rows =
            SERIES.iter().zip(sample.values).filter(|(_, value)| value.is_some()).map(|((name, color), value)| {
                h_flex()
                    .gap_2()
                    .child(div().size_2().rounded_full().bg(color()))
                    .child(div().flex_1().text_color(cx.theme().muted_foreground).child(*name))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(format::power(value)))
            });
        Some(
            v_flex()
                .absolute()
                .top_0()
                // on the side away from the pointer, so that it never covers the values
                .map(|this| if age * 2 < SPAN { this.left_2() } else { this.right_2() })
                .w(px(150.))
                .gap_1()
                .p_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .shadow_md()
                .text_xs()
                .child(format::ago(age))
                .children(rows),
        )
    }
}

impl Render for PowerChart {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let scale = Scale::new(self.samples.iter().flat_map(|s| s.values).flatten());
        let labels = scale.ticks.iter().map(|value| {
            div()
                .absolute()
                .right_2()
                .top((HEIGHT - PAD * 2.) * scale.position(*value))
                .line_height(PAD * 2.)
                .child(format!("{value}"))
        });
        let legend =
            SERIES.iter().map(|(name, color)| h_flex().gap_1p5().child(div().w_3().h(px(2.)).bg(color())).child(*name));
        v_flex()
            .gap_2()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(
                h_flex().h(HEIGHT).child(div().relative().flex_none().w(AXIS_WIDTH).h_full().children(labels)).child(
                    div()
                        .id("plot")
                        .test_support()
                        .relative()
                        .flex_1()
                        .h_full()
                        .text_color(cx.theme().foreground)
                        .child(self.plot(&scale, now, cx))
                        .children(self.tooltip(now, cx))
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                            let plot = this.plot.get();
                            this.hover = Some((event.position.x - plot.left()) / plot.size.width);
                            cx.notify();
                        }))
                        .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                            if !inside {
                                this.hover = None;
                                cx.notify();
                            }
                        })),
                ),
            )
            .child(h_flex().pl(AXIS_WIDTH).justify_between().child("−10 min").child("−5 min").child("now"))
            .child(h_flex().pl(AXIS_WIDTH).gap_4().flex_wrap().children(legend))
    }
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::test;

    use super::Scale;

    #[test]
    fn scale_covers_the_values_with_few_round_lines() {
        let ticks = |values: &[f64]| Scale::new(values.iter().copied()).ticks;
        assert_eq!(ticks(&[]), [0., 50., 100.]);
        assert_eq!(ticks(&[-290., 310.]), [-400., -200., 0., 200., 400.]);
        assert_eq!(ticks(&[1040., 480., 18.]), [0., 500., 1000., 1500.]);
        assert_eq!(Scale::new([-100., 100.].into_iter()).position(0.), 0.5);
    }
}
