//! A fake Marstek device: answers the Open API over UDP with plausible, changing values. The demo mode runs it
//! inside the app, `marstek-simulator` as a separate process.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use std::{f64::consts::PI, io, thread};

use serde_json::{Value, json};

use crate::protocol::receive;
use crate::scaling::{hardware_version, unscale};

const METHODS: [&str; 8] = [
    "Marstek.GetDevice",
    "Wifi.GetStatus",
    "BLE.GetStatus",
    "Bat.GetStatus",
    "ES.GetStatus",
    "ES.GetMode",
    "ES.SetMode",
    "EM.GetStatus",
];

pub struct Options {
    pub host: Ipv4Addr,
    pub port: u16,
    pub model: String,
    pub firmware: i64,
    pub latency: Duration,
    /// Share of requests to lose, 0..1.
    pub drop_rate: f64,
    /// Like the real device, ignore requests arriving sooner than this after the previous reply.
    pub gap: Duration,
    /// Never answer.
    pub silent: bool,
    pub log: Option<fn(String)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            host: Ipv4Addr::LOCALHOST,
            port: 0,
            model: "VenusE".into(),
            firmware: 155,
            latency: Duration::from_millis(40),
            drop_rate: 0.,
            gap: Duration::ZERO,
            silent: false,
            log: None,
        }
    }
}

