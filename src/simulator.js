'use strict';
// Fake Marstek device: answers Marstek Open API JSON-RPC over UDP with plausible, changing values.
// Usage (CLI):  node src/simulator.js [--port 30000] [--host 0.0.0.0] [--model "VenusE"] [--fw 155]
//               [--latency 40] [--drop 0] [--gap 800] [--silent]
//   --gap 800    ignore requests that come sooner than 800 ms after the last reply (real-device quirk)
//   --drop 0.2   drop 20% of requests (to test timeouts/retries)
//   --silent     never answer (simulates the MarsTip "os error 10060" situation)
// Also used in-process by the app's demo mode.

const dgram = require('dgram');
const { unscale, hardwareVersion } = require('./scaling');

const METHODS_BY_MODEL = {
  base: ['Marstek.GetDevice', 'Wifi.GetStatus', 'BLE.GetStatus', 'Bat.GetStatus', 'ES.GetStatus', 'ES.GetMode', 'ES.SetMode', 'EM.GetStatus'],
  venusd: ['PV.GetStatus'],
};

class Simulator {
  // gapMs: like the real device, ignore requests arriving sooner than this after the previous reply.
  constructor({ host = '0.0.0.0', port = 30000, model = 'VenusE', firmware = 155, latencyMs = 40, dropRate = 0, gapMs = 0, silent = false, log = () => {} } = {}) {
    Object.assign(this, { host, port, model, firmware, latencyMs, dropRate, gapMs, silent, log });
    this.lastReply = 0;
    this.socket = null;
    this.mac = 'ACD829' + Math.floor(Math.random() * 0xffffff).toString(16).padStart(6, '0').toUpperCase();
    this.started = Date.now();
    this.modeName = 'Auto';
    this.soc = 63;
    this.ratedWh = /venus\s*e/i.test(model) ? 5120 : 2560;
    this.totals = { pv: 182400, gridOut: 431900, gridIn: 512300, load: 0 };
    this.lastTick = Date.now();
    this.supported = new Set([...METHODS_BY_MODEL.base, ...(/venus\s*d/i.test(model) ? METHODS_BY_MODEL.venusd : [])]);
  }

  start() {
    return new Promise((resolve, reject) => {
      this.socket = dgram.createSocket({ type: 'udp4', reuseAddr: false });
      this.socket.once('error', reject);
      this.socket.on('message', (buf, rinfo) => this._handle(buf, rinfo));
      this.socket.bind(this.port, this.host, () => {
        this.socket.removeListener('error', reject);
        this.socket.on('error', (e) => this.log(`socket error: ${e.message}`));
        this.port = this.socket.address().port;
        resolve(this);
      });
    });
  }

  stop() {
    if (this.socket) this.socket.close();
    this.socket = null;
  }

  // Physical model: household load + sun curve + battery following "Auto" (zero-export) logic.
  _physics() {
    const now = Date.now();
    const dtH = (now - this.lastTick) / 3600000;
    this.lastTick = now;
    const t = (now - this.started) / 1000;
    const hour = new Date().getHours() + new Date().getMinutes() / 60;
    const sun = Math.max(0, Math.sin(((hour - 6) / 14) * Math.PI));
    const pv = /venus\s*d/i.test(this.model) ? Math.round(sun * 1400 + Math.sin(t / 7) * 40 * sun) : 0;
    const load = Math.round(380 + 220 * Math.sin(t / 23) + 120 * Math.sin(t / 5.3) + (Math.sin(t / 61) > 0.8 ? 1500 : 0));
    // Without own PV, solar from a separate inverter shows up on the CT as export.
    const externalSolar = pv ? 0 : Math.round(sun * 900);
    let bat; // > 0 charging
    if (this.modeName === 'Passive') bat = -(this.passivePower || 0);
    else {
      // The real controller follows the CT reading with a lag, so the grid never sits exactly at 0.
      const target = Math.max(-2500, Math.min(2500, pv + externalSolar - load));
      bat = Math.round((this.prevBat || 0) + 0.6 * (target - (this.prevBat || 0)));
    }
    if (bat > 0 && this.soc >= 100) bat = 0;
    if (bat < 0 && this.soc <= 11) bat = 0;
    this.prevBat = bat;
    this.soc = Math.max(0, Math.min(100, this.soc + (bat * dtH * 100) / this.ratedWh));
    const ongrid = Math.round(pv - bat); // inverter AC side: > 0 feeding the house
    const grid = Math.round(load - externalSolar - ongrid); // CT: > 0 importing
    if (grid > 0) this.totals.gridIn += grid * dtH;
    else this.totals.gridOut += -grid * dtH;
    this.totals.pv += pv * dtH;
    return { pv, load, bat, ongrid, grid, sun };
  }

