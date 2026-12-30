//! Волна звука. Считается в фоне по плиткам: сначала то, что видно на экране, и сначала редко,
//! потом подробно. Поэтому даже у суточной записи очертания появляются сразу. Готовое хранится на диске.
use crate::audio::AudioReader;
use crate::media::Media;
use crate::time::{RATE, SMP, T};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};

/// Идёт воспроизведение: волна читает диск вполсилы, чтобы картинка и звук не запинались.
pub static PLAYING: AtomicBool = AtomicBool::new(false);

/// Отсчётов звука в одном столбике: 200 столбиков в секунду.
const STEP: usize = 240;
const PER: usize = 2048;
const MIPS: usize = 64;
const TILE: T = (STEP * PER) as T * SMP;

struct Tile {
    p: Vec<u8>,
    mip: [u8; PER / MIPS],
    max: u8,
}
impl Tile {
    fn new(p: Vec<u8>) -> Arc<Self> {
        let mut mip = [0; PER / MIPS];
        for (m, c) in mip.iter_mut().zip(p.chunks(MIPS)) {
            *m = c.iter().copied().max().unwrap_or(0);
        }
        Arc::new(Tile { max: mip.iter().copied().max().unwrap_or(0), p, mip })
    }
    fn range(&self, a: usize, b: usize) -> u8 {
        if a == 0 && b >= PER {
            return self.max;
        }
        let (mut i, mut m) = (a, 0);
        while i < b {
            if i % MIPS == 0 && i + MIPS <= b {
                m = m.max(self.mip[i / MIPS]);
                i += MIPS;
            } else {
                m = m.max(self.p[i]);
                i += 1;
            }
        }
        m
    }
}

struct Inner {
    tiles: Mutex<Vec<Option<Arc<Tile>>>>,
    view: Mutex<(usize, usize)>,
    cv: Condvar,
    quit: AtomicBool,
}
pub struct Wave {
    i: Arc<Inner>,
    n: usize,
}

impl Wave {
    pub fn new(m: &Arc<Media>, stream: i32, wake: impl Fn() + Send + 'static) -> Self {
        let n = (m.dur / TILE + 1) as usize;
        let i = Arc::new(Inner { tiles: Mutex::new(vec![None; n]), view: Mutex::new((0, n)), cv: Condvar::new(), quit: AtomicBool::new(false) });
        let (a, m) = (i.clone(), m.clone());
        std::thread::Builder::new().name("wave".into()).spawn(move || work(a, m, stream, n, wake)).unwrap();
        Wave { i, n }
    }
    /// Пики для столбиков экрана: `at(k)` - начало k-го столбика во времени файла. `None` - ещё не
    /// посчитано. Второе значение `false` - оценка по ближайшему готовому куску.
    pub fn sample(&self, n: usize, at: impl Fn(usize) -> T, out: &mut Vec<Option<(f32, bool)>>) {
        out.clear();
        if n == 0 {
            return;
        }
        let tiles = self.i.tiles.lock().unwrap();
        for k in 0..n {
            let a = (at(k) / (STEP as T * SMP)).max(0) as usize;
            let b = ((at(k + 1) / (STEP as T * SMP)).max(0) as usize).max(a + 1);
            let (mut best, mut some) = (0u8, false);
            for t in a / PER..=((b - 1) / PER).min(self.n.saturating_sub(1)) {
                if let Some(x) = tiles.get(t).and_then(|x| x.as_ref()) {
                    some = true;
                    best = best.max(x.range(a.max(t * PER) - t * PER, b.min((t + 1) * PER) - t * PER));
                }
            }
            let near = || {
                let (c, far) = (a / PER, 140);
                (1..far).find_map(|d| [c.checked_sub(d), Some(c + d)].into_iter().flatten().find_map(|t| tiles.get(t)?.as_ref())).map(|t| t.max)
            };
            out.push(if some { Some((best as f32 / 255.0, true)) } else { near().filter(|_| b - a > PER / 4).map(|v| (v as f32 / 255.0, false)) });
        }
        drop(tiles);
        let v = ((at(0) / TILE).max(0) as usize, ((at(n) / TILE).max(0) as usize + 1).min(self.n));
        let mut g = self.i.view.lock().unwrap();
        if *g != v {
            *g = v;
            self.i.cv.notify_all();
        }
    }
}
impl Drop for Wave {
    fn drop(&mut self) {
        self.i.quit.store(true, SeqCst);
    }
}

