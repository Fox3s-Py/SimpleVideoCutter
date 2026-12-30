//! Обработка звука дорожки: срез низких, гул сети, шумоподавление, глушение пауз, выравнивание.
//! Все дорожки проходят через одинаковую задержку, даже если эффекты выключены: иначе при
//! включении шумоподавления звук сдвигался бы относительно картинки и соседних дорожек.
use crate::model::Fx;
use nnnoiseless::DenoiseState;
use std::collections::VecDeque;

/// Размер блока шумоподавления: 10 мс.
pub const BLOCK: usize = DenoiseState::FRAME_SIZE;
/// На сколько отсчётов цепочка дорожки задерживает звук.
pub const CHAIN_DELAY: usize = BLOCK;
const RATE: f32 = 48_000.0;

/// Фильтр второго порядка (формулы RBJ Audio EQ Cookbook).
#[derive(Clone, Copy)]
struct Biquad {
    c: [f64; 5],
    z: [[f64; 2]; 2],
}
impl Biquad {
    fn new(b: [f64; 3], a: [f64; 3]) -> Self {
        Biquad { c: [b[0] / a[0], b[1] / a[0], b[2] / a[0], a[1] / a[0], a[2] / a[0]], z: [[0.0; 2]; 2] }
    }
    fn highpass(f: f64, q: f64) -> Self {
        let w = std::f64::consts::TAU * f / RATE as f64;
        let (c, al) = (w.cos(), w.sin() / (2.0 * q));
        Self::new([(1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0], [1.0 + al, -2.0 * c, 1.0 - al])
    }
    fn notch(f: f64, q: f64) -> Self {
        let w = std::f64::consts::TAU * f / RATE as f64;
        let (c, al) = (w.cos(), w.sin() / (2.0 * q));
        Self::new([1.0, -2.0 * c, 1.0], [1.0 + al, -2.0 * c, 1.0 - al])
    }
    fn run(&mut self, buf: &mut [f32]) {
        for s in buf.as_chunks_mut::<2>().0 {
            for (x, z) in s.iter_mut().zip(&mut self.z) {
                let i = *x as f64;
                let y = self.c[0] * i + z[0];
                z[0] = self.c[1] * i - self.c[3] * y + z[1];
                z[1] = self.c[2] * i - self.c[4] * y;
                *x = y as f32;
            }
        }
    }
}

/// Цепочка эффектов одной дорожки. Работает блоками по `BLOCK` стереоотсчётов.
pub struct Chain {
    low: [Biquad; 2],
    hum: [Biquad; 5],
    nn: [Box<DenoiseState<'static>>; 2],
    dry: Vec<f32>,
    warm: bool,
    amount: f32,
    gate: f32,
    hold: u32,
    env: f32,
    level: f32,
    quiet: u32,
}
impl Default for Chain {
    fn default() -> Self {
        Chain {
            low: [Biquad::highpass(90.0, 0.541), Biquad::highpass(90.0, 1.307)],
            hum: [50.0, 100.0, 150.0, 200.0, 250.0].map(|f| Biquad::notch(f, 12.0)),
            nn: [DenoiseState::new(), DenoiseState::new()],
            dry: vec![0.0; BLOCK * 2],
            warm: false,
            amount: 0.0,
            gate: 1.0,
            hold: 0,
            env: 0.0,
            level: 0.0,
            quiet: 0,
        }
    }
}
impl Chain {
    /// Обрабатывает блок на месте. На выходе - предыдущий блок (задержка `CHAIN_DELAY`).
    pub fn run(&mut self, fx: &Fx, buf: &mut [f32]) {
        debug_assert_eq!(buf.len(), BLOCK * 2);
        // Давно тишина: не тратим процессор.
        if buf.iter().all(|s| *s == 0.0) {
            self.quiet += 1;
            if self.quiet > 100 {
                return;
            }
        } else {
            self.quiet = 0;
        }
        if fx.lowcut {
            self.low.iter_mut().for_each(|f| f.run(buf));
        }
        if fx.hum {
            self.hum.iter_mut().for_each(|f| f.run(buf));
        }
        let old = std::mem::replace(&mut self.dry, buf.to_vec());
        let mut want = if fx.denoise { fx.denoise_amount.clamp(0.0, 1.0) } else { 0.0 };
        let mut voice = 1.0;
        if want > 0.0 || self.amount > 0.0 || fx.gate {
            if !self.warm {
                // Первый блок сеть только разгоняется, её выход ещё не годится.
                self.nn = [DenoiseState::new(), DenoiseState::new()];
                self.warm = true;
                want = 0.0;
            }
            let (mut inp, mut wet) = ([[0f32; BLOCK]; 2], [[0f32; BLOCK]; 2]);
            for (i, s) in buf.as_chunks::<2>().0.iter().enumerate() {
                inp[0][i] = s[0] * 32768.0;
                inp[1][i] = s[1] * 32768.0;
            }
            voice = self.nn[0].process_frame(&mut wet[0], &inp[0]);
            // Микрофон почти всегда моно: второй канал тогда просто копия.
            if inp[0] == inp[1] {
                wet[1] = wet[0];
            } else {
                voice = voice.max(self.nn[1].process_frame(&mut wet[1], &inp[1]));
            }
            for i in 0..BLOCK {
                let k = self.amount + (want - self.amount) * i as f32 / BLOCK as f32;
                for c in 0..2 {
                    buf[i * 2 + c] = old[i * 2 + c] * (1.0 - k) + wet[c][i] / 32768.0 * k;
                }
            }
        } else {
            self.warm = false;
            buf.copy_from_slice(&old);
        }
        self.amount = want;
        self.run_gate(fx.gate, voice, buf);
        self.run_level(fx, buf);
    }

