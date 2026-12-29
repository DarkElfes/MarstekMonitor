//! Marstek Open API ("Local API") client: JSON-RPC over UDP.
//! Spec: "Marstek Device Open API Rev 1.0" (2025-08-09).
//!
//! Notes from the field (Home Assistant integration jaapp/ha-marstek-local-api, MarsTip):
//! - The device handles one request at a time, so requests are sent strictly one after another.
//! - It also ignores a request that arrives too soon after the previous one. Measured on a VenusE 3.0 (fw 148):
//!   with 0–500 ms between requests every second one times out, with 1000 ms all succeed. HA uses 1 s as well.
//!   Hence [`DEFAULT_GAP`].
//! - Some firmware replies to UDP port 30000 instead of the request's source port, so by default the local socket
//!   is bound to the device port, falling back to an ephemeral one if it is taken.

use std::collections::BTreeSet;
use std::fmt;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

pub const DEFAULT_PORT: u16 = 30000;
pub const DEFAULT_GAP: Duration = Duration::from_millis(1000);
/// How often blocking waits look at the cancellation flag.
const TICK: Duration = Duration::from_millis(50);

pub type Object = Map<String, Value>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKindTag {
    Timeout,
    Network,
    /// The device answered with a JSON-RPC error of this code.
    Rpc(i64),
    /// The client was cancelled while waiting.
    Closed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: ErrorKindTag,
    pub message: String,
}

impl Error {
    fn new(kind: ErrorKindTag, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPort {
    /// The device port first, an ephemeral one if it is taken.
    Auto,
    /// 0 = ephemeral.
    Fixed(u16),
}

fn bind(local: LocalPort, preferred: u16) -> io::Result<UdpSocket> {
    let bind = |port| UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port));
    let socket = match local {
        LocalPort::Auto => bind(preferred).or_else(|_| bind(0))?,
        LocalPort::Fixed(port) => bind(port)?,
    };
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(TICK))?;
    Ok(socket)
}

