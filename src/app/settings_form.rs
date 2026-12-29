//! The contents of the settings sheet.

use std::net::{Ipv4Addr, SocketAddr};

use gpui_kit::component::button::Button;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use marstek_monitor::protocol::FoundDevice;
use marstek_monitor::settings::{self, Settings};

use super::MonitorApp;

enum Discovery {
    Idle,
    Running,
    Done(Result<Vec<FoundDevice>, String>),
}

pub struct SettingsForm {
    app: WeakEntity<MonitorApp>,
    /// Where the built-in simulator answers, if it runs.
    simulator: Option<SocketAddr>,
    demo: bool,
    host: Entity<InputState>,
    host_invalid: bool,
    port: Entity<InputState>,
    local_port: Entity<InputState>,
    poll: Entity<InputState>,
    reserve: Entity<InputState>,
    timeout: Entity<InputState>,
    discovery: Discovery,
    _subscriptions: Vec<Subscription>,
}

impl SettingsForm {
    pub fn new(
        app: WeakEntity<MonitorApp>,
        settings: &Settings,
        simulator: Option<SocketAddr>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |value: String, placeholder: &'static str| {
            cx.new(|cx| InputState::new(window, cx).default_value(value).placeholder(placeholder))
        };
        let host = input(settings.host.map(|ip| ip.to_string()).unwrap_or_default(), "e.g. 192.168.1.50");
        let port = input(settings.port.to_string(), "30000");
        let local_port = input(settings.local_port_text(), "auto");
        let poll = input(settings.poll_sec.to_string(), "15");
        let reserve = input(settings.reserve_soc.to_string(), "10");
        let timeout = input(settings.timeout_sec.to_string(), "4");

        let subscriptions = [&host, &port, &local_port, &poll, &reserve, &timeout].map(|input| {
            cx.subscribe_in(input, window, |this, input, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change if *input == this.host => {
                    this.host_invalid = false;
                    cx.notify();
                }
                _ => {}
            })
        });
        Self {
            app,
            simulator,
            demo: settings.demo,
            _subscriptions: subscriptions.into(),
            host,
            host_invalid: false,
            port,
            local_port,
            poll,
            reserve,
            timeout,
            discovery: Discovery::Idle,
        }
    }

    pub fn focus_host(&self, window: &mut Window, cx: &mut App) {
        self.host.update(cx, |host, cx| host.focus(window, cx));
    }

    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let host_text = text(&self.host);
        let host = host_text.parse::<Ipv4Addr>().ok();
        if !self.demo && !host_text.is_empty() && host.is_none() {
            self.host_invalid = true;
            self.focus_host(window, cx);
            return cx.notify();
        }
        let settings = Settings {
            demo: self.demo,
            host,
            port: settings::parse_port(&text(&self.port)),
            local_port: settings::parse_local_port(&text(&self.local_port)),
            poll_sec: settings::parse_poll(&text(&self.poll)),
            reserve_soc: settings::parse_reserve(&text(&self.reserve)),
            timeout_sec: settings::parse_timeout(&text(&self.timeout)),
        };
        window.close_sheet(cx);
        let _ = self.app.update(cx, |app, cx| app.save_settings(settings, cx));
    }

    pub fn discover(&mut self, cx: &mut Context<Self>) {
        let port = settings::parse_port(&self.port.read(cx).value());
        let local_port = settings::parse_local_port(&self.local_port.read(cx).value());
        let Ok(search) = self.app.update(cx, |app, cx| app.discover(port, local_port, cx)) else { return };
        self.discovery = Discovery::Running;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = search.await;
            let _ = this.update(cx, |this, cx| {
                this.discovery = Discovery::Done(found);
                cx.notify();
            });
        })
        .detach();
    }

    fn use_device(&mut self, address: SocketAddr, window: &mut Window, cx: &mut Context<Self>) {
        self.demo = self.simulator == Some(address);
        if !self.demo {
            for (input, value) in [(&self.host, address.ip().to_string()), (&self.port, address.port().to_string())] {
                input.update(cx, |input, cx| input.set_value(value, window, cx));
            }
        }
        cx.notify();
    }

    fn found_device(&self, index: usize, device: &FoundDevice, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let address = device.address;
        let simulated = if self.simulator == Some(address) { " (simulator)" } else { "" };
        let firmware = device.firmware.map(|v| format!(" · fw {v}")).unwrap_or_default();
        h_flex()
            .gap_2()
            .p_2()
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(format!("{}{simulated}", device.model)))
                    .child(hint(format!("{address}{firmware} · {}", device.ble_mac), cx)),
            )
            .child(
                Button::new(("use-device", index))
                    .outline()
                    .small()
                    .label("Use")
                    .on_click(cx.listener(move |this, _, window, cx| this.use_device(address, window, cx))),
            )
    }
}

fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div().text_xs().text_color(cx.theme().muted_foreground).child(text.into())
}

fn field(label: &'static str, input: &Entity<InputState>, disabled: bool) -> Div {
    v_flex()
        .gap_1p5()
        .when(disabled, |this| this.opacity(0.5))
        .child(div().font_weight(FontWeight::MEDIUM).child(label))
        .child(Input::new(input).disabled(disabled).aria_label(label))
}

impl Render for SettingsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let demo = self.demo;
        let running = matches!(self.discovery, Discovery::Running);
        let (status, found): (SharedString, &[FoundDevice]) = match &self.discovery {
            Discovery::Idle => ("".into(), &[]),
            Discovery::Running => ("Searching… (≈4 s)".into(), &[]),
            Discovery::Done(Err(error)) => (error.clone().into(), &[]),
            Discovery::Done(Ok(found)) if found.is_empty() => {
                ("No devices found. Check that Local API is enabled, or enter the IP manually.".into(), &[])
            }
            Discovery::Done(Ok(found)) => ("".into(), found),
        };
        let found: Vec<_> = found.iter().enumerate().map(|(i, device)| self.found_device(i, device, cx)).collect();

        v_flex()
            .gap_5()
            .pb_4()
            .child(
                h_flex()
                    .gap_3()
                    .p_3()
                    .rounded(cx.theme().radius)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .flex_1()
                            .child(div().font_weight(FontWeight::MEDIUM).child("Demo mode"))
                            .child(hint("Built-in simulator, no real battery.", cx)),
                    )
                    .child(Switch::new("demo").checked(demo).accessibility_label("Demo mode").on_change(cx.listener(
                        |this, on: &bool, _, cx| {
                            this.demo = *on;
                            cx.notify();
                        },
                    ))),
            )
            .child(
                field("Battery IP address", &self.host, demo)
                    .when(self.host_invalid && !demo, |this| {
                        this.child(div().text_xs().text_color(cx.theme().danger).child("Enter a valid IPv4 address."))
                    })
                    .child(
                        h_flex()
                            .gap_3()
                            .child(
                                Button::new("discover")
                                    .outline()
                                    .small()
                                    .flex_none()
                                    .loading(running)
                                    .disabled(demo || running)
                                    .label("Find devices")
                                    .on_click(cx.listener(|this, _, _, cx| this.discover(cx))),
                            )
                            .child(hint(status, cx).flex_1().min_w_0()),
                    )
                    .children(found),
            )
            .child(field("Device UDP port", &self.port, demo))
            .child(
                field("Local port", &self.local_port, demo)
                    .child(hint("auto = the device port (30000) first, a random one if taken. 0 = always random.", cx)),
            )
            .child(field("Poll interval, s", &self.poll, false).child(hint(
                "Don’t poll too often: the battery handles one request at a time. 10–30 s is a good range.",
                cx,
            )))
            .child(field("Reserve SOC (discharge floor), %", &self.reserve, false).child(hint(
                "“Time remaining” is counted down to this level. Use the same value as in the Marstek app.",
                cx,
            )))
            .child(field("Response timeout, s", &self.timeout, false))
    }
}