    /// Сеть сама оценивает, есть ли в блоке голос, причём на 10 мс раньше: начало слова не съедается.
    fn run_gate(&mut self, on: bool, voice: f32, buf: &mut [f32]) {
        if voice > 0.5 {
            self.hold = 30;
        } else {
            self.hold = self.hold.saturating_sub(1);
        }
        let to = if !on || self.hold > 0 { 1.0 } else { (self.gate - 0.12).max(0.02) };
        if self.gate != 1.0 || to != 1.0 {
            for (i, s) in buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let k = self.gate + (to - self.gate) * i as f32 / BLOCK as f32;
                s[0] *= k;
                s[1] *= k;
            }
        }
        self.gate = to;
    }

    /// Компрессор: тихое поднимаем, громкое прижимаем.
    fn run_level(&mut self, fx: &Fx, buf: &mut [f32]) {
        if !fx.level && self.level == 0.0 {
            return;
        }
        let to = if fx.level { fx.level_amount.clamp(0.0, 1.0) } else { 0.0 };
        let (up, down) = (1.0 - (-1.0 / (0.004 * RATE)).exp(), 1.0 - (-1.0 / (0.15 * RATE)).exp());
        for (i, s) in buf.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let k = self.level + (to - self.level) * i as f32 / BLOCK as f32;
            let p = s[0].abs().max(s[1].abs());
            self.env += (p - self.env) * if p > self.env { up } else { down };
            let over = (20.0 * self.env.max(1e-6).log10() + 26.0).max(0.0);
            let db = k * 11.0 - over * k * 0.75;
            let g = 10f32.powf(db / 20.0);
            s[0] *= g;
            s[1] *= g;
        }
        self.level = to;
    }
}

/// Ограничитель на выходе: пики не хрипят, даже если дорожки выкручены вверх.
pub struct Limiter {
    q: VecDeque<[f32; 2]>,
    /// Минимум усиления в скользящем окне.
    win: VecDeque<(u64, f32)>,
    avg: VecDeque<f32>,
    sum: f64,
    g: f32,
    n: u64,
}
pub const LOOK: usize = 240;
const CEIL: f32 = 0.977;
impl Default for Limiter {
    fn default() -> Self {
        Limiter { q: VecDeque::from(vec![[0.0; 2]; LOOK - 1]), win: VecDeque::new(), avg: VecDeque::from(vec![1.0; LOOK]), sum: LOOK as f64, g: 1.0, n: 0 }
    }
}
impl Limiter {
    /// Задержка `LOOK - 1` отсчётов.
    pub fn run(&mut self, buf: &mut [f32]) {
        for s in buf.as_chunks_mut::<2>().0 {
            let peak = s[0].abs().max(s[1].abs());
            let t = if peak > CEIL { CEIL / peak } else { 1.0 };
            while self.win.back().is_some_and(|w| w.1 >= t) {
                self.win.pop_back();
            }
            self.win.push_back((self.n, t));
            if self.win[0].0 + LOOK as u64 <= self.n {
                self.win.pop_front();
            }
            self.n += 1;
            // Отпускаем плавно (около 80 мс), зажимаем заранее.
            self.g = self.win[0].1.min(self.g + (1.0 - self.g) * 0.00026);
            self.avg.push_back(self.g);
            self.sum += self.g as f64 - self.avg.pop_front().unwrap() as f64;
            let k = (self.sum / LOOK as f64) as f32;
            self.q.push_back([s[0], s[1]]);
            let d = self.q.pop_front().unwrap();
            s[0] = (d[0] * k).clamp(-1.0, 1.0);
            s[1] = (d[1] * k).clamp(-1.0, 1.0);
        }
    }
}
