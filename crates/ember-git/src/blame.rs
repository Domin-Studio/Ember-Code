//! `git blame --porcelain` for one line.

/// Who last changed a line, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameLine {
    pub author: String,
    /// (year, month, day) in the author's time zone.
    pub date: (i64, u32, u32),
    pub summary: String,
    /// The line has changes that aren't committed.
    pub uncommitted: bool,
}

/// Parses porcelain output for a single line.
pub fn parse_porcelain(out: &str) -> Option<BlameLine> {
    let mut lines = out.lines();
    let sha = lines.next()?.split_whitespace().next()?;
    let uncommitted = sha.chars().all(|c| c == '0');
    let (mut author, mut time, mut tz, mut summary) = (String::new(), 0i64, 0i64, String::new());
    for l in lines {
        if let Some(v) = l.strip_prefix("author ") {
            author = v.to_string();
        } else if let Some(v) = l.strip_prefix("author-time ") {
            time = v.trim().parse().ok()?;
        } else if let Some(v) = l.strip_prefix("author-tz ") {
            tz = tz_offset(v.trim());
        } else if let Some(v) = l.strip_prefix("summary ") {
            summary = v.to_string();
        } else if l.starts_with('\t') {
            break;
        }
    }
    Some(BlameLine { author, date: date_of(time + tz), summary, uncommitted })
}

/// "+0130" → seconds east of UTC.
fn tz_offset(tz: &str) -> i64 {
    let sign = if tz.starts_with('-') { -1 } else { 1 };
    let digits = tz.trim_start_matches(['+', '-']);
    let (h, m) =
        (digits.get(..2).and_then(|h| h.parse::<i64>().ok()), digits.get(2..4).and_then(|m| m.parse::<i64>().ok()));
    sign * (h.unwrap_or(0) * 3600 + m.unwrap_or(0) * 60)
}

/// Calendar date of a Unix time (proleptic Gregorian, H. Hinnant's algorithm).
pub fn date_of(unix: i64) -> (i64, u32, u32) {
    let z = unix.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_of(0), (1970, 1, 1));
        assert_eq!(date_of(1_700_000_000), (2023, 11, 14));
        assert_eq!(date_of(951_782_400), (2000, 2, 29), "leap day");
        assert_eq!(date_of(-86_400), (1969, 12, 31));
    }

    #[test]
    fn porcelain() {
        let out = "4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e 3 3 1\nauthor Ada Lovelace\nauthor-mail <ada@example.com>\n\
                   author-time 1700000000\nauthor-tz -0100\ncommitter Ada\nsummary Add the engine\nfilename a.rs\n\tlet x = 1;\n";
        let b = parse_porcelain(out).unwrap();
        assert_eq!(b.author, "Ada Lovelace");
        assert_eq!(b.date, (2023, 11, 14), "22:13 UTC is still the 14th at -01:00");
        assert_eq!(b.summary, "Add the engine");
        assert!(!b.uncommitted);
        let zero = format!(
            "{} 1 1 1\nauthor Not Committed Yet\nauthor-time 0\nauthor-tz +0000\nsummary x\n\tline\n",
            "0".repeat(40)
        );
        assert!(parse_porcelain(&zero).unwrap().uncommitted);
        assert_eq!(parse_porcelain(""), None);
    }
}
