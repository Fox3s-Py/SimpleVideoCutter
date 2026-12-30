mod common;
use common::*;
use engine::mixer::Mixer;
use engine::model::*;
use engine::time::*;
use std::path::PathBuf;
use std::sync::Arc;

fn scene(files: &[PathBuf]) -> Scene {
    engine::ff::init();
    let mut tl = Timeline::default();
    let mut pool = Pool::new();
    for (i, f) in files.iter().enumerate() {
        let m = Arc::new(engine::media::Media::open(f, i as u32 + 1).unwrap());
        tl.add_media(&m, 0);
        pool.insert(m.id, m);
    }
    Scene { tl: Arc::new(tl), pool: Arc::new(pool) }
}
fn mix(s: &Scene, from: T, n: usize) -> Vec<f32> {
    let mut m = Mixer::new(s.clone(), false);
    m.seek(from);
    let mut out = vec![0f32; n * 2];
    // Куски разного размера: результат не должен от этого зависеть.
    let mut at = 0;
    for k in [100usize, 4096, 777, 960].iter().cycle() {
        let e = (at + k * 2).min(n * 2);
        m.render(&mut out[at..e]);
        at = e;
        if at == n * 2 {
            break;
        }
    }
    out
}
fn with(s: &Scene, f: impl FnOnce(&mut Timeline)) -> Scene {
    let mut t = (*s.tl).clone();
    f(&mut t);
    Scene { tl: Arc::new(t), pool: s.pool.clone() }
}
fn wav(p: &PathBuf) -> Vec<f32> {
    ffmpeg(&["-i", p.to_str().unwrap(), "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]).chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}
fn rms(v: impl Iterator<Item = f32>) -> f64 {
    let (mut s, mut n) = (0f64, 0);
    for x in v {
        s += (x as f64).powi(2);
        n += 1;
    }
    (s / n as f64).sqrt()
}
fn db(a: f64, b: f64) -> f64 {
    20.0 * (a / b).log10()
}
fn sweep() -> PathBuf {
    make("sweep.wav", &["-f", "lavfi", "-i", "aevalsrc='0.4*sin(2*PI*(100+40*t)*t)':s=48000:d=10", "-c:a", "pcm_s16le"])
}

#[test]
fn passes_through_untouched_and_unshifted() {
    let s = scene(&[sweep()]);
    let want = wav(&sweep());
    for from in [0, 12_345, 200_000] {
        let out = mix(&s, from * SMP, 60_000);
        for i in 200..60_000 {
            assert!((out[i * 2] - want[from as usize + i]).abs() < 1e-4, "с {from}, отсчёт {i}");
            assert_eq!(out[i * 2], out[i * 2 + 1]);
        }
    }
}
#[test]
fn cuts_without_moving_are_inaudible() {
    let s = scene(&[sweep()]);
    let cut = with(&s, |t| {
        for i in 1..50 {
            t.split(i * 7 * t.fps.frame(), None);
        }
    });
    assert_eq!(cut.tl.tracks[0].clips.len(), 50);
    let (a, b) = (mix(&s, 0, 300_000), mix(&cut, 0, 300_000));
    assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6));
}
#[test]
fn volume_mute_solo_balance() {
    let two = make("tone2.wav", &["-f", "lavfi", "-i", "sine=f=1000:r=48000:d=10", "-c:a", "pcm_s16le"]);
    let s = scene(&[sweep(), two]);
    assert_eq!(s.tl.tracks[1].clips.len(), 1, "второй файл лёг на вторую дорожку");
    let level = |s: &Scene, c: usize| rms(mix(s, SEC, 48_000).chunks(2).map(|x| x[c]));
    let only = |g: f32| with(&s, |t| { t.tracks[1].mute = true; t.tracks[0].gain = g });
    assert!((db(level(&only(-6.0), 0), level(&only(0.0), 0)) + 6.0).abs() < 0.05);
    assert_eq!(level(&only(-60.0), 0), 0.0);
    let solo = with(&s, |t| t.tracks[0].solo = true);
    assert!((db(level(&solo, 0), level(&only(0.0), 0))).abs() < 0.01);
    let left = with(&s, |t| { t.tracks[0].pan = -1.0; t.tracks[1].mute = true });
    assert_eq!(level(&left, 1), 0.0);
    assert!(db(level(&left, 0), level(&only(0.0), 0)).abs() < 0.01);
}
#[test]
fn limiter_holds_the_ceiling() {
    let s = with(&scene(&[sweep()]), |t| t.tracks[0].gain = 15.0);
    let out = mix(&s, 0, 200_000);
    let peak = out.iter().fold(0f32, |a, b| a.max(b.abs()));
    assert!(peak <= 0.978 && peak > 0.9, "{peak}");
}

/// Речь с шумом: шум в паузах должен упасть, речь - остаться и не сдвинуться.
#[test]
fn denoise_keeps_speech_and_kills_noise() {
    let clean_p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/voice.wav");
    let c = clean_p.to_str().unwrap().to_owned();
    let noisy_p = make("noisy.wav", &["-i", &c, "-f", "lavfi", "-i", "anoisesrc=c=pink:a=0.06:r=48000:seed=3", "-filter_complex", "[0]volume=0.8[a];[a][1]amix=inputs=2:duration=first:normalize=0", "-c:a", "pcm_s16le"]);
    let clean: Vec<f32> = wav(&clean_p).iter().map(|x| x * 0.8).collect();
    let s = scene(&[noisy_p]);
    let n = clean.len();
    // Паузы ищем по чистой записи.
    let quiet: Vec<bool> = (0..n / 480).map(|b| (b.saturating_sub(30)..(b + 10).min(n / 480)).all(|k| rms(clean[k * 480..(k + 1) * 480].iter().copied()) < 1e-4)).collect();
    let pick = |v: &[f32], q: bool| rms((0..n).filter(|i| quiet.get(i / 480) == Some(&q) && *i > 48_000).map(|i| v[i * 2]));
    let off = mix(&s, 0, n);
    let fx = |f: Fx| mix(&with(&s, |t| t.tracks[0].fx = f), 0, n);
    let full = fx(Fx { denoise: true, denoise_amount: 1.0, ..Fx::default() });
    let gated = fx(Fx { denoise: true, gate: true, ..Fx::default() });
    let half = fx(Fx { denoise: true, denoise_amount: 0.5, ..Fx::default() });
    let cut = |v: &[f32]| db(pick(v, true), pick(&off, true));
    eprintln!("шум в паузах: 100% {:.1} дБ, 50% {:.1} дБ, с глушением пауз {:.1} дБ; речь {:.1} дБ", cut(&full), cut(&half), cut(&gated), db(pick(&full, false), pick(&off, false)));
    assert!(cut(&full) < -15.0 && cut(&gated) < -30.0);
    assert!((cut(&half) + 6.0).abs() < 1.5);
    assert!(db(pick(&full, false), pick(&off, false)).abs() < 3.0);
    // Сдвиг: где корреляция с чистой речью максимальна.
    let corr = |lag: i64| (48_000..n as i64 - 48_000).step_by(3).map(|i| full[i as usize * 2] as f64 * clean[(i + lag) as usize] as f64).sum::<f64>();
    let best = (-600..=600).max_by(|a, b| corr(*a).total_cmp(&corr(*b))).unwrap();
    assert!(best.abs() <= 2, "сдвиг {best} отсчётов");
}
#[test]
fn hum_and_lowcut_and_leveling() {
    let hum = make("hum.wav", &["-f", "lavfi", "-i", "aevalsrc='0.1*sin(2*PI*50*t)+0.05*sin(2*PI*150*t)':s=48000:d=10", "-c:a", "pcm_s16le"]);
    let s = scene(&[hum]);
    let lvl = |f: Fx| rms(mix(&with(&s, |t| t.tracks[0].fx = f), 3 * SEC, 96_000).into_iter().skip(48_000));
    let base = lvl(Fx::default());
    assert!(db(lvl(Fx { hum: true, ..Fx::default() }), base) < -30.0);
    let quiet = make("quiet.wav", &["-f", "lavfi", "-i", "aevalsrc='if(lt(mod(t,2),1),0.02,0.4)*sin(2*PI*500*t)':s=48000:d=10", "-c:a", "pcm_s16le"]);
    let s = scene(&[quiet]);
    let range = |f: Fx| {
        let v = mix(&with(&s, |t| t.tracks[0].fx = f), 0, 480_000);
        let r = |a: usize| rms(v[a * 2..(a + 9600) * 2].iter().copied());
        db(r(48_000 * 5 + 30_000), r(48_000 * 4 + 30_000))
    };
    let (a, b) = (range(Fx::default()), range(Fx { level: true, level_amount: 1.0, ..Fx::default() }));
    assert!(a > 25.0 && b < a - 9.0, "разница громкости была {a:.1}, стала {b:.1} дБ");
}
