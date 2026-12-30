//! Сведение: читает клипы звуковых дорожек, пропускает через эффекты, громкость и общий ограничитель.
//! Один и тот же код звучит при просмотре и пишется в экспорт, поэтому результат совпадает.
use crate::audio::{AudioReader, sample_of};
use crate::dsp::*;
use crate::model::*;
use crate::time::{RATE, SMP, T};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

/// Полная задержка обработки. Она вычитается, наружу звук выходит без сдвига.
const LAT: usize = CHAIN_DELAY + LOOK - 1;
/// Плавный вход и выход на склейках, 3 мс: чтобы не щёлкало.
const EDGE: i64 = 144;

type Key = (u32, u32, i32);
fn key(c: &Clip) -> Key {
    (c.id, c.media, c.stream)
}
type Slot = Arc<Mutex<Option<AudioReader>>>;

pub struct Mixer {
    scene: Scene,
    /// Ключ - клип вместе с файлом и потоком: после отмены номер клипа может достаться другому файлу.
    readers: HashMap<Key, Slot>,
    chains: Vec<Chain>,
    gains: Vec<[f32; 2]>,
    master: f32,
    lim: Limiter,
    fifo: VecDeque<f32>,
    skip: usize,
    /// Номер следующего отсчёта, который будет прочитан из клипов.
    feed: i64,
    /// Пики дорожек и общего выхода с прошлого `take_peaks`.
    peaks: Vec<[f32; 2]>,
    realtime: bool,
}

impl Mixer {
    /// `realtime` - заранее открывать следующие клипы в фоне, чтобы воспроизведение не запиналось.
    pub fn new(scene: Scene, realtime: bool) -> Self {
        let mut m = Mixer {
            scene,
            readers: HashMap::new(),
            chains: vec![],
            gains: vec![],
            master: 1.0,
            lim: Limiter::default(),
            fifo: VecDeque::new(),
            skip: 0,
            feed: 0,
            peaks: vec![],
            realtime,
        };
        m.seek(0);
        m
    }
    pub fn seek(&mut self, t: T) {
        self.feed = sample_of(t);
        self.fifo.clear();
        self.skip = LAT;
        self.chains.clear();
        self.gains.clear();
        self.lim = Limiter::default();
        self.master = db_gain(self.scene.tl.master);
        self.fit();
    }
    /// Новая версия линейки, в том числе во время воспроизведения.
    pub fn set_scene(&mut self, s: Scene) {
        if s.tl.tracks.len() != self.scene.tl.tracks.len() {
            self.chains.clear();
            self.gains.clear();
        }
        if !Arc::ptr_eq(&s.pool, &self.scene.pool) {
            // Пропавший файл мог найтись: неудачные попытки открыть его забываем.
            self.readers.retain(|_, r| r.try_lock().is_ok_and(|r| r.is_some()));
        }
        self.scene = s;
        self.fit();
    }
    fn fit(&mut self) {
        let n = self.scene.tl.tracks.len();
        self.chains.resize_with(n, Chain::default);
        while self.gains.len() < n {
            self.gains.push(track_gain(&self.scene.tl, self.gains.len()));
        }
        self.gains.truncate(n);
        self.peaks.resize(n + 1, [0.0; 2]);
    }
    /// Пики по дорожкам, последний - общий выход.
    pub fn take_peaks(&mut self) -> Vec<[f32; 2]> {
        let n = self.peaks.len();
        std::mem::replace(&mut self.peaks, vec![[0.0; 2]; n])
    }

    pub fn render(&mut self, out: &mut [f32]) {
        let n = out.len();
        while self.fifo.len() < n {
            self.block();
        }
        for (o, s) in out.iter_mut().zip(self.fifo.drain(..n)) {
            *o = s;
        }
    }

