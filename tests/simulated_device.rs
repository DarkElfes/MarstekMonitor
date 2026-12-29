//! End-to-end checks of the client and the monitor against the simulator, over real UDP sockets.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_channel::Receiver;
use marstek_monitor::monitor::{Config, Data, Event, Monitor, State, Status, estimate_time};
use marstek_monitor::protocol::{Client, ErrorKindTag, LocalPort, discover};
use marstek_monitor::simulator::{Options, Simulator};
use serde_json::json;

const MS: Duration = Duration::from_millis(1);

fn simulator(model: &str, firmware: i64) -> Simulator {
    Simulator::start(Options { model: model.into(), firmware, latency: 5 * MS, ..Options::default() }).unwrap()
}

fn client(target: SocketAddr, timeout: Duration, gap: Duration) -> Client {
    Client::open(target, LocalPort::Fixed(0), timeout, gap, Arc::new(AtomicBool::new(false))).unwrap()
}

fn config(target: SocketAddr, poll: Duration, timeout: Duration) -> Config {
    Config { target, local_port: LocalPort::Fixed(0), poll, timeout, gap: Duration::ZERO, reserve_soc: 10. }
}

fn wait_for(events: &Receiver<Event>, limit: Duration, condition: impl Fn(&State) -> bool) -> State {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(Event::State(state)) if condition(&state) => return *state,
            Ok(_) => {}
            Err(_) => std::thread::sleep(5 * MS),
        }
    }
    panic!("timed out");
}

#[test]
fn client_reads_status_and_gets_method_not_found() {
    let sim = simulator("VenusE", 155);
    let mut client = client(sim.address, 1500 * MS, Duration::ZERO);
    let mut status = |method: &str| client.request(method, json!({ "id": 0 }));
    let es = status("ES.GetStatus").unwrap();
    assert!(["bat_soc", "ongrid_power", "bat_power"].iter().all(|key| es[*key].is_number()));
    assert!(status("Bat.GetStatus").unwrap()["rated_capacity"].as_f64().unwrap() > 0.);
    assert_eq!(status("Marstek.GetDevice").unwrap()["device"], "VenusE");
    assert_eq!(status("PV.GetStatus").unwrap_err().kind, ErrorKindTag::Rpc(-32601));
    assert!(status("EM.GetStatus").unwrap().contains_key("total_power"));
}

#[test]
fn client_times_out_against_a_silent_device() {
    let sim = simulator("VenusE", 155);
    sim.silent.store(true, Ordering::Relaxed);
    let start = Instant::now();
    let error = client(sim.address, 400 * MS, Duration::ZERO).request("ES.GetStatus", json!({})).unwrap_err();
    assert_eq!(error.kind, ErrorKindTag::Timeout);
    assert_eq!(error.message, format!("ES.GetStatus: no response from {} within 0.4s", sim.address));
    assert!(start.elapsed() < 1500 * MS);
}

#[test]
fn nobody_listening_is_a_timeout_too() {
    let address = simulator("VenusE", 155).address; // stopped right away
    std::thread::sleep(200 * MS);
    let error = client(address, 300 * MS, Duration::ZERO).request("ES.GetStatus", json!({})).unwrap_err();
    assert_eq!(error.kind, ErrorKindTag::Timeout);
}

#[test]
fn its_own_request_is_not_an_answer() {
    let port = std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    let cancelled = Arc::new(AtomicBool::new(false));
    let target = SocketAddr::from(([127, 0, 0, 1], port));
    let mut client = Client::open(target, LocalPort::Auto, 300 * MS, Duration::ZERO, cancelled).unwrap();
    assert_eq!(client.local_port(), Some(port), "talking to itself");
    assert_eq!(client.request("ES.GetStatus", json!({})).unwrap_err().kind, ErrorKindTag::Timeout);
}

#[test]
fn discovery_finds_the_simulator() {
    let sim = simulator("VenusD", 150);
    let found = discover(sim.address.port(), LocalPort::Fixed(0), 800 * MS, Some(sim.address)).unwrap();
    let device = found.iter().find(|d| d.address == sim.address).expect("simulator not found");
    assert_eq!((device.model.as_str(), device.firmware), ("VenusD", Some(150)));
    assert_eq!(found.iter().filter(|d| d.address == sim.address).count(), 1, "repeated answers count once");
}

#[test]
fn monitor_goes_online_then_offline_and_recovers() {
    let sim = simulator("VenusD", 155);
    let (monitor, events) = Monitor::start(config(sim.address, 300 * MS, 300 * MS), None);
    let online = wait_for(&events, 3000 * MS, |s| s.status == Status::Online);
    let data = online.data.unwrap();
    assert!((0. ..=100.).contains(&data.soc.unwrap()));
    assert!(data.meter.unwrap().connected && data.pv.is_some() && data.mode.is_some());
    assert_eq!(online.device.unwrap().model, "VenusD");

    sim.silent.store(true, Ordering::Relaxed);
    let offline = wait_for(&events, 5000 * MS, |s| s.status == Status::Offline);
    assert_eq!(offline.last_error.unwrap().kind, ErrorKindTag::Timeout);
    assert!(offline.data.is_some(), "the last known data is kept while offline");

    sim.silent.store(false, Ordering::Relaxed);
    monitor.poll_now(); // the next automatic attempt is 5 s away
    wait_for(&events, 2000 * MS, |s| s.status == Status::Online);
}

