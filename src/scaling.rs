//! Firmware- and hardware-dependent scaling of raw Marstek values.
//!
//! Based on the Home Assistant integration jaapp/ha-marstek-local-api (compatibility.py): older "2.0" hardware
//! firmware (< 154) reports bat_power in deca-watts, bat_capacity in centi-Wh and energy counters in 1/10 Wh,
//! 154+ in 1/100 Wh.
//!
//! HA also lists "3.0 from fw 139" divisors (bat_temp ÷10, bat_capacity ×10), but a real VenusE 3.0 on fw 148
//! reports bat_capacity already in Wh (2365 Wh at 46 % of 5120 Wh) and bat_temp in °C, so those entries are left
//! out. On top of the table, bat_capacity and bat_temp are checked for plausibility, see [`normalize_battery`].

use serde_json::Value;

use crate::protocol::Object;

/// First 2.0 firmware with the new units.
const NEW_UNITS_FIRMWARE: i64 = 154;

/// Field and its divisors: before and from [`NEW_UNITS_FIRMWARE`]. final = raw / divisor.
const DIVISORS: [(&str, f64, f64); 5] = [
    ("bat_capacity", 100., 1.),
    ("bat_power", 10., 1.),
    ("total_grid_input_energy", 0.1, 0.01),
    ("total_grid_output_energy", 0.1, 0.01),
    ("total_load_energy", 0.1, 0.01),
];

/// "VenusE" -> "2.0", "VenusE 3.0" -> "3.0"
pub fn hardware_version(model: &str) -> &str {
    let is_version = |word: &&str| {
        word.split_once('.').is_some_and(|(major, minor)| {
            let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            digits(major) && digits(minor)
        })
    };
    model.split(|c: char| !c.is_ascii_digit() && c != '.').find(is_version).unwrap_or("2.0")
}

fn divisor(field: &str, model: &str, firmware: i64) -> f64 {
    let entry = DIVISORS.iter().find(|(name, ..)| *name == field);
    match entry {
        Some((_, old, new)) if hardware_version(model) == "2.0" => {
            if firmware < NEW_UNITS_FIRMWARE {
                *old
            } else {
                *new
            }
        }
        _ => 1.,
    }
}

pub fn scale(field: &str, raw: f64, model: &str, firmware: i64) -> f64 {
    raw / divisor(field, model, firmware)
}

/// The inverse, used by the simulator to produce firmware-realistic raw values.
pub fn unscale(field: &str, value: f64, model: &str, firmware: i64) -> f64 {
    value * divisor(field, model, firmware)
}

/// Scales every known field in place. Without a known device the values are left as they are.
pub fn scale_object(object: &mut Object, device: Option<(&str, i64)>) {
    let Some((model, firmware)) = device else { return };
    for (field, ..) in DIVISORS {
        if let Some(value) = object.get_mut(field)
            && let Some(raw) = value.as_f64()
        {
            *value = scale(field, raw, model, firmware).into();
        }
    }
}

/// A finite number, also when the firmware sends it as a string.
pub fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

/// Plausibility fixes that do not depend on knowing the firmware.
/// - bat_capacity (remaining Wh) must be close to soc × rated_capacity: the power-of-ten factor that gets it there
///   is applied.
/// - bat_temp outside -40..90 °C is assumed to be in 0.1 °C.
pub fn normalize_battery(battery: &mut Object) {
    let get = |key: &str| number(battery.get(key));
    let capacity = match (get("soc"), get("rated_capacity"), get("bat_capacity")) {
        (Some(soc), Some(rated), Some(capacity)) if soc > 2. && rated > 0. && capacity > 0. => {
            let expected = soc / 100. * rated;
            let error = |v: &f64| (v / expected).ln().abs();
            // `min_by` keeps the first of equals, so an already fitting value stays untouched
            [1., 0.1, 10., 0.01, 100.].map(|f| capacity * f).into_iter().min_by(|a, b| error(a).total_cmp(&error(b)))
        }
        _ => None,
    };
    let temperature = get("bat_temp").filter(|t| !(-40. ..=90.).contains(t)).map(|t| t / 10.);
    for (key, value) in [("bat_capacity", capacity), ("bat_temp", temperature)] {
        if let Some(value) = value {
            battery.insert(key.into(), value.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn round_trips_for_old_and_new_firmware() {
        assert_eq!(scale("bat_power", 150., "VenusE", 120), 15.); // deca-W on fw < 154
        assert_eq!(scale("bat_power", 150., "VenusE", 155), 150.);
        assert_eq!(scale("bat_power", 150., "VenusE 3.0", 140), 150.);
        assert_eq!(scale("bat_capacity", 2365., "VenusE 3.0", 148), 2365.); // real device: already Wh
        for (model, fw) in [("VenusE", 100), ("VenusE", 160), ("VenusE 3.0", 145), ("VenusD", 150)] {
            for field in ["bat_temp", "bat_capacity", "bat_power", "total_grid_input_energy"] {
                let back = scale(field, unscale(field, 1234., model, fw), model, fw);
                assert!((back - 1234.).abs() < 1e-9, "{field} {model} {fw}");
            }
        }
    }

    #[test]
    fn fixes_capacity_scale_and_deci_degrees() {
        let normalized = |value: Value| {
            let Value::Object(mut object) = value else { unreachable!() };
            normalize_battery(&mut object);
            move |key: &str| number(object.get(key)).unwrap()
        };
        // captured from a real VenusE 3.0, fw 148
        let real = normalized(json!({ "soc": 46, "bat_temp": 10, "bat_capacity": 2365, "rated_capacity": 5120 }));
        assert_eq!((real("bat_capacity"), real("bat_temp")), (2365., 10.));
        for raw in [236500., 236.5] {
            let fixed = normalized(json!({ "soc": 46, "bat_capacity": raw, "rated_capacity": 5120 }));
            assert!((fixed("bat_capacity") - 2365.).abs() < 1e-6);
        }
        assert_eq!(normalized(json!({ "soc": 50, "bat_temp": 251 }))("bat_temp"), 25.1);
    }
}
