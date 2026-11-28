//! L0: frames, milliseconds, timecode, frame snapping (integer, exact).
//!
//! Ports Warnwatch's `src/shared/timecode.ts` (same accepted syntax and same output), but works in
//! integer milliseconds instead of float seconds. Every number that comes from a file or from the
//! user is hostile: parsing uses checked arithmetic, the frame maths runs in `i128` and saturates.

/// A time in milliseconds. Signed so that a bad input cannot wrap; formatting clamps below zero.
pub type Ms = i64;

/// Parse a timecode into milliseconds.
///
/// Accepts `"H:MM:SS"`, `"MM:SS"`, `"SS"` and a fractional last part (`"1:02:03.5"`). Only the
/// first group may have more than two digits, and minutes and seconds must be below 60. Fraction
/// digits beyond the third are ignored (truncated). Returns `None` for anything else, including
/// overflow.
#[must_use]
pub fn parse_timecode(text: &str) -> Option<Ms> {
    let t = text.trim();
    let (main, frac) = match t.split_once('.') {
        Some((m, f)) => (m, Some(f)),
        None => (t, None),
    };
    if main.is_empty() {
        return None;
    }
    let mut secs: u64 = 0;
    let mut groups = 0_u32;
    for (i, part) in main.split(':').enumerate() {
        groups += 1;
        if groups > 3 || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if i > 0 && part.len() > 2 {
            return None;
        }
        let v: u64 = part.parse().ok()?;
        if i > 0 && v >= 60 {
            return None;
        }
        secs = secs.checked_mul(60)?.checked_add(v)?;
    }
    let frac_ms = match frac {
        None => 0,
        Some(f) => parse_fraction_ms(f)?,
    };
    let total = secs.checked_mul(1000)?.checked_add(frac_ms)?;
    Ms::try_from(total).ok()
}

/// `"5"` is 500 ms, `"05"` is 50 ms, `"1234"` is 123 ms. Non-digits or an empty fraction are rejected.
fn parse_fraction_ms(f: &str) -> Option<u64> {
    if f.is_empty() || !f.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut value = 0_u64;
    let mut digits = 0_u32;
    for b in f.bytes().take(3) {
        value = value * 10 + u64::from(b - b'0');
        digits += 1;
    }
    while digits < 3 {
        value *= 10;
        digits += 1;
    }
    Some(value)
}

/// Format as `"H:MM:SS"`, or `"M:SS"` when there are no hours. Milliseconds are dropped (floored)
/// and negative input is clamped to zero.
#[must_use]
pub fn format_timecode(ms: Ms) -> String {
    let s = ms.max(0) / 1000;
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m}:{sec:02}") }
}

/// The Studio's own format, `"H:MM:SS.mmm"` (hours always shown). Negative input is clamped to zero.
#[must_use]
pub fn format_timecode_ms(ms: Ms) -> String {
    let ms = ms.max(0);
    let s = ms / 1000;
    format!("{}:{:02}:{:02}.{:03}", s / 3600, (s % 3600) / 60, s % 60, ms % 1000)
}

/// A frame rate as an exact rational (`24000/1001` is not `23.976`). Numerator and denominator are
/// both non-zero by construction, so the frame maths never divides by zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fps {
    num: u32,
    den: u32,
}

impl Fps {
    /// 24 fps.
    pub const FPS_24: Fps = Fps { num: 24, den: 1 };

    /// `None` when either part is zero.
    #[must_use]
    pub fn new(num: u32, den: u32) -> Option<Self> {
        (num > 0 && den > 0).then_some(Self { num, den })
    }

