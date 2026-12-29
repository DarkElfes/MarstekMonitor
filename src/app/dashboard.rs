//! The cards with the numbers.

use std::f32::consts::TAU;

use gpui_kit::assets::IconName;
use gpui_kit::component::plot::shape::{Arc, ArcData};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use marstek_monitor::monitor::{Data, State};

use super::{MonitorApp, card};
use crate::format;

/// Below these the battery or the grid counts as standing still.
const BATTERY_IDLE_W: f64 = 5.;
const GRID_BALANCED_W: f64 = 10.;

impl MonitorApp {
    pub(super) fn dashboard(&self, state: &State, data: &Data, width: Pixels, cx: &mut Context<Self>) -> Div {
        let columns = match f32::from(width) {
            1000.0.. => 4,
            740.0.. => 3,
            500.0.. => 2,
            _ => 1,
        };
        let wide = |card: Div| card.when(columns > 1, |this| this.col_span(2));
        let chart = wide(titled("Power, last 10 min", IconName::Activity, cx).child(self.chart.clone()));
        let totals = self.totals(data, cx);
        let device = self.device(state, cx);
        div()
            .grid()
            .grid_cols(columns)
            .gap_4()
            .child(charge(data, cx).when(columns > 1, |this| this.row_span(2)))
            .child(battery(data, cx))
            .child(grid(data, cx))
            .child(solar(data, cx))
            .child(
                titled("Inverter (AC)", IconName::Plug, cx)
                    .child(row("On-grid", format::power(data.ongrid_power), cx))
                    .child(row("Off-grid (EPS)", format::power(data.offgrid_power), cx))
                    .child(hint("AC output power", cx)),
            )
            .child(mode(data, cx))
            .child(titled("Battery temperature", IconName::Thermometer, cx).child(match data.temperature {
                Some(celsius) => big(format!("{celsius:.1}"), "°C", cx),
                None => big("—".into(), "", cx),
            }))
            // the order that leaves no hole in the grid
            .map(|this| match columns {
                3 => this.child(totals).child(chart).child(device),
                _ => this.child(chart).child(totals).child(device),
            })
    }

    fn totals(&self, data: &Data, cx: &App) -> Div {
        let totals = data.totals;
        titled("Energy counters", IconName::ChartColumn, cx)
            .child(row("PV generated", format::energy(totals.pv), cx))
            .child(row("Exported to grid", format::energy(totals.grid_out), cx))
            .child(row("Imported from grid", format::energy(totals.grid_in), cx))
            .child(row("Load (off-grid)", format::energy(totals.load), cx))
    }

    fn device(&self, state: &State, cx: &App) -> Div {
        let none = || "—".to_owned();
        let device = state.device.as_ref();
        let wifi_name = device.and_then(|d| d.wifi_name.clone());
        let ssid = state.wifi.as_ref().and_then(|w| w.ssid.clone()).or(wifi_name).unwrap_or_else(none);
        let rssi = state.wifi.as_ref().and_then(|w| w.rssi).map(|dbm| format!(" · {dbm} dBm"));
        let firmware = device.and_then(|d| d.firmware).map_or_else(none, |v| v.to_string());
        titled("Device", IconName::Cpu, cx)
            .child(row("Model", device.map_or_else(none, |d| d.model.clone()), cx))
            .child(row("Firmware", firmware, cx))
            .child(row("Address", self.target(), cx))
            .child(row("Wi‑Fi", ssid + &rssi.unwrap_or_default(), cx))
            .child(row("Local UDP port", state.local_port.map_or_else(none, |p| p.to_string()), cx))
    }
}

fn charge(data: &Data, cx: &App) -> Div {
    let soc = data.soc;
    let color = match soc {
        None => cx.theme().muted_foreground,
        Some(..15.) => cx.theme().danger,
        Some(..35.) => cx.theme().warning,
        Some(_) => cx.theme().success,
    };
    let part = (soc.unwrap_or(0.) / 100.).clamp(0., 1.) as f32;
    let track = cx.theme().muted;
    let ring = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let radius = f32::from(bounds.size.width) / 2.;
            let arc = Arc::new().inner_radius(radius - 11.).outer_radius(radius);
            arc.paint(&ArcData::new(&(), 0, 1., 0., TAU), track, &bounds, window);
            if part > 0. {
                arc.paint(&ArcData::new(&(), 1, part, 0., TAU * part), color, &bounds, window);
            }
        },
    )
    .absolute()
    .size_full();
    let remaining = match data.remaining_wh {
        Some(_) => format!("{} of {}", format::energy(data.remaining_wh), format::energy(data.rated_wh)),
        None => format::energy(data.rated_wh),
    };
    let flag = |allowed: Option<bool>, name: &str| {
        allowed.map(|allowed| {
            div()
                .px_2()
                .py_0p5()
                .rounded_full()
                .border_1()
                .text_xs()
                .map(|this| match allowed {
                    true => this.border_color(cx.theme().border).text_color(cx.theme().muted_foreground),
                    false => this.border_color(cx.theme().danger.opacity(0.4)).text_color(cx.theme().danger),
                })
                .child(format!("{name} {}", if allowed { "allowed" } else { "blocked" }))
        })
    };
    titled("State of charge", IconName::BatteryMedium, cx)
        .child(
            h_flex().justify_center().py_2().child(
                h_flex().relative().size(px(150.)).justify_center().child(ring).child(
                    h_flex()
                        .items_end()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(38.))
                                .line_height(px(46.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(soc.map_or("—".into(), |soc| format!("{}", soc.round()))),
                        )
                        .child(div().pb_1p5().text_color(cx.theme().muted_foreground).child("%")),
                ),
            ),
        )
        .child(row("Remaining", remaining, cx))
        .child(
            h_flex()
                .flex_wrap()
                .gap_1p5()
                .children(flag(data.charge_allowed, "charge"))
                .children(flag(data.discharge_allowed, "discharge")),
        )
}

