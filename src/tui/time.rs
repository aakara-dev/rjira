//! Relative times ("3h") from Jira timestamps like 2026-10-24T14:01:03.834+0530,
//! without a date crate.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the Unix epoch, honouring the UTC offset.
pub fn parse(ts: &str) -> Option<i64> {
    let b = ts.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let num = |r: std::ops::Range<usize>| ts.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (h, mi, s) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // Offset: the last "+HHMM"/"-HHMM"/"Z" after the time.
    let tail = &ts[19..];
    let offset = match tail.rfind(['+', '-']) {
        Some(i) => {
            let sign = if tail.as_bytes()[i] == b'-' { -1 } else { 1 };
            let digits: String = tail[i + 1..].chars().filter(char::is_ascii_digit).collect();
            let (oh, om) = (
                digits.get(0..2)?.parse::<i64>().ok()?,
                digits.get(2..4).and_then(|m| m.parse().ok()).unwrap_or(0),
            );
            sign * (oh * 3600 + om * 60)
        }
        None => 0,
    };
    Some(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s - offset)
}

/// Howard Hinnant's days_from_civil.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub fn ago(ts: Option<&str>, now: i64) -> String {
    let Some(t) = ts.and_then(parse) else {
        return String::new();
    };
    span(now - t)
}

/// A compact duration: now, 5m, 3h, 2d, 7w or 1y (negative counts as 0).
pub fn span(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        86_400..1_209_600 => format!("{}d", s / 86_400),
        1_209_600..31_536_000 => format!("{}w", s / 604_800),
        _ => format!("{}y", s / 31_536_000),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_jira_timestamps_with_offsets() {
        assert_eq!(parse("1970-01-01T00:00:00.000+0000"), Some(0));
        assert_eq!(parse("1970-01-01T05:30:00.000+0530"), Some(0));
        assert_eq!(
            parse("2026-10-24T14:01:03.834+0530"),
            parse("2026-10-24T08:31:03.000Z")
        );
        assert_eq!(parse("garbage"), None);
    }

    #[test]
    fn formats_relative_ages() {
        let t = parse("2026-01-01T00:00:00.000+0000").unwrap();
        let ts = Some("2026-01-01T00:00:00.000+0000");
        assert_eq!(ago(ts, t + 30), "now");
        assert_eq!(ago(ts, t + 3 * 3600), "3h");
        assert_eq!(ago(ts, t + 3 * 86_400), "3d");
        assert_eq!(ago(None, t), "");
    }
}
