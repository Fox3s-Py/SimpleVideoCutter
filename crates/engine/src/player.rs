//! Воспроизведение. Главные часы - звуковая карта: картинка подстраивается под звук,
//! поэтому они не расходятся, сколько бы запись ни длилась.
use crate::frames::{AHEAD, Frames};
use crate::mixer::Mixer;
use crate::model::Scene;
use crate::time::{RATE, SEC, SMP, T};
use crate::video::{Frame, FrameCache};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Still(T),
    /// Скорость: 1, 2, 4 вперёд или -1, -2, -4 назад.
    Play(T, i32),
}
struct Ctl {
    scene: Scene,
    mode: Mode,
}
/// Что уже отдано звуковой карте.
struct Ring {
    q: VecDeque<[f32; 2]>,
    /// Сколько отсчётов сыграно с начала воспроизведения и когда это было.
    played: u64,
    at: Instant,
    latency: f64,
    /// К какому запуску относится содержимое.
    generation: u64,
}
struct Shared {
    ctl: Mutex<Ctl>,
    cv: Condvar,
    /// Меняется при каждом переходе, запуске и остановке: по нему потоки бросают устаревшую работу.
    generation: AtomicU64,
    scene_rev: AtomicU64,
    queue: Mutex<VecDeque<(u64, T, Option<Frame>)>>,
    ring: Mutex<Ring>,
    peaks: Mutex<Vec<[f32; 2]>>,
    quit: AtomicBool,
    /// Частота звуковой карты, 0 - звука нет.
    rate: AtomicU32,
    /// Звуковое устройство пропало (вынули наушники).
    broken: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

pub struct Player {
    sh: Arc<Shared>,
    cache: Arc<FrameCache>,
    _stream: Option<cpal::Stream>,
    rate: u32,
    mode: Mode,
    started: Instant,
    shown: (T, Option<Frame>),
    /// Кадр уже точный (а не ближайший по пути при быстрой прокрутке).
    exact: bool,
}

const QUEUE: usize = 20;

impl Player {
    pub fn new(scene: Scene, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let sh = Arc::new(Shared {
            ctl: Mutex::new(Ctl { scene: scene.clone(), mode: Mode::Still(0) }),
            cv: Condvar::new(),
            generation: AtomicU64::new(1),
            scene_rev: AtomicU64::new(1),
            queue: Mutex::default(),
            ring: Mutex::new(Ring { q: VecDeque::new(), played: 0, at: Instant::now(), latency: 0.0, generation: 0 }),
            peaks: Mutex::default(),
            quit: AtomicBool::new(false),
            rate: AtomicU32::new(0),
            broken: AtomicBool::new(false),
            wake: Box::new(wake),
        });
        let out = open_output(&sh);
        let rate = out.as_ref().map_or(0, |o| o.1);
        sh.rate.store(rate, SeqCst);
        let cache = Arc::new(FrameCache::new(480 << 20));
        let (a, c) = (sh.clone(), cache.clone());
        std::thread::Builder::new().name("video".into()).spawn(move || video_thread(a, c)).unwrap();
        let a = sh.clone();
        std::thread::Builder::new().name("audio".into()).spawn(move || audio_thread(a)).unwrap();
        Player { sh, cache, _stream: out.map(|o| o.0), rate, mode: Mode::Still(0), started: Instant::now(), shown: (0, None), exact: true }
    }
    pub fn has_sound(&self) -> bool {
        self.rate > 0
    }

