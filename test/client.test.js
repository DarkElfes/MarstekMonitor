'use strict';
// End-to-end checks of the UDP client and the monitor against the simulator (no Electron needed).
// Run: npm test

const assert = require('assert');
const { MarstekClient, discover } = require('../src/marstek');
const { Monitor, estimateTime } = require('../src/monitor');
const { Simulator } = require('../src/simulator');
const { scale, unscale, normalizeBattery } = require('../src/scaling');

const tests = [];
const test = (name, fn) => tests.push({ name, fn });
const waitFor = (emitter, pred, ms) =>
  new Promise((resolve, reject) => {
    const t = setTimeout(() => reject(new Error('waitFor timed out')), ms);
    const on = (s) => {
      if (pred(s)) {
        clearTimeout(t);
        emitter.removeListener('state', on);
        resolve(s);
      }
    };
    emitter.on('state', on);
  });

test('scaling round-trips for old and new firmware', () => {
  assert.strictEqual(scale('bat_power', 150, 'VenusE', 120), 15); // deca-W on fw < 154
  assert.strictEqual(scale('bat_power', 150, 'VenusE', 155), 150);
  assert.strictEqual(scale('bat_power', 150, 'VenusE 3.0', 140), 150);
  assert.strictEqual(scale('bat_capacity', 2365, 'VenusE 3.0', 148), 2365); // real device: already Wh
  for (const [model, fw] of [['VenusE', 100], ['VenusE', 160], ['VenusE 3.0', 145], ['VenusD', 150]]) {
    for (const f of ['bat_temp', 'bat_capacity', 'bat_power', 'total_grid_input_energy']) {
      assert.ok(Math.abs(scale(f, unscale(f, 1234, model, fw), model, fw) - 1234) < 1e-9, `${f} ${model} ${fw}`);
    }
  }
});

test('client reads ES/Bat status and gets -32601 for PV on a Venus E', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, model: 'VenusE', firmware: 155 }).start();
  const c = new MarstekClient({ host: '127.0.0.1', port: sim.port, localPort: 0, timeoutMs: 1500, minGapMs: 0 });
  try {
    const es = (await c.request('ES.GetStatus')).result;
    assert.strictEqual(typeof es.bat_soc, 'number');
    assert.ok('ongrid_power' in es && 'bat_power' in es);
    const bat = (await c.request('Bat.GetStatus')).result;
    assert.ok(bat.rated_capacity > 0);
    const dev = await c.request('Marstek.GetDevice', { ble_mac: '0' });
    assert.strictEqual(dev.result.device, 'VenusE');
    assert.ok(dev.src.startsWith('VenusE-'));
    await assert.rejects(c.request('PV.GetStatus'), (e) => e.code === 'RPC' && e.rpcCode === -32601);
    // Parallel callers are serialized and each gets its own answer.
    const [a, b] = await Promise.all([c.request('ES.GetMode'), c.request('EM.GetStatus')]);
    assert.ok(a.result.mode && 'total_power' in b.result);
  } finally {
    c.close();
    sim.stop();
  }
});

test('client times out cleanly against a silent device', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, silent: true }).start();
  const c = new MarstekClient({ host: '127.0.0.1', port: sim.port, localPort: 0, timeoutMs: 400, minGapMs: 0 });
  try {
    const t0 = Date.now();
    await assert.rejects(c.request('ES.GetStatus'), (e) => e.code === 'TIMEOUT' && /no response/.test(e.message));
    assert.ok(Date.now() - t0 < 1500);
  } finally {
    c.close();
    sim.stop();
  }
});

test('discovery finds the simulator (unicast probe target)', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, model: 'VenusD', firmware: 150 }).start();
  try {
    const found = await discover({ port: 30000, localPort: 0, timeoutMs: 800, extraTargets: [{ host: '127.0.0.1', port: sim.port }] });
    const d = found.find((x) => x.port === sim.port);
    assert.ok(d, 'simulator not found');
    assert.strictEqual(d.model, 'VenusD');
    assert.strictEqual(d.firmware, 150);
  } finally {
    sim.stop();
  }
});

test('monitor goes online, then offline with an error when the device stops answering, then recovers', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, model: 'VenusD', firmware: 155 }).start();
  const m = new Monitor();
  try {
    m.configure({ host: '127.0.0.1', port: sim.port, pollSec: 1, timeoutSec: 0.4, localPort: 0, minGapMs: 0 });
    const on = await waitFor(m, (s) => s.status === 'online', 3000);
    assert.ok(on.data.soc >= 0 && on.data.soc <= 100);
    assert.ok(on.data.ct && on.data.ct.state === 1);
    assert.strictEqual(on.device.device, 'VenusD');
    assert.ok(on.data.mode);
    sim.silent = true;
    const off = await waitFor(m, (s) => s.status === 'offline', 5000);
    assert.strictEqual(off.lastError.code, 'TIMEOUT');
    assert.ok(off.data, 'last known data is kept while offline');
    sim.silent = false;
    m.pollNow(); // "Retry now"
    await waitFor(m, (s) => s.status === 'online', 3000);
  } finally {
    m.stop();
    sim.stop();
  }
});