    /// Parse ffprobe's `"24000/1001"` or a plain integer `"24"`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        match t.split_once('/') {
            Some((n, d)) => Self::new(n.trim().parse().ok()?, d.trim().parse().ok()?),
            None => Self::new(t.parse().ok()?, 1),
        }
    }

    /// Numerator.
    #[must_use]
    pub fn num(self) -> u32 {
        self.num
    }

    /// Denominator.
    #[must_use]
    pub fn den(self) -> u32 {
        self.den
    }

    /// The start time of `frame`, rounded half up to the nearest millisecond. Saturates.
    #[must_use]
    pub fn frame_to_ms(self, frame: i64) -> Ms {
        let (num, den) = (i128::from(self.num), i128::from(self.den));
        let x = i128::from(frame) * 1000 * den;
        saturate((x * 2 + num).div_euclid(2 * num))
    }

    /// The frame whose start is nearest to `ms` (ties round up). Saturates.
    #[must_use]
    pub fn ms_to_frame(self, ms: Ms) -> i64 {
        let (num, den) = (i128::from(self.num), i128::from(self.den));
        let unit = 1000 * den;
        saturate((i128::from(ms) * num * 2 + unit).div_euclid(2 * unit))
    }

    /// Snap `ms` onto the frame grid. Idempotent.
    #[must_use]
    pub fn snap_ms(self, ms: Ms) -> Ms {
        self.frame_to_ms(self.ms_to_frame(ms))
    }

    /// Frame duration in milliseconds, rounded half up. At least 1ms.
    #[must_use]
    pub fn frame_duration_ms(self) -> Ms {
        let dur = self.frame_to_ms(1) - self.frame_to_ms(0);
        if dur <= 0 { 1 } else { dur }
    }
}

/// D20: for exact seeks, aim half a frame before the requested frame start so the first frame at
/// or after the target is the requested frame.
#[must_use]
pub fn seek_target_half_frame_before(target_ms: Ms, fps: Fps) -> Ms {
    let target = target_ms.max(0);
    let frame = fps.ms_to_frame(target);
    let start = fps.frame_to_ms(frame);
    let half = fps.frame_duration_ms() / 2;
    (start - half).max(0)
}

fn saturate(x: i128) -> i64 {
    i64::try_from(x).unwrap_or(if x < 0 { i64::MIN } else { i64::MAX })
}

#[cfg(test)]
mod tests {
    use super::{Fps, format_timecode, format_timecode_ms, parse_timecode, seek_target_half_frame_before};

    // Ported from Warnwatch src/shared/timecode.test.ts (seconds there, milliseconds here).

    #[test]
    fn a_timecode_parses_into_milliseconds() {
        assert_eq!(parse_timecode("0:00:00"), Some(0));
        assert_eq!(parse_timecode("1:02:03"), Some(3_723_000));
        assert_eq!(parse_timecode("02:03"), Some(123_000));
        assert_eq!(parse_timecode("45"), Some(45_000));
        assert_eq!(parse_timecode("  1:00  "), Some(60_000));
        assert_eq!(parse_timecode("1:02:03.5"), Some(3_723_500));
    }

