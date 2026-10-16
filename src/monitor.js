'use strict';
// Polls one Marstek device and keeps a UI-ready state snapshot.

const { EventEmitter } = require('events');
const { MarstekClient } = require('./marstek');
const { scaleObject, normalizeBattery } = require('./scaling');

const MAX_BACKOFF_MS = 60000;
const POWER_AVG_MS = 5 * 60000;
const IDLE_W = 20;
const DEFAULT_RESERVE_SOC = 10;

// The Open API has no "time remaining" field, so it is computed here:
//   discharging: (remaining Wh − reserve SOC × rated Wh) / |avg power|
//   charging:    (rated Wh − remaining Wh) / avg power
// Inverter losses and the slower charge near 100 % are ignored, so it is an estimate.
// Returns { kind: 'discharge' | 'charge', minutes, targetSoc, avgPower } or null.
function estimateTime(d, avgPower, reserveSoc) {
  if (!d || avgPower == null || Math.abs(avgPower) < IDLE_W) return null;
  const rated = d.batRatedWh;
  if (!(rated > 0)) return null;
  const remaining = d.batRemainingWh != null ? d.batRemainingWh : d.soc != null ? (d.soc / 100) * rated : null;
  if (remaining == null) return null;
  if (avgPower < 0) {
    const usable = remaining - (reserveSoc / 100) * rated;
    return { kind: 'discharge', minutes: Math.max(0, (usable / -avgPower) * 60), targetSoc: reserveSoc, avgPower };
  }
  return { kind: 'charge', minutes: Math.max(0, ((rated - remaining) / avgPower) * 60), targetSoc: 100, avgPower };
}

class Monitor extends EventEmitter {
  constructor(log = () => {}) {
    super();
    this.log = log;
    this.client = null;
    this.config = null;
    this.timer = null;
    this.cycle = 0;
    this.busy = false;
    this.generation = 0;
    this.state = this._emptyState('unconfigured');
  }

  _emptyState(status) {
    return {
      status, // unconfigured | connecting | online | offline
      target: null,
      device: null,
      wifi: null,
      data: null,
      unsupported: [],
      lastUpdate: null,
      lastError: null,
      failures: 0,
      nextPollAt: null,
      polling: false,
      localPort: null,
    };
  }

  // config: { host, port, pollSec, timeoutSec, localPort }
  configure(config) {
    this.stop();
    this.generation++;
    this.busy = false; // an in-flight poll of the old config is abandoned (its client is closed)
    this.config = config;
    this.cycle = 0;
    this.powerSamples = [];
    this.lastOptional = {};
    if (!config || !config.host) {
      this.state = this._emptyState('unconfigured');
      this._emit();
      return;
    }
    this.client = new MarstekClient({
      host: config.host,
      port: config.port,
      timeoutMs: Math.round(config.timeoutSec * 1000),
      localPort: config.localPort,
      minGapMs: config.minGapMs ?? 1000,
    });
    this.client.on('stray', (s) => this.log('debug', `Unmatched UDP packet from ${s.from}`));
    this.client.on('socket-error', (e) => this.log('error', `Socket error: ${e.message}`));
    this.state = this._emptyState('connecting');
    this.state.target = `${config.host}:${config.port}`;
    this._emit();
    this.pollNow();
  }

  stop() {
    clearTimeout(this.timer);
    this.timer = null;
    if (this.client) this.client.close();
    this.client = null;
  }

  pollNow() {
    if (!this.client || this.busy) return;
    clearTimeout(this.timer);
    this._poll();
  }

  _schedule() {
    const base = this.config.pollSec * 1000;
    const f = this.state.failures;
    const delay = f > 0 ? Math.min(MAX_BACKOFF_MS, Math.max(base, 5000 * 2 ** (f - 1))) : base;
    this.state.nextPollAt = Date.now() + delay;
    this.timer = setTimeout(() => this._poll(), delay);
  }

  // UDP packets get lost now and then: while online, a timed-out request is retried once.
  // While offline we fail fast so the error shows up quickly.
  async _call(method, params = { id: 0 }) {
    const attempts = this.state.status === 'online' || this.reachable ? 2 : 1;
    for (let i = 1; ; i++) {
      try {
        const { result } = await this.client.request(method, params);
        return result;
      } catch (e) {
        if (e.code !== 'TIMEOUT' || i >= attempts || !this.client) throw e;
        this.log('debug', `${e.message} — retrying`);
      }
    }
  }

  // Optional methods: -32601 (method not found) means the model does not support it.
  async _optional(method) {
    if (this.state.unsupported.includes(method)) return undefined;
    try {
      return await this._call(method);
    } catch (e) {
      if (e.code === 'RPC' && (e.rpcCode === -32601 || e.rpcCode === -32600)) {
        this.state.unsupported.push(method);
        this.log('info', `${method} not supported by this device`);
      } else {
        this.log('warn', e.message);
      }
      return undefined;
    }
  }

  async _optionalOrLast(method) {
    const result = await this._optional(method);
    if (result !== undefined) this.lastOptional[method] = result;
    else if (this.state.unsupported.includes(method)) delete this.lastOptional[method];
    return this.lastOptional[method];
  }

