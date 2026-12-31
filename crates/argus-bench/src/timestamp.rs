//! UTC timestamps for result documents (RFC 3339, whole seconds).

/// Formats the current time as `YYYY-MM-DDTHH:MM:SSZ`.
pub fn now_utc() -> String {
    format!("{:.0}", jiff::Timestamp::now())
}

/// Validates a user-supplied RFC 3339 UTC timestamp and normalizes it to whole seconds.
pub fn normalize(value: &str) -> Result<String, String> {
    parse_utc(value).ok_or_else(|| {
        format!("`{value}` is not an RFC 3339 UTC timestamp like 2026-10-08T12:00:00Z")
    })
}

fn parse_utc(input: &str) -> Option<String> {
    let raw = input.trim();
    let main = raw.get(..19)?;
    let year: u16 = main.get(..4)?.parse().ok()?;
    if year < 1970 || !matches!(main.as_bytes()[10], b'T' | b' ') {
        return None;
    }
    let tail = raw.get(19..)?;
    let rest = tail
        .strip_prefix('.')
        .map(|fraction| fraction.trim_start_matches(|c: char| c.is_ascii_digit()))
        .unwrap_or(tail);
    if !matches!(rest, "" | "Z" | "+00:00") {
        return None;
    }
    let parsed: jiff::Timestamp = format!("{main}Z").parse().ok()?;
    Some(format!("{parsed:.0}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_rejects() {
        assert_eq!(
            normalize("2026-10-08T12:34:56Z").unwrap(),
            "2026-10-08T12:34:56Z"
        );
        assert_eq!(
            normalize("2026-10-08T12:34:56.789Z").unwrap(),
            "2026-10-08T12:34:56Z"
        );
        assert_eq!(
            normalize("2026-10-08 12:34:56").unwrap(),
            "2026-10-08T12:34:56Z"
        );
        assert_eq!(
            normalize("2026-10-08T12:34:56+00:00").unwrap(),
            "2026-10-08T12:34:56Z"
        );
        for input in [
            "yesterday",
            "1969-12-31T23:59:59Z",
            "2026-02-29T00:00:00Z",
            "2026-10-08T12:34:56+01:00",
        ] {
            assert!(normalize(input).is_err(), "{input:?}");
        }
        let now = now_utc();
        assert!(now.ends_with('Z') && now.len() == 20, "{now}");
    }
}