    #[test]
    fn rubbish_does_not_parse() {
        for bad in ["", "   ", "abc", "1:2:3:4", "-5", "1:99:99", "1:", ":5", ".5", "1.", "1:02:003", "1.5x"] {
            assert_eq!(parse_timecode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn fractions_are_truncated_to_milliseconds() {
        assert_eq!(parse_timecode("0.05"), Some(50));
        assert_eq!(parse_timecode("0.1239"), Some(123));
    }

    #[test]
    fn hostile_numbers_do_not_overflow() {
        assert_eq!(parse_timecode("99999999999999999999999"), None);
        assert_eq!(parse_timecode("18446744073709551615"), None);
        assert_eq!(parse_timecode("9223372036854775"), Some(9_223_372_036_854_775_000));
        assert_eq!(parse_timecode("9223372036854776"), None);
    }

    #[test]
    fn milliseconds_format_as_a_timecode() {
        assert_eq!(format_timecode(0), "0:00");
        assert_eq!(format_timecode(63_000), "1:03");
        assert_eq!(format_timecode(3_723_000), "1:02:03");
        assert_eq!(format_timecode(-5_000), "0:00");
        assert_eq!(format_timecode(891_682), "14:51");
        assert_eq!(format_timecode(3_723_400), "1:02:03");
        assert!(!format_timecode(i64::MAX).is_empty());
    }

    #[test]
    fn studio_format_keeps_milliseconds() {
        assert_eq!(format_timecode_ms(891_682), "0:14:51.682");
        assert_eq!(format_timecode_ms(3_723_400), "1:02:03.400");
        assert_eq!(format_timecode_ms(-1), "0:00:00.000");
    }

    #[test]
    fn parse_then_format_round_trips_whole_seconds() {
        for s in [0_i64, 1, 59, 60, 3599, 3600, 7325, 86_399] {
            let text = format_timecode_ms(s * 1000);
            assert_eq!(parse_timecode(&text), Some(s * 1000), "{text}");
        }
    }

    #[test]
    fn fps_needs_non_zero_parts() {
        assert_eq!(Fps::new(0, 1), None);
        assert_eq!(Fps::new(24, 0), None);
        assert_eq!(Fps::parse("24000/1001"), Fps::new(24000, 1001));
        assert_eq!(Fps::parse("24"), Some(Fps::FPS_24));
        assert_eq!(Fps::parse("0/0"), None);
        assert_eq!(Fps::parse("x"), None);
    }

    #[test]
    fn frames_at_24_fps() {
        let f = Fps::FPS_24;
        assert_eq!(f.frame_to_ms(0), 0);
        assert_eq!(f.frame_to_ms(1), 42); // 41.67
        assert_eq!(f.frame_to_ms(24), 1000);
        assert_eq!(f.ms_to_frame(1000), 24);
        assert_eq!(f.ms_to_frame(20), 0); // before the midpoint of frame 0
        assert_eq!(f.ms_to_frame(21), 1);
    }

    #[test]
    fn ntsc_rate_is_exact() {
        let f = Fps::new(24000, 1001).unwrap_or(Fps::FPS_24);
        assert_eq!(f.frame_to_ms(24000), 1_001_000);
        assert_eq!(f.ms_to_frame(1_001_000), 24000);
    }

    #[test]
    fn snapping_is_idempotent_and_lands_on_the_grid() {
        let f = Fps::new(24000, 1001).unwrap_or(Fps::FPS_24);
        for ms in [0_i64, 1, 41, 42, 43, 891_682, 3_723_400, 7_200_000] {
            let once = f.snap_ms(ms);
            assert_eq!(f.snap_ms(once), once, "{ms}");
            assert!((once - ms).abs() <= 21, "{ms} -> {once}");
        }
    }

    #[test]
    fn frame_maths_saturates_instead_of_panicking() {
        let f = Fps::FPS_24;
        for v in [i64::MIN, i64::MAX, -1, 0, 1] {
            let _ = f.frame_to_ms(v);
            let _ = f.ms_to_frame(v);
            let _ = f.snap_ms(v);
        }
        assert_eq!(f.frame_to_ms(i64::MAX), i64::MAX);
        assert_eq!(f.frame_to_ms(i64::MIN), i64::MIN);
    }

    #[test]
    fn d20_half_frame_before_target_is_inside_requested_frame_interval() {
        let fps = Fps::new(24000, 1001).unwrap_or(Fps::FPS_24);
        for frame in [0_i64, 1, 2, 1445, 21674, 43348, 68634, 100_000] {
            let start = fps.frame_to_ms(frame);
            let target = start.saturating_add(1);
            let seek_to = seek_target_half_frame_before(target, fps);
            if start > 0 {
                assert!(seek_to < start, "seek_to {seek_to} should be before frame start {start}");
            } else {
                assert_eq!(seek_to, 0);
            }
            assert!(start.saturating_sub(seek_to) <= fps.frame_duration_ms());
        }
    }
}
