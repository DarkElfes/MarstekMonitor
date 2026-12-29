//! Numbers and durations as the user reads them.

use std::time::Duration;

const NONE: &str = "—";

/// Value and unit, for the big numbers that show the unit smaller.
pub fn power_parts(watts: Option<f64>) -> (String, &'static str) {
    match watts {
        None => (NONE.into(), ""),
        Some(w) if w.abs() >= 1000. => (format!("{:.2}", w / 1000.), "kW"),
        Some(w) => (format!("{}", w.round() as i64), "W"),
    }
}

pub fn power(watts: Option<f64>) -> String {
    let (value, unit) = power_parts(watts);
    format!("{value} {unit}").trim_end().to_owned()
}

pub fn energy(wh: Option<f64>) -> String {
    match wh {
        None => NONE.into(),
        Some(wh) if wh.abs() >= 1e6 => format!("{:.2} MWh", wh / 1e6),
        Some(wh) if wh.abs() >= 1000. => format!("{:.2} kWh", wh / 1000.),
        Some(wh) => format!("{} Wh", wh.round() as i64),
    }
}

pub fn ago(elapsed: Duration) -> String {
    match elapsed.as_secs() {
        s @ ..60 => format!("{s}s ago"),
        s @ ..3600 => format!("{} min ago", s / 60),
        s => format!("{} h ago", s / 3600),
    }
}

/// Rounded to 5 minutes once hours are involved: the estimate is not more precise than that.
pub fn duration(minutes: f64) -> String {
    if minutes >= 72. * 60. {
        return format!("over {} days", (minutes / 1440.) as u64);
    }
    if minutes < 57.5 {
        return format!("{} min", minutes.round().max(1.) as u64);
    }
    let rounded = (minutes / 5.).round() as u64 * 5;
    format!("{} h {} min", rounded / 60, rounded % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(power(Some(-1234.)), "-1.23 kW");
        assert_eq!(power(Some(-0.4)), "0 W");
        assert_eq!((power(None), energy(None)), ("—".into(), "—".into()));
        assert_eq!((energy(Some(2365.)), energy(Some(999.))), ("2.37 kWh".into(), "999 Wh".into()));
    }

    #[test]
    fn times() {
        assert_eq!([0., 42., 59.].map(duration), ["1 min", "42 min", "1 h 0 min"]);
        assert_eq!([383., 119., 5000.].map(duration), ["6 h 25 min", "2 h 0 min", "over 3 days"]);
        assert_eq!([5, 125, 7300].map(|s| ago(Duration::from_secs(s))), ["5s ago", "2 min ago", "2 h ago"]);
    }
}
