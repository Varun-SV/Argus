//! Parse the benchmark CLI and scenario files’ fixed-unit duration syntax.

use std::time::Duration;

fn split_prefix(input: &str, pred: impl Fn(char) -> bool) -> (&str, &str) {
    input.split_at(input.find(|c| !pred(c)).unwrap_or(input.len()))
}

fn decimal_digits(input: &str) -> Option<(u64, u32)> {
    input
        .bytes()
        .filter(u8::is_ascii_digit)
        .try_fold((0u64, 0u32), |(value, count), digit| {
            Some((
                value
                    .checked_mul(10)?
                    .checked_add(u64::from(digit - b'0'))?,
                count.checked_add(1)?,
            ))
        })
}

fn unit(input: &str) -> Option<(u64, bool)> {
    // Multiply by the number of nanos (false) or seconds (true) in a whole unit.
    Some(match input {
        "ns" | "nsec" | "nanos" => (1, false),
        "us" | "usec" | "µs" => (1_000, false),
        "ms" | "msec" | "millis" => (1_000_000, false),
        "s" | "sec" | "secs" | "second" | "seconds" => (1, true),
        "m" | "min" | "mins" | "minute" | "minutes" => (60, true),
        "h" | "hr" | "hrs" | "hour" | "hours" => (3_600, true),
        "d" | "day" | "days" => (86_400, true),
        "w" | "wk" | "wks" | "week" | "weeks" => (604_800, true),
        "M" | "month" | "months" => (2_630_016, true), // fixed 30.44-day month
        "y" | "yr" | "yrs" | "year" | "years" => (31_557_600, true), // fixed 365.25-day year
        _ => return None,
    })
}

fn parse(input: &str) -> Option<Duration> {
    if input == "0" {
        return Some(Duration::ZERO); // the one value humantime accepted without a unit
    }
    let mut rest = input.trim();
    let mut total = Duration::ZERO;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        if !rest.as_bytes().first()?.is_ascii_digit() {
            return None;
        }
        let (digits, tail) = split_prefix(rest, |c| c.is_ascii_digit() || c.is_whitespace());
        let (whole, _) = decimal_digits(digits)?;
        let (fraction, tail) = match tail.strip_prefix('.') {
            Some(tail) => {
                let (suffix, tail) =
                    split_prefix(tail, |c| c.is_ascii_digit() || c.is_whitespace());
                let (value, places) = decimal_digits(suffix)?;
                if places == 0 {
                    return None;
                }
                (Some((value, 10u64.checked_pow(places)?)), tail)
            }
            None => (None, tail),
        };
        let (symbol, tail) = split_prefix(tail, |c| c.is_ascii_alphabetic() || c == 'µ');
        let (scale, seconds) = unit(symbol)?;
        let scaled = whole.checked_mul(scale)?;
        total = total.checked_add(if seconds {
            Duration::from_secs(scaled)
        } else {
            Duration::from_nanos(scaled)
        })?;
        if let Some((value, denominator)) = fraction {
            if !seconds && scale == 1 {
                return None;
            }
            // Legacy forms measure fractional h/d/w/M/y to a whole second; shorter units use ns.
            let subsecond = !seconds || scale <= 60;
            let fraction_scale = if seconds && subsecond {
                scale.checked_mul(1_000_000_000)?
            } else {
                scale
            };
            let numerator = value.checked_mul(fraction_scale)?;
            if numerator % denominator != 0 {
                return None;
            }
            let amount = numerator / denominator;
            total = total.checked_add(if subsecond {
                Duration::from_nanos(amount)
            } else {
                Duration::from_secs(amount)
            })?;
        }
        rest = tail.trim_start();
    }
    Some(total)
}

/// Parses an unsigned fixed-unit duration, such as `60s` or `2h30m`.
/// Zero is left to each caller's existing validation: it is valid for `--measure-after`.
pub fn parse_duration(input: &str) -> Result<Duration, String> {
    parse(input).ok_or_else(|| {
        format!("expected a nonnegative duration with units, such as 50ms, 60s or 5m: `{input}`")
    })
}

/// Formats diagnostics with the same compact units used by the benchmark CLI.
pub(crate) fn format_duration(duration: Duration) -> String {
    let mut nanos = duration.as_nanos();
    if nanos == 0 {
        return "0s".to_owned();
    }
    let mut parts = Vec::new();
    for (size, unit, pluralize) in [
        (31_557_600_000_000_000, "year", true),
        (2_630_016_000_000_000, "month", true),
        (86_400_000_000_000, "day", true),
        (3_600_000_000_000, "h", false),
        (60_000_000_000, "m", false),
        (1_000_000_000, "s", false),
        (1_000_000, "ms", false),
        (1_000, "us", false),
        (1, "ns", false),
    ] {
        let count = nanos / size;
        nanos %= size;
        if count > 0 {
            parts.push(if pluralize {
                let suffix = if count == 1 { "" } else { "s" };
                format!("{count} {unit}{suffix}")
            } else {
                format!("{count}{unit}")
            });
        }
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_documented_and_legacy_duration_forms() {
        for (input, expected) in [
            ("0", Duration::ZERO),
            ("0s", Duration::ZERO),
            ("50ms", Duration::from_millis(50)),
            ("90 sec", Duration::from_secs(90)),
            (" 2h30m ", Duration::from_secs(9000)),
            ("2s 1m", Duration::from_secs(62)),
            ("1s1s", Duration::from_secs(2)),
            ("1h 2m 3s", Duration::from_secs(3723)),
            ("1.125ms", Duration::from_nanos(1_125_000)),
            ("1.5min 2µs", Duration::new(90, 2000)),
            ("1d", Duration::from_secs(86_400)),
            ("1w", Duration::from_secs(604_800)),
            ("1M", Duration::from_secs(2_630_016)),
            ("1.5years", Duration::from_secs(47_336_400)),
        ] {
            assert_eq!(parse_duration(input).unwrap(), expected, "{input:?}");
        }
    }

    #[test]
    fn rejects_malformed_overflowing_or_rounded_values() {
        for input in [
            "",
            "1",
            "00",
            "-1s",
            "1ns2",
            "0.1ns",
            "1s!",
            "PT5M",
            "1. s",
            "18446744073709551616s",
            "18446744073709551615s1s",
        ] {
            assert!(parse_duration(input).is_err(), "{input:?}");
        }
    }

    #[test]
    fn duration_diagnostics_remain_compact_and_parseable() {
        let d = Duration::new(90_061, 12_345_678);
        let text = format_duration(d);
        assert_eq!(text, "1 day 1h 1m 1s 12ms 345us 678ns");
        assert_eq!(parse_duration(&text).unwrap(), d);
        assert_eq!(format_duration(Duration::ZERO), "0s");
    }
}