    fn block(&mut self) {
        let tl = self.scene.tl.clone();
        let mut bus = vec![0f32; BLOCK * 2];
        let mut buf = vec![0f32; BLOCK * 2];
        for i in 0..tl.tracks.len() {
            self.read_track(&tl, i, &mut buf);
            self.chains[i].run(&tl.tracks[i].fx, &mut buf);
            let to = track_gain(&tl, i);
            let from = std::mem::replace(&mut self.gains[i], to);
            for (k, s) in buf.chunks_exact(2).enumerate() {
                let x = k as f32 / BLOCK as f32;
                for c in 0..2 {
                    let v = s[c] * (from[c] + (to[c] - from[c]) * x);
                    bus[k * 2 + c] += v;
                    self.peaks[i][c] = self.peaks[i][c].max(v.abs());
                }
            }
        }
        let to = db_gain(tl.master);
        let from = std::mem::replace(&mut self.master, to);
        for (k, s) in bus.chunks_exact_mut(2).enumerate() {
            let g = from + (to - from) * k as f32 / BLOCK as f32;
            s[0] *= g;
            s[1] *= g;
        }
        self.lim.run(&mut bus);
        for s in bus.chunks_exact(2) {
            for c in 0..2 {
                let p = &mut self.peaks[tl.tracks.len()][c];
                *p = p.max(s[c].abs());
            }
        }
        let cut = self.skip.min(BLOCK);
        self.skip -= cut;
        self.fifo.extend(&bus[cut * 2..]);
        self.feed += BLOCK as i64;
        if self.realtime && self.feed % (BLOCK as i64 * 10) < BLOCK as i64 {
            self.prefetch(&tl);
        }
    }

    fn read_track(&mut self, tl: &Timeline, i: usize, buf: &mut [f32]) {
        buf.fill(0.0);
        let (a, b) = (self.feed, self.feed + BLOCK as i64);
        let v = &tl.tracks[i].clips;
        let first = v.partition_point(|c| sample_of(c.end()) <= a);
        for n in first..v.len() {
            let c = &v[n];
            let (s, e) = (sample_of(c.start), sample_of(c.end()));
            if s >= b {
                break;
            }
            let (x, y) = (a.max(s), b.min(e));
            if x >= y {
                continue;
            }
            let slot = self.slot(c);
            let mut g = slot.lock().unwrap();
            let Some(r) = g.as_mut() else { continue };
            let part = &mut buf[(x - a) as usize * 2..(y - a) as usize * 2];
            r.read(source_sample(c, x), part);
            let gain = db_gain(c.gain);
            let soft_in = n == 0 || !c.continues(&v[n - 1]) || v[n - 1].gain != c.gain;
            let soft_out = v.get(n + 1).is_none_or(|w| !w.continues(c) || w.gain != c.gain);
            for (k, f) in part.chunks_exact_mut(2).enumerate() {
                let at = x + k as i64;
                let mut k = gain;
                if soft_in && at - s < EDGE {
                    k *= (at - s) as f32 / EDGE as f32;
                }
                if soft_out && e - at <= EDGE {
                    k *= (e - at - 1) as f32 / EDGE as f32;
                }
                f[0] *= k;
                f[1] *= k;
            }
        }
    }

    fn slot(&mut self, c: &Clip) -> Slot {
        let pool = &self.scene.pool;
        self.readers.entry(key(c)).or_insert_with(|| Arc::new(Mutex::new(pool.get(&c.media).and_then(|m| AudioReader::new(m, c.stream).ok())))).clone()
    }

    fn prefetch(&mut self, tl: &Timeline) {
        let (a, b) = ((self.feed - RATE * 3) * SMP, (self.feed + RATE * 2) * SMP);
        let near: Vec<Clip> = tl.tracks.iter().flat_map(|t| &t.clips).filter(|c| c.end() > a && c.start < b).cloned().collect();
        self.readers.retain(|id, _| near.iter().any(|c| key(c) == *id));
        for c in near.into_iter().filter(|c| c.start > self.feed * SMP) {
            if self.readers.contains_key(&key(&c)) {
                continue;
            }
            let Some(m) = self.scene.pool.get(&c.media).cloned() else { continue };
            let slot: Slot = Arc::default();
            self.readers.insert(key(&c), slot.clone());
            // Замок берём до возврата: иначе сведение может успеть увидеть пустую ячейку.
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut g = slot.lock().unwrap();
                let _ = tx.send(());
                if let Ok(mut r) = AudioReader::new(&m, c.stream) {
                    r.read(source_sample(&c, sample_of(c.start)), &mut []);
                    *g = Some(r);
                }
            });
            let _ = rx.recv();
        }
    }
}

/// Отсчёт исходного файла под отсчётом `at` линейки. У разрезанных подряд клипов результат непрерывен.
fn source_sample(c: &Clip, at: i64) -> i64 {
    sample_of(c.src - c.start + at * SMP).max(0)
}

fn track_gain(tl: &Timeline, i: usize) -> [f32; 2] {
    let t = &tl.tracks[i];
    let solo = tl.tracks.iter().any(|t| t.solo);
    if t.mute || (solo && !t.solo) {
        return [0.0; 2];
    }
    let g = db_gain(t.gain);
    // Баланс, а не панорама: в центре обе стороны без ослабления.
    [g * (1.0 - t.pan).min(1.0), g * (1.0 + t.pan).min(1.0)]
}
