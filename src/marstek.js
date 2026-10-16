'use strict';
// Marstek Open API ("Local API") client: JSON-RPC over UDP.
// Spec: "Marstek Device Open API Rev 1.0" (2025-08-09).
//
// Notes from the field (Home Assistant integration jaapp/ha-marstek-local-api, MarsTip):
// - The device handles one request at a time, so requests are sent strictly sequentially.
// - It also ignores a request that arrives too soon after the previous one. Measured on a
//   VenusE 3.0 (fw 148): with 0–500 ms between requests every second one times out, with
//   1000 ms all succeed. HA uses 1 s as well. Hence minGapMs = 1000 by default.
// - Some firmware replies to UDP port 30000 instead of the request's source port, so by
//   default we bind the local socket to the device port and fall back to an ephemeral
//   port if it is taken.

const dgram = require('dgram');
const os = require('os');
const { EventEmitter } = require('events');

const DEFAULT_PORT = 30000;

class MarstekError extends Error {
  // code: TIMEOUT | RPC | NETWORK | PARSE | CLOSED
  constructor(code, message, extra = {}) {
    super(message);
    this.code = code;
    Object.assign(this, extra);
  }
}

// Binds a UDP socket. localPort: 'auto' (try preferredPort, then ephemeral) or a number (0 = ephemeral).
function bindSocket(localPort, preferredPort) {
  const tryBind = (port) =>
    new Promise((resolve, reject) => {
      const sock = dgram.createSocket({ type: 'udp4', reuseAddr: false });
      const onError = (err) => {
        sock.close();
        reject(err);
      };
      sock.once('error', onError);
      sock.bind(port, () => {
        sock.removeListener('error', onError);
        sock.setBroadcast(true);
        resolve(sock);
      });
    });

  if (localPort === 'auto') {
    return tryBind(preferredPort).catch(() => tryBind(0));
  }
  return tryBind(Number(localPort) || 0);
}

class MarstekClient extends EventEmitter {
  constructor({ host, port = DEFAULT_PORT, timeoutMs = 4000, localPort = 'auto', minGapMs = 1000 } = {}) {
    super();
    this.host = host;
    this.port = Number(port) || DEFAULT_PORT;
    this.timeoutMs = timeoutMs;
    this.localPort = localPort;
    this.minGapMs = minGapMs;
    this.lastDone = 0;
    this.socket = null;
    this.boundPort = null;
    this.nextId = 1;
    this.pending = new Map();
    this.queue = Promise.resolve();
  }

  async open() {
    if (this.socket) return;
    this.socket = await bindSocket(this.localPort, this.port);
    this.boundPort = this.socket.address().port;
    this.socket.on('message', (buf, rinfo) => this._onMessage(buf, rinfo));
    this.socket.on('error', (err) => this.emit('socket-error', err));
  }

  close() {
    for (const p of this.pending.values()) {
      clearTimeout(p.timer);
      p.reject(new MarstekError('CLOSED', 'Client closed'));
    }
    this.pending.clear();
    if (this.socket) {
      try {
        this.socket.close();
      } catch {}
      this.socket = null;
    }
  }

  _onMessage(buf, rinfo) {
    let msg;
    try {
      msg = JSON.parse(buf.toString('utf8'));
    } catch {
      this.emit('stray', { raw: buf.toString('utf8'), from: rinfo.address });
      return;
    }
    const p = this.pending.get(msg.id);
    if (!p) {
      this.emit('stray', { msg, from: rinfo.address });
      return;
    }
    this.pending.delete(msg.id);
    clearTimeout(p.timer);
    if (msg.error) {
      p.reject(
        new MarstekError('RPC', `${p.method}: ${msg.error.message || 'error'} (${msg.error.code})`, {
          rpcCode: msg.error.code,
          method: p.method,
        })
      );
    } else {
      p.resolve({ result: msg.result || {}, src: msg.src, from: rinfo.address });
    }
  }

  // Queues a request; resolves with { result, src, from }.
  request(method, params = { id: 0 }) {
    const run = async () => {
      const wait = this.lastDone + this.minGapMs - Date.now();
      if (wait > 0) await new Promise((r) => setTimeout(r, wait));
      try {
        return await this._send(method, params);
      } finally {
        this.lastDone = Date.now();
      }
    };
    const next = this.queue.then(run, run);
    this.queue = next.catch(() => {});
    return next;
  }

  async _send(method, params) {
    await this.open();
    // ids stay small: some firmware has trouble with large numbers. 0 is reserved for discovery.
    const id = this.nextId;
    this.nextId = this.nextId >= 9999 ? 1 : this.nextId + 1;
    const payload = Buffer.from(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(
          new MarstekError(
            'TIMEOUT',
            `${method}: no response from ${this.host}:${this.port} within ${this.timeoutMs / 1000}s`,
            { method }
          )
        );
      }, this.timeoutMs);
      this.pending.set(id, { resolve, reject, timer, method });
      this.socket.send(payload, this.port, this.host, (err) => {
        if (!err) return;
        clearTimeout(timer);
        this.pending.delete(id);
        reject(new MarstekError('NETWORK', `${method}: ${err.message}`, { method, sysCode: err.code }));
      });
    });
  }
}

// Directed broadcast addresses of all active IPv4 interfaces, plus the limited broadcast.
function broadcastAddresses() {
  const out = new Set(['255.255.255.255']);
  for (const list of Object.values(os.networkInterfaces())) {
    for (const ni of list || []) {
      if (ni.family !== 'IPv4' || ni.internal || !ni.netmask) continue;
      const ip = ni.address.split('.').map(Number);
      const mask = ni.netmask.split('.').map(Number);
      out.add(ip.map((b, i) => (b | (~mask[i] & 255)) & 255).join('.'));
    }
  }
  return [...out];
}

// Broadcasts Marstek.GetDevice and collects replies.
// extraTargets: [{ host, port }] to probe by unicast as well (used for the built-in simulator).
async function discover({ port = DEFAULT_PORT, timeoutMs = 4000, localPort = 'auto', extraTargets = [] } = {}) {
  const sock = await bindSocket(localPort, port);
  const found = new Map();
  sock.on('message', (buf, rinfo) => {
    let msg;
    try {
      msg = JSON.parse(buf.toString('utf8'));
    } catch {
      return;
    }
    const r = msg && msg.result;
    if (!r || !r.device) return;
    const key = r.ble_mac || r.wifi_mac || `${rinfo.address}:${rinfo.port}`;
    if (found.has(key)) return;
    found.set(key, {
      host: rinfo.address,
      port: rinfo.port,
      model: r.device,
      firmware: r.ver,
      ble_mac: r.ble_mac,
      wifi_mac: r.wifi_mac,
      wifi_name: r.wifi_name,
      reported_ip: r.ip,
      src: msg.src,
    });
  });
  sock.on('error', () => {});

  const msg = Buffer.from(JSON.stringify({ id: 0, method: 'Marstek.GetDevice', params: { ble_mac: '0' } }));
  const targets = [...broadcastAddresses().map((host) => ({ host, port })), ...extraTargets];
  const blast = () => {
    for (const t of targets) sock.send(msg, t.port, t.host, () => {});
  };
  // UDP is lossy and devices sometimes miss a single broadcast: send a few times.
  blast();
  const repeat = setInterval(blast, Math.max(500, Math.floor(timeoutMs / 3)));
  await new Promise((r) => setTimeout(r, timeoutMs));
  clearInterval(repeat);
  sock.close();
  return [...found.values()];
}

module.exports = { MarstekClient, MarstekError, discover, broadcastAddresses, DEFAULT_PORT };
