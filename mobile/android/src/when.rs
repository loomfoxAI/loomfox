//! Times as the boards write them: how long ago ("1m", "12m", "3h"), and a time of day in the
//! phone's own zone and 12 or 24 hour setting ("9:42"). The computer sends RFC 3339.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::jvm;

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_secs()).unwrap_or(0)
}

/// Unix seconds of an RFC 3339 time (`2026-12-21T09:42:00Z`, `…09:42:00.5+09:00`).
pub fn unix(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || !matches!(bytes[10], b'T' | b't' | b' ') {
        return None;
    }
    let num = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (num(0..4)?, num(5..7)?, num(8..10)?);
    let (hour, minute, second) = (num(11..13)?, num(14..16)?, num(17..19)?);
    // The zone: Z, or ±hh:mm after any fraction of a second.
    let rest = &text[19..];
    let rest = rest.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let offset = match rest.as_bytes().first() {
        None | Some(b'Z' | b'z') => 0,
        Some(sign @ (b'+' | b'-')) => {
            let hours = rest.get(1..3)?.parse::<i64>().ok()?;
            let minutes = rest.get(4..6).and_then(|m| m.parse::<i64>().ok()).unwrap_or(0);
            let off = hours * 3600 + minutes * 60;
            if *sign == b'+' { off } else { -off }
        },
        _ => return None,
    };
    // Days since 1970 from the civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second - offset).ok()
}

/// How long ago `text` was: "now", "12m", "3h", "2d".
pub fn ago(text: &str) -> String {
    let Some(then) = unix(text) else { return String::new() };
    let secs = now().saturating_sub(then);
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// The date of `seconds` as the boards write it ("3 Dec"), in UTC.
pub fn date(seconds: u64) -> String {
    // The civil date from days since 1970 (Howard Hinnant's algorithm, the inverse of `unix`).
    let z = (seconds / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{day} {}", MONTHS[(month - 1) as usize])
}

/// The time of day of `seconds`, as this phone writes it.
pub fn clock(seconds: u64) -> String {
    jvm::clock(seconds)
}