test('monitor marks PV unsupported on Venus E and survives 30% packet loss', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, model: 'VenusE', firmware: 155, dropRate: 0.3 }).start();
  const m = new Monitor();
  try {
    m.configure({ host: '127.0.0.1', port: sim.port, pollSec: 0.3, timeoutSec: 0.3, localPort: 0, minGapMs: 0 });
    const s = await waitFor(m, (x) => x.status === 'online' && x.device, 10000);
    assert.ok(s.unsupported.includes('PV.GetStatus'));
  } finally {
    m.stop();
    sim.stop();
  }
});

test('normalizeBattery fixes capacity scale and deci-degree temperature', () => {
  // Values captured from a real VenusE 3.0, fw 148.
  const real = normalizeBattery({ soc: 46, bat_temp: 10, bat_capacity: 2365, rated_capacity: 5120 });
  assert.strictEqual(real.bat_capacity, 2365);
  assert.strictEqual(real.bat_temp, 10);
  assert.strictEqual(normalizeBattery({ soc: 46, bat_capacity: 236500, rated_capacity: 5120 }).bat_capacity, 2365);
  assert.strictEqual(normalizeBattery({ soc: 46, bat_capacity: 236.5, rated_capacity: 5120 }).bat_capacity, 2365);
  assert.strictEqual(normalizeBattery({ soc: 50, bat_temp: 251 }).bat_temp, 25.1);
});

test('device that ignores back-to-back requests: lossy without a gap, clean with minGapMs', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, gapMs: 300, latencyMs: 5 }).start();
  try {
    const run = async (minGapMs) => {
      const c = new MarstekClient({ host: '127.0.0.1', port: sim.port, localPort: 0, timeoutMs: 250, minGapMs });
      let ok = 0;
      for (let i = 0; i < 4; i++) await c.request('Bat.GetStatus').then(() => ok++, () => {});
      c.close();
      return ok;
    };
    assert.ok((await run(0)) < 4, 'expected losses without a gap');
    await new Promise((r) => setTimeout(r, 400));
    assert.strictEqual(await run(400), 4);
  } finally {
    sim.stop();
  }
});

test('VenusE 3.0 without bat_power: monitor estimates it from AC power', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, model: 'VenusE 3.0', firmware: 148 }).start();
  const m = new Monitor();
  try {
    m.configure({ host: '127.0.0.1', port: sim.port, pollSec: 1, timeoutSec: 0.5, localPort: 0, minGapMs: 0 });
    const s = await waitFor(m, (x) => x.status === 'online' && x.data, 3000);
    assert.strictEqual(s.data.raw.es.bat_power, undefined);
    assert.strictEqual(s.data.batPowerEstimated, true);
    assert.strictEqual(s.data.batPower, -(s.data.ongridPower + s.data.offgridPower));
  } finally {
    m.stop();
    sim.stop();
  }
});

test('time remaining: discharge to reserve, charge to full, none when idle', () => {
  // Real device numbers: 2365 Wh of 5120 Wh, ~290 W out, 10 % reserve -> (2365 - 512) / 290 h ≈ 383 min
  const d = { soc: 46, batRemainingWh: 2365, batRatedWh: 5120 };
  const dis = estimateTime(d, -290, 10);
  assert.strictEqual(dis.kind, 'discharge');
  assert.ok(Math.abs(dis.minutes - ((2365 - 512) / 290) * 60) < 1e-9);
  const ch = estimateTime(d, 1000, 10);
  assert.strictEqual(ch.kind, 'charge');
  assert.ok(Math.abs(ch.minutes - ((5120 - 2365) / 1000) * 60) < 1e-9);
  assert.strictEqual(estimateTime(d, 5, 10), null);
  assert.strictEqual(estimateTime({ soc: 5, batRemainingWh: 256, batRatedWh: 5120 }, -300, 10).minutes, 0);
  // Without bat_capacity it falls back to SOC x rated.
  assert.ok(Math.abs(estimateTime({ soc: 50, batRatedWh: 2000 }, -500, 0).minutes - 120) < 1e-9);
});

test('a dropped ES.GetMode keeps the last known mode instead of "unknown"', async () => {
  const sim = await new Simulator({ host: '127.0.0.1', port: 0, model: 'VenusE', firmware: 155 }).start();
  const handle = sim._handle.bind(sim);
  let dropMode = false;
  sim._handle = (buf, rinfo) => {
    if (dropMode && JSON.parse(buf.toString()).method === 'ES.GetMode') return;
    handle(buf, rinfo);
  };
  const m = new Monitor();
  try {
    m.configure({ host: '127.0.0.1', port: sim.port, pollSec: 0.2, timeoutSec: 0.2, localPort: 0, minGapMs: 0 });
    const firstMode = (await waitFor(m, (s) => s.status === 'online' && s.data && s.data.mode, 3000)).data.mode;
    dropMode = true;
    const cycle = m.cycle;
    const later = await waitFor(m, (s) => !s.polling && m.cycle >= cycle + 2, 5000);
    assert.strictEqual(later.status, 'online');
    assert.strictEqual(later.data.mode, firstMode);
  } finally {
    m.stop();
    sim.stop();
  }
});

(async () => {
  let failed = 0;
  for (const t of tests) {
    try {
      await t.fn();
      console.log(`ok   ${t.name}`);
    } catch (e) {
      failed++;
      console.log(`FAIL ${t.name}\n     ${e.stack}`);
    }
  }
  console.log(failed ? `\n${failed} failed` : `\nall ${tests.length} passed`);
  process.exit(failed ? 1 : 0);
})();
