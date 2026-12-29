//! The window: what is being monitored, and everything around the dashboard.

mod chart;
mod dashboard;
mod settings_form;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::*;
use marstek_monitor::monitor::{Config, Event, Level, Monitor, State, Status};
use marstek_monitor::protocol::{self, DEFAULT_GAP, ErrorKindTag, FoundDevice, LocalPort};
use marstek_monitor::settings::Settings;
use marstek_monitor::simulator::{Options, Simulator};

use self::chart::PowerChart;
use self::settings_form::SettingsForm;
use crate::format;
use crate::log::Log;
use crate::theme::TITLE_BAR_HEIGHT;

pub const TITLE: &str = "Marstek Monitor";
/// The demo is there to look at, so it does not wait for long.
const DEMO_POLL: u32 = 5;

const HINTS: [&str; 5] = [
    "Local API (Open API) is enabled in the Marstek app and the port matches the settings.",
    "This PC and the battery are on the same network (same subnet, no guest Wi‑Fi / client isolation).",
    "The battery IP has not changed (best to reserve it in the router).",
    "Windows Firewall allows UDP for this app.",
    "Some firmware only replies to port 30000 — keep “Local port” = auto.",
];

pub struct MonitorApp {
    settings: Settings,
    dir: PathBuf,
    simulator: Option<Simulator>,
    /// Polls the configured device; none while there is nothing to connect to.
    monitor: Option<Monitor>,
    /// The latest from the monitor.
    state: Option<State>,
    events: Option<Task<()>>,
    chart: Entity<PowerChart>,
    log: Log,
    log_open: bool,
    log_scroll: UniformListScrollHandle,
    _clock: Task<()>,
}