/// Receives one datagram, or `None` if nothing came within a tick. Windows reports an ICMP "port unreachable"
/// caused by an earlier send as a failed receive; the device may still come up, so that is "nothing" as well.
pub(crate) fn receive<'a>(socket: &UdpSocket, buf: &'a mut [u8]) -> io::Result<Option<(&'a [u8], SocketAddr)>> {
    match socket.recv_from(buf) {
        Ok((len, from)) => Ok(Some((&buf[..len], from))),
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset) => {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

pub struct Client {
    socket: UdpSocket,
    target: SocketAddr,
    timeout: Duration,
    gap: Duration,
    /// When the previous exchange ended.
    last_done: Option<Instant>,
    next_id: u32,
    cancelled: Arc<AtomicBool>,
}

impl Client {
    pub fn open(
        target: SocketAddr,
        local: LocalPort,
        timeout: Duration,
        gap: Duration,
        cancelled: Arc<AtomicBool>,
    ) -> Result<Self, Error> {
        let socket = bind(local, target.port())
            .map_err(|e| Error::new(ErrorKindTag::Network, format!("Cannot open a local UDP port: {e}")))?;
        Ok(Self { socket, target, timeout, gap, last_done: None, next_id: 1, cancelled })
    }

    pub fn local_port(&self) -> Option<u16> {
        self.socket.local_addr().ok().map(|a| a.port())
    }

    fn check_cancelled(&self) -> Result<(), Error> {
        if self.cancelled.load(Ordering::Relaxed) {
            return Err(Error::new(ErrorKindTag::Closed, "Client closed"));
        }
        Ok(())
    }

    /// Sends a request and waits for its answer, keeping the pause the device needs between requests.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Object, Error> {
        if let Some(ready) = self.last_done.map(|t| t + self.gap) {
            loop {
                self.check_cancelled()?;
                let left = ready.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                std::thread::sleep(left.min(TICK));
            }
        }
        let result = self.exchange(method, params);
        self.last_done = Some(Instant::now());
        result
    }

    fn exchange(&mut self, method: &str, params: Value) -> Result<Object, Error> {
        let network = |e: io::Error| Error::new(ErrorKindTag::Network, format!("{method}: {e}"));
        // ids stay small: some firmware has trouble with large numbers. 0 is reserved for discovery.
        let id = self.next_id;
        self.next_id = if id >= 9999 { 1 } else { id + 1 };
        let payload = json!({ "id": id, "method": method, "params": params }).to_string();
        self.socket.send_to(payload.as_bytes(), self.target).map_err(network)?;

        let deadline = Instant::now() + self.timeout;
        let mut buf = [0; 8192];
        while Instant::now() < deadline {
            self.check_cancelled()?;
            let Some((packet, _)) = receive(&self.socket, &mut buf).map_err(network)? else { continue };
            // anything else is a late answer to a request already given up on, or not for us at all
            let Ok(Value::Object(mut message)) = serde_json::from_slice(packet) else { continue };
            // our own request comes back when the target is this very socket
            let is_answer = message.contains_key("result") || message.contains_key("error");
            if !is_answer || message.get("id").and_then(Value::as_u64) != Some(id.into()) {
                continue;
            }
            if let Some(error) = message.get("error").filter(|e| !e.is_null()) {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or_default();
                let text = error.get("message").and_then(Value::as_str).unwrap_or("error");
                return Err(Error::new(ErrorKindTag::Rpc(code), format!("{method}: {text} ({code})")));
            }
            return Ok(match message.remove("result") {
                Some(Value::Object(result)) => result,
                _ => Object::new(),
            });
        }
        let seconds = self.timeout.as_secs_f64();
        Err(Error::new(ErrorKindTag::Timeout, format!("{method}: no response from {} within {seconds}s", self.target)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundDevice {
    pub address: SocketAddr,
    pub model: String,
    pub firmware: Option<i64>,
    pub ble_mac: String,
}

/// Directed broadcast addresses of all active IPv4 interfaces, plus the limited broadcast.
pub fn broadcast_addresses() -> Vec<Ipv4Addr> {
    let mut out = BTreeSet::from([Ipv4Addr::BROADCAST]);
    for interface in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(v4) = &interface.addr
            && !interface.is_loopback()
        {
            out.insert(Ipv4Addr::from_bits(v4.ip.to_bits() | !v4.netmask.to_bits()));
        }
    }
    out.into_iter().collect()
}

/// Broadcasts `Marstek.GetDevice` and collects the replies.
/// `extra` targets are probed directly as well: that is how the built-in simulator is found.
pub fn discover(
    port: u16,
    local: LocalPort,
    timeout: Duration,
    extra: Option<SocketAddr>,
) -> Result<Vec<FoundDevice>, String> {
    let socket = bind(local, port).map_err(|e| e.to_string())?;
    let request = json!({ "id": 0, "method": "Marstek.GetDevice", "params": { "ble_mac": "0" } }).to_string();
    let targets: Vec<SocketAddr> = broadcast_addresses().into_iter().map(|ip| (ip, port).into()).chain(extra).collect();

    let mut found: Vec<(String, FoundDevice)> = Vec::new();
    let mut buf = [0; 8192];
    let start = Instant::now();
    // UDP is lossy and devices sometimes miss a single broadcast: send a few times
    let repeat = (timeout / 3).max(Duration::from_millis(500));
    let mut next_blast = start;
    while start.elapsed() < timeout {
        if Instant::now() >= next_blast {
            next_blast += repeat;
            for target in &targets {
                let _ = socket.send_to(request.as_bytes(), target); // an interface may be down; the others still count
            }
        }
        let Some((packet, from)) = receive(&socket, &mut buf).map_err(|e| e.to_string())? else { continue };
        let Ok(message) = serde_json::from_slice::<Value>(packet) else { continue };
        let result = &message["result"];
        let text = |key: &str| result[key].as_str().unwrap_or_default().to_owned();
        let model = text("device");
        if model.is_empty() {
            continue;
        }
        let key = [text("ble_mac"), text("wifi_mac"), from.to_string()].into_iter().find(|k| !k.is_empty()).unwrap();
        if found.iter().all(|(known, _)| *known != key) {
            let firmware = result["ver"].as_i64();
            found.push((key, FoundDevice { address: from, model, firmware, ble_mac: text("ble_mac") }));
        }
    }
    Ok(found.into_iter().map(|(_, device)| device).collect())
}
