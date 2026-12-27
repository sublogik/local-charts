//! Shared unit handling for the editor, inline amounts and imported columns.
use local_charts_market_core::screener::Metric;

pub fn plain(n: f64) -> String {
    if n == 0. {
        return "0".into();
    }
    let s = format!("{n:.10}");
    let t = s.trim_end_matches('0').trim_end_matches('.');
    if matches!(t, "0" | "-0") {
        n.to_string()
    } else {
        t.to_owned()
    }
}
pub fn human(n: f64) -> String {
    for (scale, unit) in [(1e12, "T"), (1e9, "B"), (1e6, "M"), (1e3, "K")] {
        if n.abs() >= scale {
            return format!("{}{unit}", plain(n / scale));
        }
    }
    plain(n)
}
pub fn caption(id: Metric, v: f64) -> String {
    use Metric::*;
    if let Some(unit) = super::financial::unit(id) {
        use degenview_fundamentals::MetricUnit::*;
        return match unit {
            Money | Shares => human(v),
            MoneyPerShare => plain(v),
            Times => format!("{}×", plain(v)),
            Percent => format!("{}%", plain(v)),
        };
    }
    if id.millions() {
        return format!("${}", human(v * 1e6));
    }
    if id.shares() {
        return human(v);
    }
    match id {
        _ if id.currency() => format!("${}", plain(v)),
        Relative | RelativeAtTime => format!("{}×", plain(v)),
        _ if id.number() => plain(v),
        _ => format!("{}%", plain(v)),
    }
}
/// Bare cap numbers keep the previous editor's millions convention. A
/// currency sign, thousands separators or a suffix means an absolute amount.
pub fn parse(id: Metric, raw: &str) -> Option<f64> {
    if id.financial() {
        let v = raw
            .trim()
            .trim_start_matches('$')
            .trim_end_matches(['x', 'X', '×', '%']);
        return parse_number(v, true, 1.).filter(|n| n.abs() <= 1e16);
    }
    let cash = id.millions() || id.currency();
    let unit = cash || id.shares();
    let raw = raw.trim();
    let (raw, explicit) = if cash && raw.starts_with('$') {
        (raw[1..].trim_start(), true)
    } else {
        (raw, false)
    };
    let raw = if matches!(id, Metric::Relative | Metric::RelativeAtTime) {
        raw.strip_suffix(['x', 'X', '×']).unwrap_or(raw)
    } else if !unit && !id.number() {
        raw.strip_suffix('%').unwrap_or(raw)
    } else {
        raw
    };
    let default_scale = if id.millions() && !raw.contains(',') && !explicit {
        1e6
    } else {
        1.
    };
    let n = parse_number(raw, unit, default_scale)?;
    let v = if id.millions() { n / 1e6 } else { n };
    (v.abs() <= 1e16 && (v >= 0. || id.signed())).then_some(v)
}
pub fn parse_number(raw: &str, units: bool, default_scale: f64) -> Option<f64> {
    let raw = raw.trim();
    let multiplier = if units {
        match raw.as_bytes().last()?.to_ascii_uppercase() {
            b'K' => Some(1e3),
            b'M' => Some(1e6),
            b'B' => Some(1e9),
            b'T' => Some(1e12),
            _ => None,
        }
    } else {
        None
    };
    let numeric = if multiplier.is_some() {
        raw[..raw.len() - 1].trim_end()
    } else {
        raw
    };
    let unsigned = numeric.strip_prefix(['-', '+']).unwrap_or(numeric);
    let (whole, frac) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    if !whole.bytes().all(|c| c.is_ascii_digit() || c == b',')
        || !frac.bytes().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    if whole.contains(',') {
        let mut groups = whole.split(',');
        if !(1..=3).contains(&groups.next()?.len()) || !groups.all(|s| s.len() == 3) {
            return None;
        }
    }
    let result =
        numeric.replace(',', "").parse::<f64>().ok()? * multiplier.unwrap_or(default_scale);
    result.is_finite().then_some(result)
}
#[cfg(test)]
mod tests {
    use super::*;
    use Metric::*;
    #[test]
    fn mixed_case_grouped_and_fractional_caps_round_trip() {
        for (raw, expected) in [
            ("500k", 0.5),
            ("500K", 0.5),
            ("0.5m", 0.5),
            (" $300M ", 300.),
            ("300", 300.),
            ("$300,000,000", 300.),
            ("1.5b", 1500.),
            ("1.5 B", 1500.),
            ("1T", 1e6),
            ("$500", 0.0005),
        ] {
            assert_eq!(parse(MarketCap, raw), Some(expected), "{raw}");
            assert_eq!(
                parse(MarketCap, &caption(MarketCap, expected)),
                Some(expected)
            );
        }
        assert_eq!(parse(Volume, "20.5k"), Some(20500.));
        assert_eq!(parse(Turnover, "0.25B"), Some(250.));
        assert_eq!(parse(Gap, "-5.5%"), Some(-5.5));
        assert_eq!(parse(Relative, "2x"), Some(2.));
        for bad in [
            "1kk", "12MB", "1,2", "1.2.3", "inf", "nan", "-3", " ", "$", "3e9",
        ] {
            assert_eq!(parse(MarketCap, bad), None, "{bad}");
        }
        assert_eq!(parse(Adr, "99B"), None);
    }
}