#[test]
fn monitor_survives_packet_loss_and_knows_venus_e_has_no_pv() {
    let options = Options { drop_rate: 0.3, latency: 5 * MS, ..Options::default() };
    let sim = Simulator::start(options).unwrap();
    let (monitor, events) = Monitor::start(config(sim.address, 200 * MS, 200 * MS), None);
    let deadline = Instant::now() + 15000 * MS;
    let state = loop {
        monitor.poll_now(); // skips the back-off after an unlucky poll
        if let Ok(Event::State(state)) = events.recv_blocking()
            && state.status == Status::Online
            && state.device.is_some()
        {
            break state;
        }
        assert!(Instant::now() < deadline, "never came online");
    };
    assert!(state.unsupported.contains("PV.GetStatus"));
}

#[test]
fn a_device_that_ignores_hasty_requests_needs_the_gap() {
    let options = Options { gap: 300 * MS, latency: 5 * MS, ..Options::default() };
    let sim = Simulator::start(options).unwrap();
    let answered = |gap: Duration| {
        let mut client = client(sim.address, 250 * MS, gap);
        (0..4).filter(|_| client.request("Bat.GetStatus", json!({ "id": 0 })).is_ok()).count()
    };
    assert!(answered(Duration::ZERO) < 4, "expected losses without a gap");
    std::thread::sleep(400 * MS);
    assert_eq!(answered(400 * MS), 4);
}

#[test]
fn battery_power_is_estimated_when_the_firmware_leaves_it_out() {
    let sim = simulator("VenusE 3.0", 148);
    let (_monitor, events) = Monitor::start(config(sim.address, 1000 * MS, 500 * MS), None);
    let data = wait_for(&events, 3000 * MS, |s| s.status == Status::Online).data.unwrap();
    assert!(data.battery_power_estimated);
    assert_eq!(data.battery_power.unwrap(), -(data.ongrid_power.unwrap() + data.offgrid_power.unwrap()));
}

#[test]
fn a_dropped_mode_answer_keeps_the_last_known_mode() {
    let sim = simulator("VenusE", 155);
    let (_monitor, events) = Monitor::start(config(sim.address, 100 * MS, 150 * MS), None);
    wait_for(&events, 3000 * MS, |s| s.status == Status::Online);
    sim.muted.lock().unwrap().insert("ES.GetMode".into());
    let started = Instant::now();
    // two whole polls after muting
    for _ in 0..3 {
        let since = Instant::now();
        let state = wait_for(&events, 5000 * MS, |s| !s.polling && s.last_update.is_some_and(|t| t > since));
        assert_eq!(state.status, Status::Online);
        assert_eq!(state.data.unwrap().mode.as_deref(), Some("Auto"));
    }
    assert!(started.elapsed() > 600 * MS, "the mode requests were really lost");
}

#[test]
fn restarting_frees_the_local_port_first() {
    let sim = simulator("VenusE", 155);
    let free = std::net::UdpSocket::bind("0.0.0.0:0").unwrap().local_addr().unwrap().port();
    let config = Config { local_port: LocalPort::Fixed(free), ..config(sim.address, 1000 * MS, 500 * MS) };
    let (first, events) = Monitor::start(config.clone(), None);
    wait_for(&events, 3000 * MS, |s| s.status == Status::Online);
    let (_second, events) = Monitor::start(config, Some(first));
    let state = wait_for(&events, 3000 * MS, |s| s.status != Status::Connecting);
    assert_eq!((state.status, state.local_port), (Status::Online, Some(free)));
}

#[test]
fn time_remaining() {
    // real device numbers: 2365 Wh of 5120 Wh, ~290 W out, 10 % reserve -> (2365 - 512) / 290 h ≈ 383 min
    let data = Data { soc: Some(46.), remaining_wh: Some(2365.), rated_wh: Some(5120.), ..Data::default() };
    let discharge = estimate_time(&data, Some(-290.), 10.).unwrap();
    assert_eq!(discharge.target_soc, 10.);
    assert!((discharge.minutes - (2365. - 512.) / 290. * 60.).abs() < 1e-9);
    let charge = estimate_time(&data, Some(1000.), 10.).unwrap();
    assert_eq!(charge.target_soc, 100.);
    assert!((charge.minutes - (5120. - 2365.) / 1000. * 60.).abs() < 1e-9);
    assert_eq!(estimate_time(&data, Some(5.), 10.), None);
    let low = Data { soc: Some(5.), remaining_wh: Some(256.), ..data };
    assert_eq!(estimate_time(&low, Some(-300.), 10.).unwrap().minutes, 0.);
    // without bat_capacity it falls back to SOC x rated
    let no_capacity = Data { soc: Some(50.), rated_wh: Some(2000.), ..Data::default() };
    assert!((estimate_time(&no_capacity, Some(-500.), 0.).unwrap().minutes - 120.).abs() < 1e-9);
}
