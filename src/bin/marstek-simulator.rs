//! A fake battery on the network, for trying the app without a real one.

use std::process::exit;
use std::str::FromStr;
use std::time::Duration;

use marstek_monitor::simulator::{Options, Simulator};

const HELP: &str = "\
marstek-simulator [options]
  --port 30000     UDP port to listen on
  --host 0.0.0.0   address to listen on
  --model VenusE   VenusD has PV; \"VenusE 3.0\" leaves out bat_power like the real one
  --fw 155         firmware version, which decides the units
  --latency 40     ms before every reply
  --gap 800        ignore requests sooner than this many ms after the last reply, like the real device
  --drop 0         share of requests to lose, 0..1
  --silent         never answer";

fn value<T: FromStr>(name: &str, value: Option<String>) -> T {
    value.and_then(|v| v.parse().ok()).unwrap_or_else(|| {
        eprintln!("{name} needs a valid value\n\n{HELP}");
        exit(2)
    })
}

fn main() {
    let mut options = Options {
        host: [0, 0, 0, 0].into(),
        port: 30000,
        gap: Duration::from_millis(800),
        log: Some(|line| println!("{} {line}", jiff::ZonedDateTime::now().strftime("%H:%M:%S"))),
        ..Options::default()
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut next = || args.next();
        match arg.as_str() {
            "--port" => options.port = value(&arg, next()),
            "--host" => options.host = value(&arg, next()),
            "--model" => options.model = value(&arg, next()),
            "--fw" => options.firmware = value(&arg, next()),
            "--latency" => options.latency = Duration::from_millis(value(&arg, next())),
            "--gap" => options.gap = Duration::from_millis(value(&arg, next())),
            "--drop" => options.drop_rate = value(&arg, next()),
            "--silent" => options.silent = true,
            "--help" | "-h" => return println!("{HELP}"),
            _ => {
                eprintln!("Unknown option {arg}\n\n{HELP}");
                exit(2)
            }
        }
    }
    let name = format!("{}, fw {}", options.model, options.firmware);
    match Simulator::start(options) {
        Ok(simulator) => {
            println!("Marstek simulator ({name}) listening on udp {}", simulator.address);
            simulator.wait();
        }
        Err(e) => {
            eprintln!("Cannot listen: {e}");
            exit(1)
        }
    }
}