/// A running simulator; dropping it stops it.
pub struct Simulator {
    pub address: SocketAddr,
    pub silent: Arc<AtomicBool>,
    /// Methods that are never answered.
    pub muted: Arc<Mutex<HashSet<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Simulator {
    pub fn start(options: Options) -> io::Result<Self> {
        let socket = UdpSocket::bind((options.host, options.port))?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        let address = socket.local_addr()?;
        let silent = Arc::new(AtomicBool::new(options.silent));
        let muted = Arc::new(Mutex::new(HashSet::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::Builder::new().name("simulator".into()).spawn({
            let (silent, muted, stop) = (silent.clone(), muted.clone(), stop.clone());
            move || serve(socket, Device::new(options), &silent, &muted, &stop)
        })?;
        Ok(Self { address, silent, muted, stop, thread: Some(thread) })
    }

    /// Blocks until the simulator ends, which it does only on a socket error.
    pub fn wait(mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Simulator {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed); // the thread notices within its read timeout
    }
}

fn serve(
    socket: UdpSocket,
    mut device: Device,
    silent: &AtomicBool,
    muted: &Mutex<HashSet<String>>,
    stop: &AtomicBool,
) {
    let log = device.options.log.unwrap_or(|_| ());
    let mut last_reply: Option<Instant> = None;
    let mut buf = [0; 8192];
    while !stop.load(Ordering::Relaxed) {
        let (packet, from) = match receive(&socket, &mut buf) {
            Ok(Some(received)) => received,
            Ok(None) => continue,
            Err(e) => return log(format!("socket error: {e}")),
        };
        if silent.load(Ordering::Relaxed) {
            continue;
        }
        if last_reply.is_some_and(|t| t.elapsed() < device.options.gap) {
            log(format!("busy  <- {from} (request too soon, ignored)"));
            continue;
        }
        if fastrand::f64() < device.options.drop_rate {
            log(format!("drop  <- {from}"));
            continue;
        }
        let request = serde_json::from_slice::<Value>(packet).ok();
        let method = request.as_ref().and_then(|r| r["method"].as_str()).unwrap_or("?");
        if muted.lock().unwrap().contains(method) {
            continue;
        }
        log(format!("{method} <- {from}"));
        let reply = device.reply(request.as_ref());
        thread::sleep(device.options.latency);
        let _ = socket.send_to(reply.to_string().as_bytes(), from);
        last_reply = Some(Instant::now());
    }
}

struct Device {
    options: Options,
    mac: String,
    has_pv: bool,
    started: Instant,
    last_tick: Instant,
    mode: String,
    passive_power: f64,
    soc: f64,
    rated_wh: f64,
    battery: f64,
    // energy counters, Wh
    pv_wh: f64,
    grid_out_wh: f64,
    grid_in_wh: f64,
}

struct Power {
    pv: f64,
    battery: f64,
    ongrid: f64,
    grid: f64,
}

impl Device {
    fn new(options: Options) -> Self {
        let model = options.model.to_lowercase().replace(' ', "");
        Self {
            mac: format!("ACD829{:06X}", fastrand::u32(..0x100_0000)),
            has_pv: model.contains("venusd"),
            rated_wh: if model.contains("venuse") { 5120. } else { 2560. },
            options,
            started: Instant::now(),
            last_tick: Instant::now(),
            mode: "Auto".into(),
            passive_power: 0.,
            soc: 63.,
            battery: 0.,
            pv_wh: 182_400.,
            grid_out_wh: 431_900.,
            grid_in_wh: 512_300.,
        }
    }

    /// Household load, a sun curve, and the battery following the "Auto" (zero-export) logic.
    fn tick(&mut self) -> Power {
        let hours = self.last_tick.elapsed().as_secs_f64() / 3600.;
        self.last_tick = Instant::now();
        let t = self.started.elapsed().as_secs_f64();
        let now = jiff::ZonedDateTime::now();
        let hour = f64::from(now.hour()) + f64::from(now.minute()) / 60.;
        let sun = ((hour - 6.) / 14. * PI).sin().max(0.) * f64::from(u8::from((6. ..=20.).contains(&hour)));
        let pv = if self.has_pv { (sun * 1400. + (t / 7.).sin() * 40. * sun).round() } else { 0. };
        let kettle = if (t / 61.).sin() > 0.8 { 1500. } else { 0. };
        let load = (380. + 220. * (t / 23.).sin() + 120. * (t / 5.3).sin() + kettle).round();
        // without own PV, solar from a separate inverter shows up on the CT as export
        let external_solar = if self.has_pv { 0. } else { (sun * 900.).round() };
        // > 0 charging
        let mut battery = if self.mode == "Passive" {
            -self.passive_power
        } else {
            // the real controller follows the CT reading with a lag, so the grid never sits exactly at 0
            let target = (pv + external_solar - load).clamp(-2500., 2500.);
            (self.battery + 0.6 * (target - self.battery)).round()
        };
        if (battery > 0. && self.soc >= 100.) || (battery < 0. && self.soc <= 11.) {
            battery = 0.;
        }
        self.battery = battery;
        self.soc = (self.soc + battery * hours * 100. / self.rated_wh).clamp(0., 100.);
        let ongrid = pv - battery; // inverter AC side: > 0 feeding the house
        let grid = load - external_solar - ongrid; // CT: > 0 importing
        if grid > 0. {
            self.grid_in_wh += grid * hours;
        } else {
            self.grid_out_wh -= grid * hours;
        }
        self.pv_wh += pv * hours;
        Power { pv, battery, ongrid, grid }
    }

    fn reply(&mut self, request: Option<&Value>) -> Value {
        let src = format!("{}-{}", self.options.model.replace(' ', ""), self.mac);
        let id = request.map_or(Value::Null, |r| r["id"].clone());
        let error = |code: i64, message: &str| Err(json!({ "code": code, "message": message }));
        let result = match request {
            None => error(-32700, "Parse error"),
            Some(request) => match request["method"].as_str() {
                None => error(-32600, "Invalid Request"),
                Some(method) if METHODS.contains(&method) || (self.has_pv && method == "PV.GetStatus") => {
                    match self.result(method, &request["params"]) {
                        Some(result) => Ok(result),
                        None => error(-32602, "Invalid params"),
                    }
                }
                Some(_) => error(-32601, "Method not found"),
            },
        };
        match result {
            Ok(result) => json!({ "id": id, "src": src, "result": result }),
            Err(error) => json!({ "id": id, "src": src, "error": error }),
        }
    }

    fn result(&mut self, method: &str, params: &Value) -> Option<Value> {
        let p = self.tick();
        let (model, firmware) = (&self.options.model, self.options.firmware);
        let raw = |field: &str, value: f64| unscale(field, value, model, firmware);
        let soc = self.soc.round();
        Some(match method {
            "Marstek.GetDevice" => json!({
                "device": model, "ver": firmware, "ble_mac": self.mac,
                "wifi_mac": self.mac.chars().rev().collect::<String>(), "wifi_name": "SIM_HOME", "ip": "127.0.0.1",
            }),
            "Wifi.GetStatus" => json!({
                "id": 0, "ssid": "SIM_HOME", "rssi": -55 - fastrand::i32(0..=8), "sta_ip": "127.0.0.1",
                "sta_gate": "127.0.0.1", "sta_mask": "255.0.0.0", "sta_dns": "127.0.0.1",
            }),
            "BLE.GetStatus" => json!({ "id": 0, "state": "connect", "ble_mac": self.mac }),
            "Bat.GetStatus" => {
                let warmth = p.battery.abs() / 400. + (self.started.elapsed().as_secs_f64() / 60.).sin();
                json!({
                    "id": 0, "soc": soc, "charg_flag": soc < 100., "dischrg_flag": soc > 11.,
                    "bat_temp": ((24. + warmth) * 10.).round() / 10.,
                    "bat_capacity": raw("bat_capacity", (self.soc / 100. * self.rated_wh).round()),
                    "rated_capacity": self.rated_wh,
                })
            }
            "PV.GetStatus" => {
                let (voltage, current) = if p.pv > 0. { (38.5, (p.pv / 3.85).round() / 10.) } else { (0., 0.) };
                json!({ "id": 0, "pv_power": p.pv, "pv_voltage": voltage, "pv_current": current })
            }
            "ES.GetStatus" => {
                let mut es = json!({
                    "id": 0, "bat_soc": soc, "bat_cap": self.rated_wh, "pv_power": p.pv,
                    "ongrid_power": p.ongrid, "offgrid_power": 0, "bat_power": raw("bat_power", p.battery),
                    "total_pv_energy": self.pv_wh.round(),
                    "total_grid_output_energy": raw("total_grid_output_energy", self.grid_out_wh).round(),
                    "total_grid_input_energy": raw("total_grid_input_energy", self.grid_in_wh).round(),
                    "total_load_energy": 0,
                });
                // a real VenusE 3.0 (fw 148) leaves bat_power out
                if hardware_version(model) == "3.0" {
                    es.as_object_mut()?.remove("bat_power");
                }
                es
            }
            "ES.GetMode" => json!({
                "id": 0, "mode": self.mode, "ongrid_power": p.ongrid, "offgrid_power": 0, "bat_soc": soc,
            }),
            "ES.SetMode" => {
                let config = &params["config"];
                let mode = config["mode"].as_str().filter(|m| ["Auto", "AI", "Manual", "Passive"].contains(m))?;
                self.mode = mode.into();
                self.passive_power = config["passive_cfg"]["power"].as_f64().unwrap_or_default();
                json!({ "id": 0, "set_result": true })
            }
            "EM.GetStatus" => {
                let (a, b) = ((p.grid * 0.5).round(), (p.grid * 0.3).round());
                json!({
                    "id": 0, "ct_state": 1, "a_power": a, "b_power": b, "c_power": p.grid - a - b,
                    "total_power": p.grid,
                })
            }
            _ => return None,
        })
    }
}
