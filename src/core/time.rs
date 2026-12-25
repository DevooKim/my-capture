//! Local dates and times for file names and lists.

/// A moment on this Mac's clock and calendar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Local {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    pub hour: i32,
    pub minute: i32,
    pub second: i32,
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub fn local(ms: i64) -> Local {
    let secs = ms.div_euclid(1000) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    Local {
        year: tm.tm_year + 1900,
        month: tm.tm_mon + 1,
        day: tm.tm_mday,
        hour: tm.tm_hour,
        minute: tm.tm_min,
        second: tm.tm_sec,
    }
}

/// When something was captured, as short as it can be said.
pub fn ago(at: i64, now: i64) -> String {
    let (a, n) = (local(at), local(now));
    let date = |l: Local| (l.year, l.month, l.day);
    if now - at < 60_000 {
        "방금".into()
    } else if date(a) == date(n) {
        let half = if a.hour < 12 { "오전" } else { "오후" };
        format!("{half} {}:{:02}", (a.hour + 11) % 12 + 1, a.minute)
    } else if date(a) == date(local(now - 86_400_000)) {
        "어제".into()
    } else if a.year == n.year {
        format!("{}월 {}일", a.month, a.day)
    } else {
        format!("{}년 {}월 {}일", a.year, a.month, a.day)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_when() {
        let now = now_ms();
        assert_eq!(ago(now - 5_000, now), "방금");
        assert_eq!(ago(now + 5_000, now), "방금", "a clock set back");
        let old = ago(now - 400 * 86_400_000, now);
        assert!(old.contains('년') && old.contains('월'), "{old}");
        let noon = |l: Local| now - ((l.hour * 3600 + l.minute * 60 + l.second) as i64) * 1000;
        // Midnight today is written as 오전 12:00, not 0:00.
        let midnight = noon(local(now));
        if now - midnight > 60_000 {
            assert_eq!(ago(midnight, now), "오전 12:00");
            assert_eq!(ago(midnight - 3_600_000, now), "어제");
        }
    }
}