    fn set(&mut self, mode: Mode) {
        let was_playing = matches!(self.mode, Mode::Play(..));
        self.mode = mode;
        self.exact = false;
        self.started = Instant::now();
        let mut c = self.sh.ctl.lock().unwrap();
        c.mode = mode;
        let g = self.sh.generation.fetch_add(1, SeqCst) + 1;
        let mut r = self.sh.ring.lock().unwrap();
        r.q.clear();
        r.played = 0;
        r.at = Instant::now();
        r.generation = g;
        drop(r);
        if was_playing {
            // Кадры, приготовленные на будущее, больше не нужны.
            self.sh.queue.lock().unwrap().clear();
        }
        self.sh.cv.notify_all();
    }
    /// Открыть звуковое устройство заново: прежнее пропало или его не было.
    fn reopen(&mut self) {
        self._stream = None;
        let t = self.time();
        self.sh.broken.store(false, SeqCst);
        let out = open_output(&self.sh);
        self.rate = out.as_ref().map_or(0, |o| o.1);
        self.sh.rate.store(self.rate, SeqCst);
        self._stream = out.map(|o| o.0);
        if let Mode::Play(_, s) = self.mode {
            self.set(Mode::Play(t, s));
        }
    }
    /// Остановка на краях линейки. Вызывается при каждой отрисовке.
    pub fn tick(&mut self) {
        if let Mode::Play(_, s) = self.mode {
            // Карта молчит больше секунды, хотя звук для неё готов: устройства больше нет.
            let stuck = s > 0 && self.rate > 0 && {
                let r = self.sh.ring.lock().unwrap();
                !r.q.is_empty() && r.at.elapsed().as_secs_f32() > 1.0
            };
            if stuck || self.sh.broken.load(SeqCst) {
                self.reopen();
            }
            let dur = self.sh.ctl.lock().unwrap().scene.tl.dur();
            let t = self.time();
            if s > 0 && t >= dur {
                self.set(Mode::Still(dur));
            } else if s < 0 && t <= 0 {
                self.set(Mode::Still(0));
            }
        }
    }

