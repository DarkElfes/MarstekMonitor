'use strict';
// Firmware/hardware-dependent scaling of raw Marstek values.
// Based on the Home Assistant integration jaapp/ha-marstek-local-api (compatibility.py): older
// "2.0" hardware firmware (< 154) reports bat_power in deca-watts, bat_capacity in centi-Wh and
// energy counters in 1/10 Wh, 154+ in 1/100 Wh.
//
// HA also lists "3.0 from fw 139" divisors (bat_temp ÷10, bat_capacity ×10), but a real
// VenusE 3.0 on fw 148 reports bat_capacity already in Wh (2365 Wh at 46 % of 5120 Wh) and
// bat_temp in °C, so those entries are left out. On top of the table, bat_capacity and bat_temp
// are checked for plausibility (see normalize()).
//
// Matrix keys are "hw:fromFirmware"; lookup takes the highest firmware entry <= device firmware.
// final = raw / divisor.

const MATRIX = {
  bat_capacity: { '2.0:0': 100, '2.0:154': 1 },
  bat_power: { '2.0:0': 10, '2.0:154': 1 },
  total_grid_input_energy: { '2.0:0': 0.1, '2.0:154': 0.01 },
  total_grid_output_energy: { '2.0:0': 0.1, '2.0:154': 0.01 },
  total_load_energy: { '2.0:0': 0.1, '2.0:154': 0.01 },
};

// "VenusE" -> "2.0", "VenusE 3.0" -> "3.0"
function hardwareVersion(model) {
  const m = /(\d+\.\d+)/.exec(model || '');
  return m ? m[1] : '2.0';
}

function divisorFor(field, model, firmware) {
  const map = MATRIX[field];
  if (!map || model == null || firmware == null) return 1;
  const hw = hardwareVersion(model);
  let best = null;
  for (const [key, div] of Object.entries(map)) {
    const [h, fw] = key.split(':');
    if (h !== hw || Number(fw) > firmware) continue;
    if (!best || Number(fw) > best.fw) best = { fw: Number(fw), div };
  }
  return best ? best.div : 1;
}

function scale(field, raw, model, firmware) {
  if (raw == null || typeof raw !== 'number') return raw;
  return raw / divisorFor(field, model, firmware);
}

// Inverse, used by the simulator to produce firmware-realistic raw values.
function unscale(field, value, model, firmware) {
  if (value == null) return value;
  return value * divisorFor(field, model, firmware);
}

function scaleObject(obj, model, firmware) {
  if (!obj) return obj;
  const out = { ...obj };
  for (const field of Object.keys(MATRIX)) {
    if (field in out) out[field] = scale(field, out[field], model, firmware);
  }
  return out;
}

// Plausibility fixes that do not depend on knowing the firmware.
// - bat_capacity (remaining Wh) must be close to soc × rated_capacity: pick the power-of-ten
//   factor that gets it there.
// - bat_temp outside -40..90 °C is assumed to be in 0.1 °C.
function normalizeBattery(bat) {
  if (!bat) return bat;
  const out = { ...bat };
  const soc = Number(out.soc);
  const rated = Number(out.rated_capacity);
  const cap = Number(out.bat_capacity);
  if (Number.isFinite(soc) && rated > 0 && Number.isFinite(cap) && cap > 0 && soc > 2) {
    const expected = (soc / 100) * rated;
    let best = cap;
    for (const f of [1, 0.1, 10, 0.01, 100]) {
      if (Math.abs(Math.log(cap * f / expected)) < Math.abs(Math.log(best / expected))) best = cap * f;
    }
    out.bat_capacity = best;
  }
  const temp = Number(out.bat_temp);
  if (Number.isFinite(temp) && (temp > 90 || temp < -40)) out.bat_temp = temp / 10;
  return out;
}

module.exports = { scale, unscale, scaleObject, normalizeBattery, hardwareVersion, divisorFor, MATRIX };
