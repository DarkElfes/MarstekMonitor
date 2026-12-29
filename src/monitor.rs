//! Polls one Marstek device on its own thread and reports UI-ready snapshots.

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use serde_json::{Value, json};

use crate::protocol::{Client, Error, ErrorKindTag, LocalPort, Object};
use crate::scaling::{normalize_battery, number, scale_object};

const MAX_BACKOFF: Duration = Duration::from_secs(60);
const POWER_AVERAGE: Duration = Duration::from_secs(5 * 60);
/// Below this the battery counts as idle and no time is estimated.
const IDLE_W: f64 = 20.;

#[derive(Clone, Debug)]
pub struct Config {
    pub target: SocketAddr,
    pub local_port: LocalPort,
    pub poll: Duration,
    pub timeout: Duration,
    /// Pause between two requests.
    pub gap: Duration,
    pub reserve_soc: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Online,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug)]
pub enum Event {
    State(Box<State>),
    Log(Level, String),
}

#[derive(Clone, Debug)]
pub struct State {
    pub status: Status,
    pub target: SocketAddr,
    pub local_port: Option<u16>,
    pub device: Option<DeviceInfo>,
    pub wifi: Option<Wifi>,
    /// The last known data; kept while offline.
    pub data: Option<Data>,
    pub unsupported: HashSet<&'static str>,
    pub last_update: Option<Instant>,
    pub last_error: Option<Error>,
    /// Failed polls in a row.
    pub failures: u32,
    pub next_poll: Option<Instant>,
    pub polling: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceInfo {
    pub model: String,
    pub firmware: Option<i64>,
    pub wifi_name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wifi {
    pub ssid: Option<String>,
    pub rssi: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Data {
    pub soc: Option<f64>,
    /// > 0 charging, < 0 discharging, as the device reports it (the HA integration has the same convention).
    pub battery_power: Option<f64>,
    /// The firmware does not report the battery power; it was derived from the AC side.
    pub battery_power_estimated: bool,
    pub temperature: Option<f64>,
    pub remaining_wh: Option<f64>,
    pub rated_wh: Option<f64>,
    pub charge_allowed: Option<bool>,
    pub discharge_allowed: Option<bool>,
    pub pv: Option<Pv>,
    pub ongrid_power: Option<f64>,
    pub offgrid_power: Option<f64>,
    pub mode: Option<String>,
    pub meter: Option<Meter>,
    pub totals: Totals,
    pub eta: Option<Eta>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pv {
    pub power: Option<f64>,
    pub voltage: Option<f64>,
    pub current: Option<f64>,
}

/// The CT meter; > 0 importing from the grid, < 0 exporting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Meter {
    pub connected: bool,
    pub total: Option<f64>,
    pub phases: [Option<f64>; 3],
}

/// Energy counters, Wh.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub pv: Option<f64>,
    pub grid_out: Option<f64>,
    pub grid_in: Option<f64>,
    pub load: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eta {
    pub minutes: f64,
    /// Discharging counts down to the reserve, charging up to 100.
    pub target_soc: f64,
    pub average_power: f64,
}

/// The Open API has no "time remaining" field, so it is computed here:
///   discharging: (remaining Wh − reserve SOC × rated Wh) / |average power|
///   charging:    (rated Wh − remaining Wh) / average power
/// Inverter losses and the slower charge near 100 % are ignored, so it is an estimate.
pub fn estimate_time(data: &Data, average_power: Option<f64>, reserve_soc: f64) -> Option<Eta> {
    let average_power = average_power.filter(|p| p.abs() >= IDLE_W)?;
    let rated = data.rated_wh.filter(|wh| *wh > 0.)?;
    let remaining = data.remaining_wh.or(data.soc.map(|soc| soc / 100. * rated))?;
    let (energy, target_soc) = if average_power < 0. {
        (remaining - reserve_soc / 100. * rated, reserve_soc)
    } else {
        (rated - remaining, 100.)
    };
    Some(Eta { minutes: (energy / average_power.abs() * 60.).max(0.), target_soc, average_power })
}

/// A running poll loop; dropping it stops it.
pub struct Monitor {
    cancelled: Arc<AtomicBool>,
    wake: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    /// Starts polling. `previous` is stopped first, so that its local port is free again.
    /// The events of every monitor come through a channel of its own.
    pub fn start(config: Config, previous: Option<Monitor>) -> (Self, Receiver<Event>) {
        let (events, receiver) = async_channel::unbounded();
        let (wake, wakes) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let previous = previous.and_then(|mut monitor| {
            monitor.cancelled.store(true, Ordering::Relaxed);
            monitor.thread.take()
        });
        let poller = Poller::new(config, events, cancelled.clone());
        let thread = thread::Builder::new()
            .name("monitor".into())
            .spawn(move || {
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                poller.run(&wakes);
            })
            .expect("cannot start a thread");
        (Self { cancelled, wake, thread: Some(thread) }, receiver)
    }

    /// Polls right away instead of waiting for the next turn.
    pub fn poll_now(&self) {
        let _ = self.wake.send(());
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        let _ = self.wake.send(());
    }
}

struct Poller {
    config: Config,
    events: Sender<Event>,
    cancelled: Arc<AtomicBool>,
    client: Option<Client>,
    state: State,
    cycle: u32,
    /// The device has answered in this poll, or did in the previous one.
    reachable: bool,
    power_samples: VecDeque<(Instant, f64)>,
    /// Last answers of the optional methods.
    last_optional: HashMap<&'static str, Object>,
}

impl Poller {
    fn new(config: Config, events: Sender<Event>, cancelled: Arc<AtomicBool>) -> Self {
        let state = State {
            status: Status::Connecting,
            target: config.target,
            local_port: None,
            device: None,
            wifi: None,
            data: None,
            unsupported: HashSet::new(),
            last_update: None,
            last_error: None,
            failures: 0,
            next_poll: None,
            polling: false,
        };
        Self {
            config,
            events,
            cancelled,
            client: None,
            state,
            cycle: 0,
            reachable: false,
            power_samples: VecDeque::new(),
            last_optional: HashMap::new(),
        }
    }

    fn run(mut self, wakes: &mpsc::Receiver<()>) {
        while !self.cancelled.load(Ordering::Relaxed) {
            self.state.polling = true;
            self.emit();
            let result = self.poll();
            if self.cancelled.load(Ordering::Relaxed) {
                return;
            }
            match result {
                Ok(()) => {
                    self.state.status = Status::Online;
                    self.state.failures = 0;
                    self.state.last_error = None;
                    self.state.last_update = Some(Instant::now());
                }
                Err(error) => {
                    self.state.status = Status::Offline;
                    self.state.failures += 1;
                    self.log(Level::Error, format!("{error} (attempt {})", self.state.failures));
                    self.state.last_error = Some(error);
                }
            }
            self.cycle += 1;
            self.state.polling = false;
            let delay = self.delay();
            self.state.next_poll = Some(Instant::now() + delay);
            while wakes.try_recv().is_ok() {} // asked for during this poll: that was it
            self.emit();
            if wakes.recv_timeout(delay) == Err(RecvTimeoutError::Disconnected) {
                return;
            }
        }
    }

    /// The poll interval, growing up to a minute while the device does not answer.
    fn delay(&self) -> Duration {
        match self.state.failures {
            0 => self.config.poll,
            n => (Duration::from_secs(5) * 2u32.pow((n - 1).min(10))).max(self.config.poll).min(MAX_BACKOFF),
        }
    }

    fn emit(&self) {
        let _ = self.events.try_send(Event::State(Box::new(self.state.clone())));
    }

    fn log(&self, level: Level, text: impl Into<String>) {
        let _ = self.events.try_send(Event::Log(level, text.into()));
    }

    /// UDP packets get lost now and then: while the device is there, a timed-out request is retried once.
    /// Otherwise this fails fast, so that the error shows up quickly.
    fn call(&mut self, method: &str, params: Value) -> Result<Object, Error> {
        if self.client.is_none() {
            let Config { target, local_port, timeout, gap, .. } = self.config;
            let client = Client::open(target, local_port, timeout, gap, self.cancelled.clone())?;
            self.state.local_port = client.local_port();
            self.client = Some(client);
        }
        let client = self.client.as_mut().unwrap();
        let result = client.request(method, params.clone());
        match result {
            Err(e) if e.kind == ErrorKindTag::Timeout && (self.reachable || self.state.status == Status::Online) => {
                let _ = self.events.try_send(Event::Log(Level::Debug, format!("{e} — retrying")));
                client.request(method, params)
            }
            result => result,
        }
    }

    fn status(&mut self, method: &str) -> Result<Object, Error> {
        self.call(method, json!({ "id": 0 }))
    }

    /// A method the model may not have, in which case it is not asked for again.
    fn optional(&mut self, method: &'static str) -> Option<Object> {
        if self.state.unsupported.contains(method) {
            return None;
        }
        match self.status(method) {
            Ok(result) => Some(result),
            Err(Error { kind: ErrorKindTag::Rpc(-32601 | -32600), .. }) => {
                self.state.unsupported.insert(method);
                self.log(Level::Info, format!("{method} not supported by this device"));
                None
            }
            Err(Error { kind: ErrorKindTag::Closed, .. }) => None,
            Err(e) => {
                self.log(Level::Warn, e.message);
                None
            }
        }
    }

    /// The device drops a request now and then even after a retry. Mode, CT and PV change slowly, so a missed
    /// answer keeps the last known value instead of showing "unknown".
    fn optional_or_last(&mut self, method: &'static str) -> Option<Object> {
        if let Some(result) = self.optional(method) {
            self.last_optional.insert(method, result);
        }
        self.last_optional.get(method).cloned()
    }

    fn poll(&mut self) -> Result<(), Error> {
        self.reachable = false;
        // if both of these fail, the device is unreachable
        let es = self.status("ES.GetStatus");
        self.reachable = es.is_ok();
        let battery = self.status("Bat.GetStatus");
        let (mut es, mut battery) = match (es, battery) {
            (Err(e), Err(_)) => return Err(e),
            (es, battery) => {
                for e in [es.as_ref().err(), battery.as_ref().err()].into_iter().flatten() {
                    self.log(Level::Warn, e.message.clone());
                }
                (es.ok(), battery.ok())
            }
        };
        self.reachable = true;

        if self.state.device.is_none() || self.cycle.is_multiple_of(20) {
            match self.call("Marstek.GetDevice", json!({ "ble_mac": "0" })) {
                Ok(device) => {
                    self.state.device = Some(DeviceInfo {
                        model: text(&device, "device").unwrap_or_default(),
                        firmware: number(device.get("ver")).map(|v| v as i64),
                        wifi_name: text(&device, "wifi_name"),
                    });
                }
                Err(e) => self.log(Level::Warn, e.message),
            }
        }
        let device = self.state.device.clone().filter(|d| !d.model.is_empty());
        // the PV component exists only on Venus D (chapter 4 of the spec)
        if let Some(device) = &device
            && !device.model.to_lowercase().replace(' ', "").contains("venusd")
        {
            self.state.unsupported.insert("PV.GetStatus");
        }
        let mode = self.optional_or_last("ES.GetMode");
        let meter = self.optional_or_last("EM.GetStatus");
        let pv = self.optional_or_last("PV.GetStatus");
        if self.cycle.is_multiple_of(10)
            && let Some(wifi) = self.optional("Wifi.GetStatus")
        {
            self.state.wifi = Some(Wifi { ssid: text(&wifi, "ssid"), rssi: number(wifi.get("rssi")) });
        }

        let scaling = device.as_ref().and_then(|d| Some((d.model.as_str(), d.firmware?)));
        if let Some(es) = &mut es {
            scale_object(es, scaling);
        }
        if let Some(battery) = &mut battery {
            scale_object(battery, scaling);
            normalize_battery(battery);
        }
        let mut data = build(es, battery, mode, meter, pv);
        data.eta = estimate_time(&data, self.average_power(data.battery_power), self.config.reserve_soc);
        self.state.data = Some(data);
        if self.state.status != Status::Online {
            let name = device.map(|d| match d.firmware {
                Some(firmware) => format!(" ({}, fw {firmware})", d.model),
                None => format!(" ({})", d.model),
            });
            self.log(Level::Info, format!("Connected to {}{}", self.config.target, name.unwrap_or_default()));
        }
        Ok(())
    }

    /// Average battery power over the last few minutes, so that the time estimate does not jump with every kettle
    /// switched on. Only samples of the current direction count.
    fn average_power(&mut self, power: Option<f64>) -> Option<f64> {
        let now = Instant::now();
        self.power_samples.extend(power.map(|p| (now, p)));
        while self.power_samples.front().is_some_and(|(t, _)| now - *t > POWER_AVERAGE) {
            self.power_samples.pop_front();
        }
        let sign = |p: f64| if p == 0. { 0. } else { p.signum() };
        let last = sign(self.power_samples.back()?.1);
        let same: Vec<f64> = self.power_samples.iter().map(|(_, p)| *p).filter(|p| sign(*p) == last).collect();
        Some(same.iter().sum::<f64>() / same.len() as f64)
    }
}

fn text(object: &Object, key: &str) -> Option<String> {
    object.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
}

fn build(
    es: Option<Object>,
    battery: Option<Object>,
    mode: Option<Object>,
    meter: Option<Object>,
    pv: Option<Object>,
) -> Data {
    let get = |object: &Option<Object>, key: &str| number(object.as_ref().and_then(|o| o.get(key)));
    let flag = |key: &str| battery.as_ref().and_then(|o| o.get(key)).and_then(Value::as_bool);

    let pv_power = get(&pv, "pv_power").or(get(&es, "pv_power"));
    let ongrid_power = get(&es, "ongrid_power").or(get(&mode, "ongrid_power"));
    let offgrid_power = get(&es, "offgrid_power").or(get(&mode, "offgrid_power"));
    // Some firmware (seen on VenusE 3.0 fw 148) has no bat_power. Then it is estimated from the AC side: whatever
    // goes out to on-grid/off-grid beyond PV comes from the battery.
    let reported = get(&es, "bat_power");
    let estimated = (ongrid_power.is_some() || offgrid_power.is_some())
        .then(|| pv_power.unwrap_or(0.) - ongrid_power.unwrap_or(0.) - offgrid_power.unwrap_or(0.));
    Data {
        soc: get(&battery, "soc").or(get(&es, "bat_soc")).or(get(&mode, "bat_soc")),
        battery_power: reported.or(estimated),
        battery_power_estimated: reported.is_none() && estimated.is_some(),
        temperature: get(&battery, "bat_temp"),
        remaining_wh: get(&battery, "bat_capacity"),
        rated_wh: get(&battery, "rated_capacity").or(get(&es, "bat_cap")),
        charge_allowed: flag("charg_flag"),
        discharge_allowed: flag("dischrg_flag"),
        pv: (pv.is_some() || pv_power.is_some_and(|p| p > 0.)).then(|| Pv {
            power: pv_power,
            voltage: get(&pv, "pv_voltage"),
            current: get(&pv, "pv_current"),
        }),
        ongrid_power,
        offgrid_power,
        mode: mode.as_ref().and_then(|o| text(o, "mode")),
        meter: meter.is_some().then(|| Meter {
            connected: get(&meter, "ct_state") == Some(1.),
            total: get(&meter, "total_power"),
            phases: ["a_power", "b_power", "c_power"].map(|key| get(&meter, key)),
        }),
        totals: Totals {
            pv: get(&es, "total_pv_energy"),
            grid_out: get(&es, "total_grid_output_energy"),
            grid_in: get(&es, "total_grid_input_energy"),
            load: get(&es, "total_load_energy"),
        },
        eta: None,
    }
}