    pub fn set_scene(&mut self, scene: Scene) {
        let same_video = {
            let mut c = self.sh.ctl.lock().unwrap();
            let same = c.scene.tl.video == scene.tl.video && c.scene.tl.fps == scene.tl.fps && Arc::ptr_eq(&c.scene.pool, &scene.pool);
            c.scene = scene;
            self.sh.scene_rev.fetch_add(1, SeqCst);
            same
        };
        // Громкость и эффекты подхватываются на ходу, а новая нарезка требует пересобрать очередь кадров.
        if !same_video {
            match self.mode {
                Mode::Still(t) => self.set(Mode::Still(t)),
                Mode::Play(_, s) => self.set(Mode::Play(self.time(), s)),
            }
        }
    }
    pub fn seek(&mut self, t: T) {
        let t = t.max(0);
        match self.mode {
            Mode::Still(o) if o == t && self.exact => {}
            Mode::Still(_) => self.set(Mode::Still(t)),
            Mode::Play(_, s) => self.set(Mode::Play(t, s)),
        }
    }
    pub fn play(&mut self, speed: i32) {
        if self.rate == 0 || self.sh.broken.load(SeqCst) {
            self.reopen();
        }
        self.set(Mode::Play(self.time(), speed));
    }
    /// Остановиться на границе кадра, который сейчас виден.
    pub fn pause(&mut self) {
        if let Mode::Play(..) = self.mode {
            let fps = self.sh.ctl.lock().unwrap().scene.tl.fps;
            let t = fps.index(self.time() + 1000) * fps.frame();
            self.set(Mode::Still(t.max(0)));
        }
    }
    pub fn speed(&self) -> i32 {
        match self.mode {
            Mode::Still(_) => 0,
            Mode::Play(_, s) => s,
        }
    }
    pub fn time(&self) -> T {
        match self.mode {
            Mode::Still(t) => t,
            Mode::Play(from, s) => {
                let secs = if s > 0 && self.rate > 0 {
                    let r = self.sh.ring.lock().unwrap();
                    if r.played == 0 {
                        0.0
                    } else {
                        // Между обращениями карты время течёт плавно, но не дальше одного её буфера.
                        let base = r.played as f64 / self.rate as f64 - r.latency;
                        (base + r.at.elapsed().as_secs_f64().min(0.03)).max(0.0)
                    }
                } else {
                    self.started.elapsed().as_secs_f64()
                };
                (from + (secs * s as f64 * SEC as f64) as T).max(0)
            }
        }
    }
    /// Кадр для показа сейчас. Вызывается при каждой отрисовке.
    pub fn frame(&mut self) -> (Option<Frame>, bool) {
        let now = self.time();
        let g = self.sh.generation.load(SeqCst);
        let mut q = self.sh.queue.lock().unwrap();
        while let Some((gen_, t, _)) = q.front() {
            let due = match self.mode {
                Mode::Still(_) => true,
                Mode::Play(_, s) if s > 0 => *t <= now,
                Mode::Play(..) => *t >= now,
            };
            if *gen_ != g {
                // Приближение от прошлого положения показываем, только пока нет ничего свежее.
                let (_, t, f) = q.pop_front().unwrap();
                if matches!(self.mode, Mode::Still(_)) && !self.exact && f.is_some() {
                    self.shown = (t, f);
                }
                continue;
            }
            if !due {
                break;
            }
            let (_, t, f) = q.pop_front().unwrap();
            self.shown = (t, f);
            self.exact = true;
        }
        drop(q);
        self.sh.cv.notify_all();
        (self.shown.1.clone(), self.exact)
    }
    /// Пики дорожек и общего выхода с прошлого вызова.
    pub fn peaks(&self) -> Vec<[f32; 2]> {
        std::mem::take(&mut *self.sh.peaks.lock().unwrap())
    }
    pub fn clear_cache(&self) {
        self.cache.clear()
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.sh.quit.store(true, SeqCst);
        self.sh.generation.fetch_add(1, SeqCst);
        self.sh.cv.notify_all();
    }
}

fn video_thread(sh: Arc<Shared>, cache: Arc<FrameCache>) {
    let (scene, mut rev) = {
        let c = sh.ctl.lock().unwrap();
        (c.scene.clone(), sh.scene_rev.load(SeqCst))
    };
    let mut fr = Frames::new(scene, Some(cache));
    let mut done = 0;
    loop {
        let (mode, g) = {
            let mut c = sh.ctl.lock().unwrap();
            while sh.generation.load(SeqCst) == done && !sh.quit.load(SeqCst) {
                c = sh.cv.wait(c).unwrap();
            }
            if sh.quit.load(SeqCst) {
                return;
            }
            let r = sh.scene_rev.load(SeqCst);
            if r != rev {
                fr.scene = c.scene.clone();
                rev = r;
            }
            (c.mode, sh.generation.load(SeqCst))
        };
        let stale = || sh.generation.load(SeqCst) != g;
        match mode {
            Mode::Still(t) => {
                // В самом конце показываем последний кадр, а не пустоту.
                let last = (fr.scene.tl.dur() - fr.scene.tl.fps.frame()).max(0);
                let (f, exact) = fr.at(t.min(last), &stale);
                if exact && !stale() {
                    done = g;
                }
                sh.queue.lock().unwrap().push_back((if exact { g } else { 0 }, t, f));
                (sh.wake)();
            }
            Mode::Play(from, speed) => {
                let step = fr.scene.tl.fps.frame() * speed as i64;
                let grid = fr.scene.tl.fps.frame();
                let mut t = from.div_euclid(grid) * grid;
                let end = fr.scene.tl.dur();
                let begun = Instant::now();
                while !stale() && t >= 0 && t < end {
                    let (f, exact) = fr.at(t, &stale);
                    if !exact {
                        break;
                    }
                    {
                        let mut q = sh.queue.lock().unwrap();
                        if stale() {
                            break;
                        }
                        q.push_back((g, t, f));
                        drop(q);
                        (sh.wake)();
                        q = sh.queue.lock().unwrap();
                        while q.len() >= QUEUE && !stale() {
                            drop(q);
                            let c = sh.ctl.lock().unwrap();
                            drop(sh.cv.wait_timeout(c, Duration::from_millis(8)).unwrap());
                            q = sh.queue.lock().unwrap();
                        }
                    }
                    if speed > 0 {
                        fr.prefetch(t, AHEAD * speed as i64);
                    }
                    t += step;
                    // Не успеваем (тяжёлый файл на 4x): пропускаем кадры, а не отстаём.
                    let real = from + (begun.elapsed().as_secs_f64() * speed as f64 * SEC as f64) as T;
                    let behind = (real - t) / step;
                    if behind > 12 {
                        t += step * behind;
                    }
                }
                done = g;
            }
        }
    }
}

fn audio_thread(sh: Arc<Shared>) {
    let (scene, mut rev) = {
        let c = sh.ctl.lock().unwrap();
        (c.scene.clone(), sh.scene_rev.load(SeqCst))
    };
    let mut mix = Mixer::new(scene, true);
    let mut known = 0;
    let mut speed = 0;
    let mut rate = RATE as u32;
    let mut res = Resampler::new(rate);
    loop {
        if sh.quit.load(SeqCst) {
            return;
        }
        {
            let c = sh.ctl.lock().unwrap();
            let r = sh.scene_rev.load(SeqCst);
            if r != rev {
                mix.set_scene(c.scene.clone());
                rev = r;
            }
            let g = sh.generation.load(SeqCst);
            if g != known {
                known = g;
                speed = 0;
                if let Mode::Play(t, s) = c.mode {
                    rate = sh.rate.load(SeqCst);
                    if s > 0 && rate > 0 {
                        speed = s as usize;
                        mix.seek(t);
                        res = Resampler::new(rate);
                    }
                }
            }
            if speed == 0 || sh.ring.lock().unwrap().q.len() >= rate as usize / 12 {
                drop(sh.cv.wait_timeout(c, Duration::from_millis(if speed == 0 { 50 } else { 5 })).unwrap());
                continue;
            }
        }
        let n = 480;
        let mut buf = vec![0f32; n * speed * 2];
        mix.render(&mut buf);
        // Ускорение: усредняем соседние отсчёты, голос выше, но разборчив.
        let fast: Vec<f32> = if speed == 1 {
            buf
        } else {
            buf.chunks_exact(speed * 2).flat_map(|c| [0, 1].map(|k| c.iter().skip(k).step_by(2).sum::<f32>() / speed as f32)).collect()
        };
        let out = res.run(&fast);
        {
            let mut p = sh.peaks.lock().unwrap();
            let new = mix.take_peaks();
            if p.len() != new.len() {
                *p = new;
            } else {
                p.iter_mut().zip(new).for_each(|(a, b)| *a = [a[0].max(b[0]), a[1].max(b[1])]);
            }
        }
        let mut r = sh.ring.lock().unwrap();
        if r.generation == known {
            r.q.extend(out.chunks_exact(2).map(|s| [s[0], s[1]]));
        }
    }
}

/// Пересчёт 48 кГц в частоту звуковой карты.
struct Resampler {
    ratio: f64,
    pos: f64,
    hist: Vec<f32>,
}
impl Resampler {
    fn new(rate: u32) -> Self {
        Resampler { ratio: RATE as f64 / rate as f64, pos: 0.0, hist: vec![0.0; 6] }
    }
    fn run(&mut self, x: &[f32]) -> Vec<f32> {
        if self.ratio == 1.0 {
            return x.to_vec();
        }
        // Кубическая интерполяция: для просмотра этого достаточно, экспорт её не использует.
        self.hist.extend_from_slice(x);
        let n = self.hist.len() / 2;
        let mut out = vec![];
        while (self.pos as usize) + 3 < n {
            let (i, f) = (self.pos as usize, self.pos.fract() as f32);
            for c in 0..2 {
                let p = |k: usize| self.hist[(i + k) * 2 + c];
                let (a, b, d, e) = (p(0), p(1), p(2), p(3));
                out.push(b + 0.5 * f * (d - a + f * (2.0 * a - 5.0 * b + 4.0 * d - e + f * (3.0 * (b - d) + e - a))));
            }
            self.pos += self.ratio;
        }
        let used = self.pos as usize;
        self.hist.drain(..used * 2);
        self.pos -= used as f64;
        out
    }
}

fn open_output(sh: &Arc<Shared>) -> Option<(cpal::Stream, u32)> {
    let dev = cpal::default_host().default_output_device()?;
    let cfg = dev.default_output_config().ok()?;
    let (rate, ch) = (cfg.sample_rate(), cfg.channels() as usize);
    let (sh, bad) = (sh.clone(), sh.clone());
    let stream = dev
        .build_output_stream::<f32, _, _>(
            cfg.config(),
            move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                let mut r = sh.ring.lock().unwrap();
                let mut n = 0;
                for o in out.chunks_exact_mut(ch) {
                    let s = r.q.pop_front();
                    n += s.is_some() as u64;
                    let s = s.unwrap_or([0.0; 2]);
                    o.fill(0.0);
                    if ch == 1 {
                        o[0] = (s[0] + s[1]) * 0.5;
                    } else {
                        o[..2].copy_from_slice(&s);
                    }
                }
                if n > 0 {
                    let ts = info.timestamp();
                    r.latency = (n as f64 / rate as f64) + ts.playback.duration_since(ts.callback).as_secs_f64();
                    r.played += n;
                    r.at = Instant::now();
                }
            },
            move |e: cpal::Error| {
                // Краткий сбой буфера не повод открывать устройство заново.
                if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::HostUnavailable) {
                    bad.broken.store(true, SeqCst);
                }
            },
            None,
        )
        .ok()?;
    stream.play().ok()?;
    Some((stream, rate))
}

/// Сколько отсчётов сведения в тиках (для внешних расчётов).
pub const fn samples(t: T) -> i64 {
    t / SMP
}