  async _poll() {
    const gen = this.generation;
    this.busy = true;
    this.reachable = false; // set once the device answers in this poll; enables retries even on the first poll
    this.state.polling = true;
    this._emit();
    const st = this.state;
    try {
      await this.client.open();
      st.localPort = this.client.boundPort;

      // Core: ES.GetStatus, then Bat.GetStatus. If both fail the device is unreachable.
      let es, bat, firstErr;
      try {
        es = await this._call('ES.GetStatus');
      } catch (e) {
        firstErr = e;
      }
      if (gen !== this.generation) return;
      try {
        bat = await this._call('Bat.GetStatus');
      } catch (e) {
        firstErr = firstErr || e;
      }
      if (gen !== this.generation) return;
      if (!es && !bat) throw firstErr;
      this.reachable = true;
      if (firstErr) this.log('warn', firstErr.message);

      if (!st.device || this.cycle % 20 === 0) {
        try {
          st.device = await this._call('Marstek.GetDevice', { ble_mac: '0' });
        } catch (e) {
          this.log('warn', e.message);
        }
      }
      // PV component exists only on Venus D per spec chapter 4.
      const model = st.device && st.device.device;
      if (model && !/venus\s*d/i.test(model) && !st.unsupported.includes('PV.GetStatus')) {
        st.unsupported.push('PV.GetStatus');
      }
      // The device drops a request now and then even after a retry. Mode, CT and PV change
      // slowly, so a missed answer keeps the last known value instead of showing "unknown".
      const mode = await this._optionalOrLast('ES.GetMode');
      const em = await this._optionalOrLast('EM.GetStatus');
      const pv = await this._optionalOrLast('PV.GetStatus');
      if (this.cycle % 10 === 0) st.wifi = (await this._optional('Wifi.GetStatus')) || st.wifi;
      if (gen !== this.generation) return;

      const fw = st.device ? st.device.ver : null;
      st.data = this._build({
        es: scaleObject(es, model, fw),
        bat: normalizeBattery(scaleObject(bat, model, fw)),
        mode,
        em,
        pv,
      });
      this._addPowerSample(st.data.batPower);
      st.data.eta = estimateTime(st.data, this._avgPower(), this.config.reserveSoc ?? DEFAULT_RESERVE_SOC);
      if (st.status !== 'online') this.log('info', `Connected to ${st.target}${model ? ` (${model}, fw ${fw})` : ''}`);
      st.status = 'online';
      st.failures = 0;
      st.lastError = null;
      st.lastUpdate = Date.now();
    } catch (e) {
      if (gen !== this.generation) return;
      st.failures++;
      st.status = 'offline';
      st.lastError = { code: e.code || 'ERROR', message: e.message, at: Date.now() };
      this.log('error', `${e.message} (attempt ${st.failures})`);
    } finally {
      if (gen === this.generation) {
        this.busy = false;
        st.polling = false;
        this.cycle++;
        if (this.client) this._schedule();
        this._emit();
      }
    }
  }

  _addPowerSample(p) {
    const now = Date.now();
    if (p != null) this.powerSamples.push({ t: now, p });
    while (this.powerSamples.length && this.powerSamples[0].t < now - POWER_AVG_MS) this.powerSamples.shift();
  }

  // Average battery power over the last few minutes, so the time estimate does not jump
  // with every kettle switched on. If the direction just flipped, only the newest sample counts.
  _avgPower() {
    const s = this.powerSamples;
    if (!s.length) return null;
    const last = s[s.length - 1].p;
    const same = s.filter((x) => Math.sign(x.p) === Math.sign(last));
    return same.reduce((a, x) => a + x.p, 0) / same.length;
  }

  _build({ es, bat, mode, em, pv }) {
    const num = (...vals) => {
      for (const v of vals) {
        if (v === null || v === undefined || v === '') continue;
        const n = Number(v);
        if (Number.isFinite(n)) return n;
      }
      return null;
    };
    const pvPower = num(pv && pv.pv_power, es && es.pv_power);
    const ongridPower = num(es && es.ongrid_power, mode && mode.ongrid_power);
    const offgridPower = num(es && es.offgrid_power, mode && mode.offgrid_power);
    // Sign as reported by the device: > 0 charging, < 0 discharging (same convention as HA integration).
    // Some firmware (seen on VenusE 3.0 fw 148) has no bat_power in ES.GetStatus. Then estimate it
    // from the AC side: whatever goes out to on-grid/off-grid beyond PV comes from the battery.
    let batPower = num(es && es.bat_power);
    let batPowerEstimated = false;
    if (batPower == null && (ongridPower != null || offgridPower != null)) {
      batPower = (pvPower || 0) - (ongridPower || 0) - (offgridPower || 0);
      batPowerEstimated = true;
    }
    return {
      soc: num(bat && bat.soc, es && es.bat_soc, mode && mode.bat_soc),
      batPower,
      batPowerEstimated,
      batTemp: num(bat && bat.bat_temp),
      batRemainingWh: num(bat && bat.bat_capacity),
      batRatedWh: num(bat && bat.rated_capacity, es && es.bat_cap),
      chargeAllowed: bat ? bat.charg_flag : null,
      dischargeAllowed: bat ? bat.dischrg_flag : null,
      pvPower,
      pvVoltage: num(pv && pv.pv_voltage),
      pvCurrent: num(pv && pv.pv_current),
      hasPv: !!pv || num(es && es.pv_power) > 0,
      ongridPower,
      offgridPower,
      mode: mode ? mode.mode : null,
      ct: em
        ? {
            state: num(em.ct_state),
            total: num(em.total_power),
            a: num(em.a_power),
            b: num(em.b_power),
            c: num(em.c_power),
          }
        : null,
      totals: es
        ? {
            pvWh: num(es.total_pv_energy),
            gridOutWh: num(es.total_grid_output_energy),
            gridInWh: num(es.total_grid_input_energy),
            loadWh: num(es.total_load_energy),
          }
        : null,
      raw: { es, bat, mode, em, pv },
    };
  }

  _emit() {
    this.emit('state', this.state);
  }
}

module.exports = { Monitor, estimateTime, DEFAULT_RESERVE_SOC };