fn next(tiles: &[Option<Arc<Tile>>], (a, b): (usize, usize), last: usize) -> Option<usize> {
    let b = b.min(tiles.len());
    // Видимое: сначала каждая 256-я плитка, потом каждая 64-я и так далее.
    for s in [256, 64, 16] {
        if b.saturating_sub(a) > s * 4
            && let Some(i) = (a.div_ceil(s) * s..b).step_by(s).find(|i| tiles[*i].is_none()) {
                return Some(i);
            }
    }
    // Подряд от последней: читать дальше без перехода дешевле всего.
    let near = |r: std::ops::Range<usize>| r.into_iter().find(|i| tiles[*i].is_none());
    let from = last.clamp(a.min(b), b);
    near(from..b).or_else(|| near(a.min(b)..from)).or_else(|| near(b..tiles.len())).or_else(|| near(0..tiles.len()))
}

fn work(i: Arc<Inner>, m: Arc<Media>, stream: i32, n: usize, wake: impl Fn()) {
    let file = cache_file(&m, stream);
    if let Some(d) = file.as_ref().and_then(|f| std::fs::read(f).ok()).filter(|d| d.len() == n * PER) {
        let v = d.chunks(PER).map(|c| Some(Tile::new(c.to_vec()))).collect();
        *i.tiles.lock().unwrap() = v;
        wake();
        return;
    }
    let Ok(mut r) = AudioReader::new(&m, stream).map(|r| r.bulk()) else { return };
    let mut buf = vec![0f32; STEP * PER * 2];
    let mut last = 0;
    let mut told = std::time::Instant::now();
    loop {
        if i.quit.load(Relaxed) {
            return;
        }
        let view = *i.view.lock().unwrap();
        let Some(k) = next(&i.tiles.lock().unwrap(), view, last) else { break };
        let begun = std::time::Instant::now();
        r.read((k * PER * STEP) as i64, &mut buf);
        if PLAYING.load(Relaxed) {
            std::thread::sleep(begun.elapsed().mul_f32(3.0).min(std::time::Duration::from_millis(400)));
        }
        let p = buf.as_chunks::<{ STEP * 2 }>().0.iter().map(|c| (c.iter().fold(0f32, |a, b| a.max(b.abs())).min(1.0) * 255.0).round() as u8).collect();
        i.tiles.lock().unwrap()[k] = Some(Tile::new(p));
        last = k + 1;
        if told.elapsed().as_millis() > 60 {
            told = std::time::Instant::now();
            wake();
        }
    }
    wake();
    if let Some(f) = file {
        let d: Vec<u8> = i.tiles.lock().unwrap().iter().flatten().flat_map(|t| t.p.iter().copied()).collect();
        let tmp = f.with_extension(format!("{stream}.tmp"));
        if std::fs::write(&tmp, d).is_ok() {
            let _ = std::fs::rename(tmp, &f);
        }
        prune(&f);
    }
}

pub fn data_dir() -> Option<PathBuf> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let (d, old) = (root.join("SimpleVideoCutter"), root.join("VideoCutter"));
    // Раньше программа называлась VideoCutter. Настройки и автосохранения забираем с собой, а если
    // папка занята (открыта прежняя версия), пока работаем с ней: монтажи не должны потеряться.
    if !d.exists() && old.exists() && std::fs::rename(&old, &d).is_err() {
        return Some(old);
    }
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}
fn cache_file(m: &Media, stream: i32) -> Option<PathBuf> {
    // Короткие записи считаются мгновенно, их не храним.
    if m.dur < 600 * RATE * SMP {
        return None;
    }
    let d = data_dir()?.join("waves");
    std::fs::create_dir_all(&d).ok()?;
    let t = std::fs::metadata(&m.path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
    // FNV-1a: нужен стабильный между запусками хеш, а не случайный из стандартной библиотеки.
    let mut h = 0xcbf29ce484222325u64;
    for b in format!("{}|{}|{t}|{stream}|v1", m.path.display(), m.bytes).bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    Some(d.join(format!("{h:016x}.wave")))
}
/// Держим не больше 400 МБ: самые старые волны удаляем, их всегда можно посчитать заново.
fn prune(f: &std::path::Path) {
    let Some(rd) = f.parent().and_then(|d| std::fs::read_dir(d).ok()) else { return };
    let mut v: Vec<_> = rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "wave")).filter_map(|e| e.metadata().ok().map(|m| (m.modified().ok(), m.len(), e.path()))).collect();
    v.sort();
    let mut sum: u64 = v.iter().map(|x| x.1).sum();
    for (_, n, p) in v {
        if sum <= 400 << 20 {
            break;
        }
        let _ = std::fs::remove_file(p);
        sum -= n;
    }
}