impl MonitorApp {
    pub fn new(settings: Settings, dir: PathBuf, _: &mut Window, cx: &mut Context<Self>) -> Self {
        // "updated … ago", the retry countdown and the time axis of the chart move on without new data
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let tick = this.update(cx, |this: &mut Self, cx| {
                    if this.state.is_some() {
                        this.chart.update(cx, |_, cx| cx.notify());
                        cx.notify();
                    }
                });
                if tick.is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            settings,
            log: Log::new(dir.join("marstek-monitor.log")),
            dir,
            simulator: None,
            monitor: None,
            state: None,
            events: None,
            chart: cx.new(|_| PowerChart::new()),
            log_open: false,
            log_scroll: UniformListScrollHandle::new(),
            _clock: clock,
        };
        this.log(Level::Info, format!("{TITLE} {} started", env!("CARGO_PKG_VERSION")));
        this.connect(cx);
        this
    }

    fn log(&mut self, level: Level, message: impl AsRef<str>) {
        self.log.add(level, message.as_ref());
        self.log_scroll.scroll_to_bottom();
    }

    /// (Re)starts monitoring with the current settings.
    fn connect(&mut self, cx: &mut Context<Self>) {
        if self.settings.demo && self.simulator.is_none() {
            let options = Options { model: "VenusD".into(), gap: Duration::from_millis(800), ..Options::default() };
            match Simulator::start(options) {
                Ok(simulator) => {
                    self.log(Level::Info, format!("Demo simulator started on {}", simulator.address));
                    self.simulator = Some(simulator);
                }
                Err(e) => self.log(Level::Error, format!("Cannot start the demo simulator: {e}")),
            }
        } else if !self.settings.demo && self.simulator.take().is_some() {
            self.log(Level::Info, "Demo simulator stopped");
        }
        self.chart.update(cx, |chart, _| chart.clear());
        self.state = None;
        self.events = None;
        let previous = self.monitor.take();
        let Settings { host, port, local_port, poll_sec, reserve_soc, .. } = self.settings;
        let (target, local_port, poll_sec) = match (&self.simulator, host) {
            (Some(simulator), _) => (simulator.address, LocalPort::Fixed(0), poll_sec.min(DEMO_POLL)),
            (None, Some(host)) if !self.settings.demo => (SocketAddr::from((host, port)), local_port, poll_sec),
            _ => return,
        };
        let config = Config {
            target,
            local_port,
            poll: Duration::from_secs(poll_sec.into()),
            timeout: self.settings.timeout(),
            gap: DEFAULT_GAP,
            reserve_soc: reserve_soc.into(),
        };
        let (monitor, events) = Monitor::start(config, previous);
        self.monitor = Some(monitor);
        self.events = Some(Self::listen(events, cx));
    }

    fn listen(events: Receiver<Event>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let handled = this.update(cx, |this, cx| {
                    match event {
                        Event::Log(level, message) => this.log(level, message),
                        Event::State(state) => {
                            if let (Some(time), Some(data)) = (state.last_update, &state.data) {
                                this.chart.update(cx, |chart, _| chart.push(time, data));
                            }
                            this.state = Some(*state);
                        }
                    }
                    cx.notify();
                });
                if handled.is_err() {
                    break;
                }
            }
        })
    }

    pub fn save_settings(&mut self, settings: Settings, cx: &mut Context<Self>) {
        self.settings = settings;
        let Settings { host, port, poll_sec, timeout_sec, demo, .. } = &self.settings;
        let message = match host {
            _ if *demo => "Settings saved (demo mode)".into(),
            None => "Settings saved, no battery address yet".into(),
            Some(host) => format!("Settings saved: {host}:{port}, poll {poll_sec}s, timeout {timeout_sec}s"),
        };
        match self.settings.save(&self.dir.join("settings.json")) {
            Ok(()) => self.log(Level::Info, message),
            Err(e) => self.log(Level::Error, format!("Cannot save the settings: {e}")),
        }
        self.connect(cx);
        cx.notify();
    }

    /// Looks for batteries on the network.
    pub fn discover(
        &mut self,
        port: u16,
        local_port: LocalPort,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<FoundDevice>, String>> {
        self.log(Level::Info, format!("Discovery: broadcasting Marstek.GetDevice on port {port}"));
        let simulator = self.simulator.as_ref().map(|s| s.address);
        let search = cx
            .background_executor()
            .spawn(async move { protocol::discover(port, local_port, Duration::from_secs(4), simulator) });
        cx.spawn(async move |this, cx| {
            let found = search.await;
            let _ = this.update(cx, |this, cx| {
                match &found {
                    Ok(found) => {
                        let names: Vec<_> = found.iter().map(|d| format!("{}@{}", d.model, d.address)).collect();
                        let message = format!("Discovery finished: {} device(s) {}", found.len(), names.join(", "));
                        this.log(Level::Info, message.trim_end());
                    }
                    Err(e) => this.log(Level::Error, format!("Discovery failed: {e}")),
                }
                cx.notify();
            });
            found
        })
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<SettingsForm> {
        let app = cx.weak_entity();
        let simulator = self.simulator.as_ref().map(|s| s.address);
        let form = cx.new(|cx| SettingsForm::new(app, &self.settings, simulator, window, cx));
        window.open_sheet(cx, {
            let form = form.clone();
            move |sheet, window, _| {
                let save = form.clone();
                sheet
                    .title("Connection settings")
                    .size(px(420.).min(window.viewport_size().width))
                    .resizable(false)
                    .child(form.clone())
                    .footer(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .justify_end()
                            .child(
                                Button::new("cancel")
                                    .outline()
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_sheet(cx)),
                            )
                            .child(
                                Button::new("save")
                                    .primary()
                                    .label("Save & connect")
                                    .on_click(move |_, window, cx| save.update(cx, |form, cx| form.save(window, cx))),
                            ),
                    )
            }
        });
        form
    }

    fn retry(&mut self) {
        if let Some(monitor) = &self.monitor {
            monitor.poll_now();
        }
    }

    /// The address as shown to the user.
    fn target(&self) -> String {
        match (&self.state, &self.simulator) {
            (_, Some(_)) => format!("{} (sim)", Ipv4Addr::LOCALHOST),
            (Some(state), None) => state.target.to_string(),
            (None, None) => String::new(),
        }
    }

    // --- panels ------------------------------------------------------------------------------------------------

    fn title_bar(&self, width: Pixels, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (status, color) = match self.state.as_ref().map(|s| s.status) {
            None if self.monitor.is_none() => ("Not configured", theme.muted_foreground),
            None | Some(Status::Connecting) => ("Connecting…", theme.warning),
            Some(Status::Online) => ("Online", theme.success),
            Some(Status::Offline) => ("Not connected", theme.danger),
        };
        let badge = |text: &'static str| {
            h_flex()
                .flex_none()
                .gap_1p5()
                .px_2p5()
                .py_0p5()
                .rounded_full()
                .border_1()
                .border_color(theme.border)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(text)
        };
        let model = self.state.as_ref().and_then(|s| s.device.as_ref()).map(|d| format!("{} · ", d.model));
        let updated = match self.state.as_ref().map(|s| s.last_update) {
            None => String::new(),
            Some(None) => "no data yet".into(),
            Some(Some(time)) => format!("updated {}", format::ago(time.elapsed())),
        };
        let polling = self.state.as_ref().is_some_and(|s| s.polling);

        TitleBar::new().h(TITLE_BAR_HEIGHT).child(
            h_flex()
                .size_full()
                .gap_3()
                .pr_3()
                .child(Icon::new(IconName::BatteryCharging).flex_none())
                .when(width > px(560.), |this| {
                    this.child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(TITLE))
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .when(width > px(760.), |this| {
                            this.child(format!("{}{}", model.unwrap_or_default(), self.target()))
                        }),
                )
                .when(width > px(680.), |this| {
                    this.child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(updated))
                })
                .when(self.settings.demo, |this| this.child(badge("Demo").text_color(theme.muted_foreground)))
                .child(badge(status).flex_row_reverse().child(div().size(px(7.)).rounded_full().bg(color)))
                .child(
                    Button::new("refresh")
                        .ghost()
                        .small()
                        .icon(IconName::RefreshCw)
                        .loading(polling)
                        .accessibility_label("Refresh")
                        .tooltip("Refresh")
                        .on_click(cx.listener(|this, _, _, _| this.retry())),
                )
                .child(
                    Button::new("settings")
                        .ghost()
                        .small()
                        .icon(IconName::Settings)
                        .accessibility_label("Settings")
                        .tooltip("Settings")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_settings(window, cx);
                        })),
                ),
        )
    }

    fn welcome(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let steps = [
            "In the Marstek app, enable Open API / Local API for the device (port 30000).",
            "Click “Find devices” or enter the battery IP manually.",
            "No battery at hand? Turn on demo mode with the built-in simulator.",
        ];
        let steps = steps.into_iter().enumerate().map(|(i, step)| {
            h_flex()
                .items_start()
                .gap_3()
                .child(
                    h_flex()
                        .flex_none()
                        .size(px(22.))
                        .justify_center()
                        .rounded_full()
                        .bg(cx.theme().muted)
                        .text_xs()
                        .child((i + 1).to_string()),
                )
                .child(div().flex_1().min_w_0().child(step))
        });
        h_flex().w_full().justify_center().pt_8().child(
            card(cx)
                .w_full()
                .max_w(px(600.))
                .p_6()
                .gap_5()
                .child(
                    v_flex()
                        .gap_1p5()
                        .child(
                            div()
                                .text_size(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Connect your Marstek battery"),
                        )
                        .child(div().text_color(cx.theme().muted_foreground).child(
                            "This app talks to the battery directly on your local network using the Marstek Open API \
                             (UDP, port 30000). No cloud needed.",
                        )),
                )
                .child(v_flex().gap_3().children(steps))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_2()
                        .child(Button::new("welcome-discover").primary().label("Find devices").on_click(cx.listener(
                            |this, _, window, cx| {
                                let form = this.open_settings(window, cx);
                                // the form asks this view for the search, so not before this update ends
                                cx.defer(move |cx| form.update(cx, |form, cx| form.discover(cx)));
                            },
                        )))
                        .child(Button::new("welcome-ip").outline().label("Enter IP").on_click(cx.listener(
                            |this, _, window, cx| {
                                let form = this.open_settings(window, cx);
                                window.defer(cx, move |window, cx| {
                                    form.update(cx, |form, cx| form.focus_host(window, cx))
                                });
                            },
                        )))
                        .child(Button::new("welcome-demo").outline().label("Demo mode").on_click(cx.listener(
                            |this, _, _, cx| this.save_settings(Settings { demo: true, ..this.settings.clone() }, cx),
                        ))),
                ),
        )
    }

    /// Shown while offline, and while connecting until the first data arrives.
    fn banner(&self, state: &State, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let offline = state.status == Status::Offline;
        let (muted, danger) = (cx.theme().muted_foreground, cx.theme().danger);
        let title = match offline {
            true => format!("No response from battery {}", self.target()),
            false => format!("Connecting to {}…", self.target()),
        };
        let error = state.last_error.as_ref().map(|e| {
            let kind = match e.kind {
                ErrorKindTag::Timeout => "Timeout: the device did not answer.",
                ErrorKindTag::Network => "Network error.",
                ErrorKindTag::Rpc(_) => "The device returned an error.",
                ErrorKindTag::Closed => "",
            };
            v_flex()
                .text_color(danger)
                .child(kind)
                .child(div().text_xs().font_family(cx.theme().mono_font_family.clone()).child(e.message.clone()))
        });
        let mut progress = Vec::new();
        if offline && state.polling {
            progress.push("Retrying…".to_owned());
        } else if offline && let Some(next) = state.next_poll {
            let left = next.saturating_duration_since(Instant::now()).as_secs_f64().ceil();
            progress.push(format!("Next attempt in {left}s"));
        }
        if state.failures > 0 {
            progress.push(format!("attempt {}", state.failures));
        }
        let hints =
            HINTS.map(|hint| h_flex().items_start().gap_2().child("•").child(div().flex_1().min_w_0().child(hint)));

        card(cx)
            .gap_4()
            .when(offline, |this| this.border_color(danger.opacity(0.4)))
            .child(
                h_flex()
                    .items_start()
                    .flex_wrap()
                    .gap_3()
                    .child(match offline {
                        true => Icon::new(IconName::TriangleAlert).text_color(danger).mt_0p5().into_any_element(),
                        false => Spinner::new().into_any_element(),
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(220.))
                            .gap_1()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                            .children(error)
                            .child(div().text_xs().text_color(muted).child(progress.join(" · "))),
                    )
                    .when(offline, |this| {
                        this.child(
                            Button::new("retry")
                                .primary()
                                .small()
                                .label("Retry now")
                                .on_click(cx.listener(|this, _, _, _| this.retry())),
                        )
                        .child(
                            Button::new("banner-settings").outline().small().label("Settings").on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.open_settings(window, cx);
                                },
                            )),
                        )
                    }),
            )
            .when(offline, |this| {
                this.child(
                    v_flex()
                        .gap_1()
                        .text_color(muted)
                        .child(div().text_color(cx.theme().foreground).child("Things to check"))
                        .children(hints),
                )
            })
    }

    fn log_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let lines: Vec<(Hsla, SharedString)> = match self.log_open {
            false => vec![],
            true => (self.log.lines.iter())
                .map(|(level, line)| {
                    let color = match level {
                        Level::Debug => theme.ring,
                        Level::Info => theme.muted_foreground,
                        Level::Warn => theme.warning,
                        Level::Error => theme.danger,
                    };
                    (color, line.clone().into())
                })
                .collect(),
        };
        let chevron = if self.log_open { IconName::ChevronDown } else { IconName::ChevronRight };
        card(cx)
            .py_2()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(Button::new("log").ghost().small().icon(chevron).label("Log").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.log_open = !this.log_open;
                            this.log_scroll.scroll_to_bottom();
                            cx.notify();
                        },
                    )))
                    .child(
                        Button::new("open-log")
                            .ghost()
                            .small()
                            .icon(IconName::ExternalLink)
                            .label("Open log file")
                            .on_click(cx.listener(|this, _, _, cx| cx.open_with_system(&this.log.path))),
                    ),
            )
            .when(self.log_open, |this| {
                this.child(
                    div().h(px(180.)).pb_2().text_xs().font_family(cx.theme().mono_font_family.clone()).child(
                        uniform_list("log-lines", lines.len(), move |range, _, _| {
                            let line =
                                |i: usize| div().whitespace_nowrap().text_color(lines[i].0).child(lines[i].1.clone());
                            range.map(line).collect()
                        })
                        .track_scroll(&self.log_scroll)
                        .size_full(),
                    ),
                )
            })
    }
}

impl Render for MonitorApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = window.viewport_size().width;
        let mut content = v_flex().w_full().max_w(px(1280.)).mx_auto().p_4().gap_4();
        if self.monitor.is_none() {
            content = content.child(self.welcome(cx));
        }
        if let Some(state) = &self.state {
            let stale = state.status == Status::Offline;
            if stale || state.data.is_none() {
                content = content.child(self.banner(state, cx));
            }
            if let Some(data) = &state.data {
                if let Some(time) = state.last_update.filter(|_| stale) {
                    let text = format!("Showing last received data ({})", format::ago(time.elapsed()));
                    content = content.child(div().text_xs().text_color(cx.theme().warning).child(text));
                }
                content = content.child(self.dashboard(state, data, width, cx).when(stale, |this| this.opacity(0.55)));
            }
        }
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .font_family(cx.theme().font_family.clone())
            .text_size(cx.theme().font_size)
            .child(self.title_bar(width, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(div().size_full().overflow_y_scrollbar().child(content.child(self.log_panel(cx)))),
            )
    }
}

fn card(cx: &App) -> Div {
    v_flex()
        .min_w_0()
        .p_4()
        .rounded(cx.theme().radius_lg)
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().group_box)
}