  _result(method, params) {
    const p = this._physics();
    const u = (f, v) => unscale(f, v, this.model, this.firmware);
    const socInt = Math.round(this.soc);
    switch (method) {
      case 'Marstek.GetDevice':
        return { device: this.model, ver: this.firmware, ble_mac: this.mac, wifi_mac: this.mac.split('').reverse().join(''), wifi_name: 'SIM_HOME', ip: this.host === '0.0.0.0' ? '127.0.0.1' : this.host };
      case 'Wifi.GetStatus':
        return { id: 0, ssid: 'SIM_HOME', rssi: -55 - Math.round(Math.random() * 8), sta_ip: '127.0.0.1', sta_gate: '127.0.0.1', sta_mask: '255.0.0.0', sta_dns: '127.0.0.1' };
      case 'BLE.GetStatus':
        return { id: 0, state: 'connect', ble_mac: this.mac };
      case 'Bat.GetStatus':
        return {
          id: 0,
          soc: socInt,
          charg_flag: socInt < 100,
          dischrg_flag: socInt > 11,
          bat_temp: u('bat_temp', Math.round((24 + Math.abs(p.bat) / 400 + Math.sin(Date.now() / 60000)) * 10) / 10),
          bat_capacity: u('bat_capacity', Math.round((this.soc / 100) * this.ratedWh)),
          rated_capacity: this.ratedWh,
        };
      case 'PV.GetStatus':
        return { id: 0, pv_power: p.pv, pv_voltage: p.pv ? 38.5 : 0, pv_current: p.pv ? Math.round((p.pv / 38.5) * 10) / 10 : 0 };
      case 'ES.GetStatus': {
        const es = {
          id: 0,
          bat_soc: socInt,
          bat_cap: this.ratedWh,
          pv_power: p.pv,
          ongrid_power: p.ongrid,
          offgrid_power: 0,
          bat_power: u('bat_power', p.bat),
          total_pv_energy: Math.round(this.totals.pv),
          total_grid_output_energy: Math.round(u('total_grid_output_energy', this.totals.gridOut)),
          total_grid_input_energy: Math.round(u('total_grid_input_energy', this.totals.gridIn)),
          total_load_energy: Math.round(u('total_load_energy', this.totals.load)),
        };
        // A real VenusE 3.0 (fw 148) leaves bat_power out of ES.GetStatus.
        if (hardwareVersion(this.model) === '3.0') delete es.bat_power;
        return es;
      }
      case 'ES.GetMode':
        return { id: 0, mode: this.modeName, ongrid_power: p.ongrid, offgrid_power: 0, bat_soc: socInt };
      case 'ES.SetMode': {
        const cfg = (params && params.config) || {};
        if (!['Auto', 'AI', 'Manual', 'Passive'].includes(cfg.mode)) return null;
        this.modeName = cfg.mode;
        this.passivePower = cfg.passive_cfg ? cfg.passive_cfg.power : 0;
        return { id: 0, set_result: true };
      }
      case 'EM.GetStatus': {
        const a = Math.round(p.grid * 0.5), b = Math.round(p.grid * 0.3);
        return { id: 0, ct_state: 1, a_power: a, b_power: b, c_power: p.grid - a - b, total_power: p.grid };
      }
    }
    return undefined;
  }

  _handle(buf, rinfo) {
    if (this.silent) return;
    if (this.gapMs && Date.now() - this.lastReply < this.gapMs) {
      this.log(`busy  <- ${rinfo.address}:${rinfo.port} (request too soon, ignored)`);
      return;
    }
    if (this.dropRate && Math.random() < this.dropRate) {
      this.log(`drop  <- ${rinfo.address}:${rinfo.port}`);
      return;
    }
    let req;
    let reply;
    try {
      req = JSON.parse(buf.toString('utf8'));
    } catch {
      reply = { id: null, src: this._src(), error: { code: -32700, message: 'Parse error' } };
    }
    if (req) {
      if (typeof req.method !== 'string') {
        reply = { id: req.id ?? null, src: this._src(), error: { code: -32600, message: 'Invalid Request' } };
      } else if (!this.supported.has(req.method)) {
        reply = { id: req.id, src: this._src(), error: { code: -32601, message: 'Method not found' } };
      } else {
        const result = this._result(req.method, req.params);
        reply = result
          ? { id: req.id, src: this._src(), result }
          : { id: req.id, src: this._src(), error: { code: -32602, message: 'Invalid params' } };
      }
      this.log(`${req.method || '?'} <- ${rinfo.address}:${rinfo.port}`);
    }
    this.lastReply = Date.now() + this.latencyMs;
    setTimeout(() => {
      if (this.socket) this.socket.send(Buffer.from(JSON.stringify(reply)), rinfo.port, rinfo.address);
    }, this.latencyMs);
  }

  _src() {
    return `${this.model.replace(/\s+/g, '')}-${this.mac}`;
  }
}

if (require.main === module) {
  const args = process.argv.slice(2);
  const arg = (name, def) => {
    const i = args.indexOf(`--${name}`);
    return i >= 0 ? args[i + 1] : def;
  };
  const sim = new Simulator({
    host: arg('host', '0.0.0.0'),
    port: Number(arg('port', 30000)),
    model: arg('model', 'VenusE'),
    firmware: Number(arg('fw', 155)),
    latencyMs: Number(arg('latency', 40)),
    dropRate: Number(arg('drop', 0)),
    gapMs: Number(arg('gap', 800)),
    silent: args.includes('--silent'),
    log: (m) => console.log(new Date().toISOString().slice(11, 19), m),
  });
  sim.start().then(
    (s) => console.log(`Marstek simulator (${s.model}, fw ${s.firmware}) listening on udp ${s.host}:${s.port}${s.silent ? ' [silent]' : ''}`),
    (e) => {
      console.error(`Cannot bind udp ${sim.host}:${sim.port}: ${e.message}`);
      process.exit(1);
    }
  );
}

module.exports = { Simulator };
