//! zip 的 DOS 时间戳与 Unix 秒互转。
//!
//! 两个方向都要，所以单独放一处：读的时候要显示和解出正确的时间，
//! 写的时候要把源文件的 mtime 塞进条目的 local header。

use zip::DateTime;


/// Unix 秒 → zip 记录里要写的 (DOS 时间, DOS 日期) 两个 u16。
///
/// 并行写入器自己拼 local header，用不上 `zip::DateTime` 类型，只要两个整数。
pub fn unix_to_dos_pair(secs: i64) -> Option<(u16, u16)> {
    let dt = unix_to_msdos(secs)?;
    let time = ((dt.hour() as u16) << 11) | ((dt.minute() as u16) << 5) | ((dt.second() as u16) / 2);
    let date = (((dt.year() - 1980) as u16) << 9) | ((dt.month() as u16) << 5) | dt.day() as u16;
    Some((time, date))
}

/// DOS 时间戳存的是"本地墙钟"，不是 UTC。
///
/// 先按 UTC 算出秒数，再减掉那一刻的系统时区偏移——不做这一步，国内用户
/// 看到的修改时间会整体早 8 小时。
pub fn msdos_to_unix(dt: DateTime) -> Option<i64> {
    if !dt.is_valid() {
        return None;
    }
    let days = days_from_civil(
        i64::from(dt.year()),
        i64::from(dt.month()),
        i64::from(dt.day()),
    );
    let local = days * 86_400
        + i64::from(dt.hour()) * 3_600
        + i64::from(dt.minute()) * 60
        + i64::from(dt.second());
    Some(local - local_offset(local))
}

/// Unix 秒 → DOS 时间戳。超出 zip 能表达的范围（1980–2107）就返回 `None`，
/// 让调用方保留库的默认值，而不是写一个错的时间进去。
pub fn unix_to_msdos(secs: i64) -> Option<DateTime> {
    let local = secs + local_offset(secs);
    let days = local.div_euclid(86_400);
    let rest = local.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    if !(1980..=2107).contains(&year) {
        return None;
    }
    DateTime::from_date_and_time(
        year as u16,
        month as u8,
        day as u8,
        (rest / 3_600) as u8,
        ((rest % 3_600) / 60) as u8,
        (rest % 60) as u8,
    )
    .ok()
}

/// Howard Hinnant 的 days_from_civil，避免为几行日期换算拉一个日期库。
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 上面的逆运算。
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(unix)]
fn local_offset(epoch: i64) -> i64 {
    // SAFETY: localtime_r 只往我们给的 tm 里写，不碰全局缓冲
    unsafe {
        let stamp = epoch as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&stamp, &mut tm).is_null() {
            0
        } else {
            tm.tm_gmtoff as i64
        }
    }
}

#[cfg(not(unix))]
fn local_offset(_epoch: i64) -> i64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_match_known_epochs() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2024, 12, 12), 20_069);
    }

    #[test]
    fn civil_roundtrip() {
        for day in [-1, 0, 11_017, 20_069, 46_000] {
            let (y, m, d) = civil_from_days(day);
            assert_eq!(days_from_civil(y, m, d), day);
        }
    }

    #[test]
    fn unix_msdos_roundtrip() {
        // 2024-12-12 12:00 本地时间
        let secs = days_from_civil(2024, 12, 12) * 86_400 + 12 * 3_600;
        let back = msdos_to_unix(unix_to_msdos(secs).unwrap()).unwrap();
        assert_eq!(back, secs);
    }
}