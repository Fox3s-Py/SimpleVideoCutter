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
    /// Сколько отсчётов не хватило звуковой карте после начала звука: каждый такой провал - щелчок.
    missed: u64,
}
struct Shared {
    ctl: Mutex<Ctl>,
    cv: Condvar,
    /// Меняется при каждом переходе, запуске и остановке: по нему потоки бросают устаревшую работу.
    generation: AtomicU64,
    scene_rev: AtomicU64,
    /// Для какого запуска первые кадры уже готовы: звук ждёт их, чтобы начать вместе.
    ready: AtomicU64,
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

/// Запас готовых кадров: около 0,7 с для Full HD, меньше для 4K, чтобы не занимать лишнюю память.
fn queue_len(tl: &crate::model::Timeline) -> usize {
    if tl.w as i64 * tl.h as i64 > 2560 * 1440 { 20 } else { 40 }
}

/// Сколько секунд звука уже прозвучало. По этим же часам идёт картинка.
fn heard(r: &Ring, rate: u32) -> f64 {
    if r.played == 0 {
        return 0.0;
    }
    // Между обращениями карты время течёт плавно, но не дальше одного её буфера.
    (r.played as f64 / rate as f64 - r.latency + r.at.elapsed().as_secs_f64().min(0.03)).max(0.0)
}

impl Player {
    pub fn new(scene: Scene, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let sh = Arc::new(Shared {
            ctl: Mutex::new(Ctl { scene: scene.clone(), mode: Mode::Still(0) }),
            cv: Condvar::new(),
            generation: AtomicU64::new(1),
            scene_rev: AtomicU64::new(1),
            ready: AtomicU64::new(0),
            queue: Mutex::default(),
            ring: Mutex::new(Ring { q: VecDeque::new(), played: 0, at: Instant::now(), latency: 0.0, generation: 0, missed: 0 }),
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
        crate::wave::PLAYING.store(matches!(mode, Mode::Play(..)), Relaxed);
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
                    heard(&self.sh.ring.lock().unwrap(), self.rate)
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
    /// Длительность провалов звука с начала работы, в секундах.
    pub fn missed(&self) -> f64 {
        self.sh.ring.lock().unwrap().missed as f64 / self.rate.max(1) as f64
    }
    /// Время кадра, который сейчас на экране.
    pub fn shown_at(&self) -> T {
        self.shown.0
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
                let (room, mut made) = (queue_len(&fr.scene.tl), 0);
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
                        made += 1;
                        if made == 6 {
                            sh.ready.store(g, SeqCst);
                            sh.cv.notify_all();
                        }
                        q = sh.queue.lock().unwrap();
                        while q.len() >= room && !stale() {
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
                    // Сверяемся с теми же часами, что и показ. По обычным часам нельзя: после заминки звука они
                    // убегают вперёд, кадры готовятся слишком далёкие, и картинка замирает до самой паузы.
                    let rate = sh.rate.load(SeqCst);
                    let gone = if speed > 0 && rate > 0 {
                        let r = sh.ring.lock().unwrap();
                        if r.generation != g {
                            break;
                        }
                        heard(&r, rate)
                    } else {
                        begun.elapsed().as_secs_f64()
                    };
                    let real = from + (gone * speed as f64 * SEC as f64) as T;
                    let behind = (real - t) / step;
                    if behind > 12 {
                        t += step * behind;
                    }
                }
                sh.ready.store(g, SeqCst);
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
    let mut held: Vec<[f32; 2]> = vec![];
    let mut since = Instant::now();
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
                held.clear();
                since = Instant::now();
                if let Mode::Play(t, s) = c.mode {
                    rate = sh.rate.load(SeqCst);
                    if s > 0 && rate > 0 {
                        speed = s as usize;
                        mix.seek(t);
                        res = Resampler::new(rate);
                    }
                }
            }
            // Начинаем вместе с картинкой, но если она не поспевает, больше секунды не ждём.
            let go = sh.ready.load(SeqCst) == known || since.elapsed().as_secs_f32() > 1.0;
            if go && !held.is_empty() {
                let mut r = sh.ring.lock().unwrap();
                if r.generation == known {
                    r.q.extend(held.drain(..));
                }
            }
            if speed == 0 || sh.ring.lock().unwrap().q.len() + held.len() >= rate as usize / 10 {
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
        // Складываем в запас, а карте отдаём в начале следующего круга.
        held.extend(out.chunks_exact(2).map(|s| [s[0], s[1]]));
    }
}

/// Пересчёт 48 кГц в частоту звуковой карты.
struct Resampler {
    /// Пусто, если карта и так работает на 48 кГц.
    swr: *mut ff_sys::SwrContext,
}
impl Resampler {
    fn new(rate: u32) -> Self {
        let mut swr = std::ptr::null_mut();
        if rate as i64 != RATE {
            unsafe {
                let mut st: ff_sys::AVChannelLayout = std::mem::zeroed();
                ff_sys::av_channel_layout_default(&mut st, 2);
                let f = ff_sys::AV_SAMPLE_FMT_FLT;
                ff_sys::swr_alloc_set_opts2(&mut swr, &st, f, rate as i32, &st, f, RATE as i32, 0, std::ptr::null_mut());
                if ff_sys::swr_init(swr) < 0 {
                    ff_sys::swr_free(&mut swr);
                }
            }
        }
        Resampler { swr }
    }
    fn run(&mut self, x: &[f32]) -> Vec<f32> {
        if self.swr.is_null() {
            return x.to_vec();
        }
        unsafe {
            let n = x.len() as i32 / 2;
            let max = ff_sys::swr_get_out_samples(self.swr, n).max(0);
            let mut out = vec![0f32; max as usize * 2];
            let mut op = out.as_mut_ptr() as *mut u8;
            let ip = [x.as_ptr() as *const u8];
            let got = ff_sys::swr_convert(self.swr, &mut op, max, ip.as_ptr() as *mut *const u8, n).max(0);
            out.truncate(got as usize * 2);
            out
        }
    }
}
impl Drop for Resampler {
    fn drop(&mut self) {
        unsafe { ff_sys::swr_free(&mut self.swr) }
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
                let (mut n, mut lost) = (0, 0);
                for o in out.chunks_exact_mut(ch) {
                    let s = r.q.pop_front();
                    n += s.is_some() as u64;
                    lost += s.is_none() as u64;
                    let s = s.unwrap_or([0.0; 2]);
                    o.fill(0.0);
                    if ch == 1 {
                        o[0] = (s[0] + s[1]) * 0.5;
                    } else {
                        o[..2].copy_from_slice(&s);
                    }
                }
                if r.played > 0 {
                    r.missed += lost;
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

#[cfg(test)]
mod tests {
    use super::*;
    /// Файл занят чужим чтением, как на медленном диске во время загрузки волны. Звук не должен
    /// провалиться, а картинка - отстать, ни во время помехи, ни после неё.
    #[test]
    fn busy_file_does_not_break_playback() {
        use crate::{media::Media, model::*};
        crate::ff::init();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/testmedia");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("busy.mp4");
        let ok = std::process::Command::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../third_party/ffmpeg/bin/ffmpeg.exe"))
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=60", "-f", "lavfi", "-i", "sine=f=440:r=48000", "-t", "15", "-c:v", "libx264", "-c:a", "aac"])
            .arg(&p).status().unwrap().success();
        assert!(ok);
        let m = Arc::new(Media::open(&p, 1).unwrap());
        assert!(m.file.is_shared());
        let mut tl = Timeline::default();
        tl.add_media(&m, 0);
        tl.master = MIN_DB;
        let mut pl = Player::new(Scene { tl: Arc::new(tl), pool: Arc::new([(1, m.clone())].into()) }, || {});
        if !pl.has_sound() {
            return;
        }
        std::thread::sleep(Duration::from_millis(300));
        let begun = Instant::now();
        let f = m.file.clone();
        let busy = std::thread::spawn(move || {
            while begun.elapsed().as_secs_f32() < 4.0 {
                f.stall(Duration::from_millis(300));
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        pl.play(1);
        let mut late = 0f64;
        while begun.elapsed().as_secs_f32() < 7.0 {
            pl.frame();
            if begun.elapsed().as_secs_f32() > 2.0 {
                late = late.max(crate::time::to_secs(pl.time() - pl.shown_at()));
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        busy.join().unwrap();
        assert!(pl.missed() < 0.005, "звук провалился на {:.3} с", pl.missed());
        assert!(late < 0.06, "картинка отстала на {late:.3} с");
        assert!(crate::time::to_secs(pl.time()) > 4.5);
    }
    /// Пересчёт частоты не должен добавлять призвуков: меряем всё, что не исходный тон.
    #[test]
    fn resampler_is_clean() {
        for rate in [44_100u32, 96_000, 192_000] {
            for hz in [440.0f64, 3000.0, 9000.0, 15000.0] {
                let mut r = Resampler::new(rate);
                let mut out: Vec<f64> = vec![];
                for b in 0..100 {
                    let x: Vec<f32> = (0..480).flat_map(|i| [(0.5 * (std::f64::consts::TAU * hz * (b * 480 + i) as f64 / 48000.0).sin()) as f32; 2]).collect();
                    out.extend(r.run(&x).iter().step_by(2).map(|v| *v as f64));
                }
                let v = &out[2000..out.len() - 2000];
                // Вычитаем лучший синус нужной частоты, остаток - искажения.
                let (mut a, mut b, n) = (0.0, 0.0, v.len() as f64);
                let w = std::f64::consts::TAU * hz / rate as f64;
                for (i, x) in v.iter().enumerate() {
                    a += x * (w * i as f64).sin() * 2.0 / n;
                    b += x * (w * i as f64).cos() * 2.0 / n;
                }
                let rest = (v.iter().enumerate().map(|(i, x)| (x - a * (w * i as f64).sin() - b * (w * i as f64).cos()).powi(2)).sum::<f64>() / n).sqrt();
                let db = 20.0 * (rest / (0.5 / 2f64.sqrt())).log10();
                eprintln!("{rate} Гц, тон {hz}: искажения {db:.0} дБ");
                assert!(db < -60.0, "{rate} Гц, тон {hz}: искажения {db:.0} дБ");
            }
        }
    }
}
