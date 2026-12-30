//! Время хранится целым числом «тиков» (flicks): 705 600 000 в секунде.
//! На это число нацело делятся все обычные частоты кадров и звука, поэтому ошибка не копится
//! даже на записи в сутки.
use serde::{Deserialize, Serialize};

pub type T = i64;
pub const SEC: T = 705_600_000;
/// Частота, в которой редактор сводит звук.
pub const RATE: i64 = 48_000;
/// Тиков в одном звуковом отсчёте.
pub const SMP: T = SEC / RATE;

pub fn secs(s: f64) -> T {
    (s * SEC as f64).round() as T
}
pub fn to_secs(t: T) -> f64 {
    t as f64 / SEC as f64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fps {
    pub num: i32,
    pub den: i32,
}

impl Fps {
    pub const fn new(num: i32, den: i32) -> Self {
        Self { num, den }
    }
    pub fn hz(self) -> f64 {
        self.num as f64 / self.den as f64
    }
    /// Длительность кадра в тиках.
    pub fn frame(self) -> T {
        SEC * self.den as i64 / self.num as i64
    }
    /// Номер кадра, в который попадает время.
    pub fn index(self, t: T) -> i64 {
        t.div_euclid(self.frame())
    }
    /// Ближайшая граница кадра.
    pub fn snap(self, t: T) -> T {
        let f = self.frame();
        (t + f / 2).div_euclid(f) * f
    }
    /// Частота монтажа для записи со средней частотой `hz`. У созвонов и NVIDIA App частота плавает,
    /// поэтому берём ближайшую стандартную, а не среднюю из файла.
    pub fn standard(hz: f64) -> Fps {
        const L: [Fps; 13] = [
            Fps::new(24000, 1001),
            Fps::new(24, 1),
            Fps::new(25, 1),
            Fps::new(30000, 1001),
            Fps::new(30, 1),
            Fps::new(48, 1),
            Fps::new(50, 1),
            Fps::new(60000, 1001),
            Fps::new(60, 1),
            Fps::new(90, 1),
            Fps::new(120, 1),
            Fps::new(144, 1),
            Fps::new(240, 1),
        ];
        if !hz.is_finite() || hz < 23.0 {
            return Fps::new(30, 1);
        }
        *L.iter().min_by(|a, b| (a.hz() - hz).abs().total_cmp(&(b.hz() - hz).abs())).unwrap()
    }
}

/// `ЧЧ:ММ:СС:КК`
pub fn timecode(t: T, fps: Fps) -> String {
    let neg = if t < 0 { "-" } else { "" };
    let t = t.abs();
    let s = t / SEC;
    let f = (t % SEC) / fps.frame();
    format!("{neg}{:02}:{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60, f)
}

/// Короткая длительность для человека: `1:02:03` или `2:03`.
pub fn human(t: T) -> String {
    let s = (t as f64 / SEC as f64).round() as i64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Разбор введённого таймкода: `1:02:03:15`, `2:03`, `45`, `12.5`.
pub fn parse_timecode(s: &str, fps: Fps) -> Option<T> {
    let p: Vec<&str> = s.trim().split([':', ';']).collect();
    let n = |x: &str| x.trim().replace(',', ".").parse::<f64>().ok().filter(|v| *v >= 0.0 && v.is_finite());
    let (hms, fr) = match p.len() {
        4 => (&p[..3], n(p[3])?),
        1..=3 => (&p[..], 0.0),
        _ => return None,
    };
    let mut v = 0.0;
    for x in hms {
        v = v * 60.0 + n(x)?;
    }
    if v > 1.0e6 {
        return None;
    }
    Some(secs(v) + fr as i64 * fps.frame())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frames_are_exact() {
        for (n, d) in [(24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1), (120, 1), (144, 1)] {
            assert_eq!(SEC * d % n, 0, "{n}/{d}");
        }
        assert_eq!(SEC % RATE, 0);
        assert_eq!(SEC % 44_100, 0);
    }
    #[test]
    fn standard_rates() {
        assert_eq!(Fps::standard(59.95), Fps::new(60000, 1001));
        assert_eq!(Fps::standard(60.001), Fps::new(60, 1));
        assert_eq!(Fps::standard(29.8), Fps::new(30000, 1001));
        assert_eq!(Fps::standard(14.0), Fps::new(30, 1));
        assert_eq!(Fps::standard(f64::NAN), Fps::new(30, 1));
    }
    #[test]
    fn timecodes() {
        let f = Fps::new(60, 1);
        assert_eq!(timecode(secs(86399.0) + 59 * f.frame(), f), "23:59:59:59");
        assert_eq!(parse_timecode("1:02:03:15", f), Some(secs(3723.0) + 15 * f.frame()));
        assert_eq!(parse_timecode("2:03", f), Some(secs(123.0)));
        assert_eq!(parse_timecode("12,5", f), Some(secs(12.5)));
        assert_eq!(parse_timecode("x", f), None);
        assert_eq!(f.snap(f.frame() * 7 + 3), f.frame() * 7);
    }
}