fn battery(data: &Data, cx: &App) -> Div {
    let theme = cx.theme();
    let (mut value, unit) = format::power_parts(data.battery_power);
    if data.battery_power_estimated {
        value.insert(0, '≈');
    }
    let state = data.battery_power.map(|power| match power {
        p if p > BATTERY_IDLE_W => ("Charging", theme.success),
        p if p < -BATTERY_IDLE_W => ("Discharging", theme.warning),
        _ => ("Idle", theme.muted_foreground),
    });
    let eta = data.eta.map(|eta| {
        let time = format::duration(eta.minutes);
        let text = match eta.average_power < 0. {
            true => format!("To {} %: ≈ {time}", eta.target_soc),
            false => format!("Until full: ≈ {time}"),
        };
        let tip = format!(
            "Estimated from the average power over the last 5 min ({}). The Marstek API does not report time remaining.",
            format::power(Some(eta.average_power))
        );
        div()
            .id("eta")
            .child(text)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
    });
    let idle = data.eta.is_none() && state.is_some_and(|(name, _)| name == "Idle");
    titled("Battery power", IconName::Zap, cx)
        .child(big(value, unit, cx))
        .children(state.map(|(name, color)| status(name, color)))
        .children(eta)
        .when(idle, |this| this.child(hint("No time estimate: battery is idle", cx)))
        .child(hint("+ charge / − discharge", cx))
        .when(data.battery_power_estimated, |this| {
            this.child(hint("≈ estimate: firmware does not report bat_power, derived from AC power", cx))
        })
}

fn grid(data: &Data, cx: &App) -> Div {
    let theme = cx.theme();
    let this = titled("Grid (CT meter)", IconName::UtilityPole, cx);
    let Some(meter) = data.meter.filter(|m| m.connected) else {
        let reason = if data.meter.is_some() { "CT not connected" } else { "Meter data unavailable" };
        return this.child(big("—".into(), "", cx)).child(hint(reason, cx));
    };
    let (value, unit) = format::power_parts(meter.total);
    let state = meter.total.map(|power| match power {
        p if p > GRID_BALANCED_W => ("Importing from grid", theme.warning),
        p if p < -GRID_BALANCED_W => ("Exporting to grid", theme.success),
        _ => ("Balanced ≈ 0", theme.muted_foreground),
    });
    let phases = ["A", "B", "C"].into_iter().zip(meter.phases).filter(|(_, power)| power.is_some());
    this.child(big(value, unit, cx))
        .children(state.map(|(name, color)| status(name, color)))
        .child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .children(phases.map(|(name, power)| hint(format!("{name}: {}", format::power(power)), cx))),
        )
        .child(hint("+ import / − export", cx))
}

fn solar(data: &Data, cx: &App) -> Div {
    let this = titled("Solar (PV)", IconName::SunMedium, cx);
    let Some(pv) = data.pv else {
        return this.child(big("—".into(), "", cx)).child(hint("Only Venus D has a PV input. No data.", cx));
    };
    let (value, unit) = format::power_parts(pv.power);
    let detail = pv.voltage.map(|volts| format!("{volts:.1} V · {:.1} A", pv.current.unwrap_or(0.)));
    this.child(big(value, unit, cx)).children(detail.map(|text| hint(text, cx)))
}

fn mode(data: &Data, cx: &App) -> Div {
    let name = data.mode.clone().unwrap_or_else(|| "Unknown".into());
    let meaning = match name.as_str() {
        "Auto" => "self-consumption",
        "AI" => "optimised",
        "Manual" => "schedule",
        "Passive" => "external control",
        _ => "",
    };
    titled("Operating mode", IconName::CalendarClock, cx).child(big(name, "", cx)).child(hint(meaning, cx))
}

// --- building blocks -----------------------------------------------------------------------------------------------

fn titled(title: &'static str, icon: IconName, cx: &App) -> Div {
    let muted = cx.theme().muted_foreground;
    card(cx).gap_1p5().child(
        h_flex()
            .justify_between()
            .gap_2()
            .child(div().font_weight(FontWeight::MEDIUM).text_color(muted).child(title))
            .child(Icon::new(icon).size_4().flex_none().text_color(muted)),
    )
}

fn big(value: String, unit: &'static str, cx: &App) -> Div {
    h_flex()
        .items_end()
        .gap_1()
        .child(div().text_size(px(28.)).line_height(px(38.)).font_weight(FontWeight::SEMIBOLD).child(value))
        .child(div().pb_1().text_color(cx.theme().muted_foreground).child(unit))
}

fn status(name: &'static str, color: Hsla) -> Div {
    h_flex()
        .gap_2()
        .font_weight(FontWeight::MEDIUM)
        .child(div().flex_none().size(px(7.)).rounded_full().bg(color))
        .child(name)
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_xs().text_color(cx.theme().muted_foreground).child(text.into())
}

fn row(name: &'static str, value: String, cx: &App) -> Div {
    h_flex()
        .justify_between()
        .gap_3()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(div().flex_none().text_color(cx.theme().muted_foreground).child(name))
        .child(div().min_w_0().text_right().font_weight(FontWeight::MEDIUM).child(value))
}
