//! Замер на тяжёлом файле: `cargo run --release --example bench -- файл`
use engine::{audio::AudioReader, media::Media, time::*, video::*};
use std::{sync::Arc, time::Instant};

fn ram() -> f64 {
    #[repr(C)]
    #[derive(Default)]
    struct C { cb: u32, faults: u32, peak: usize, ws: usize, a: [usize; 6] }
    #[link(name = "kernel32")]
    unsafe extern "system" { fn K32GetProcessMemoryInfo(h: isize, c: *mut C, n: u32) -> i32; }
    let mut c = C::default();
    unsafe { K32GetProcessMemoryInfo(-1, &mut c, size_of::<C>() as u32) };
    c.ws as f64 / 1048576.0
}
fn main() {
    engine::ff::init();
    let p = std::env::args().nth(1).unwrap();
    let t0 = Instant::now();
    let m = Arc::new(Media::open(p.as_ref(), 1).unwrap());
    println!("{p}: {} | открытие {:?}, память {:.0} МБ, общий указатель {}", human(m.dur), t0.elapsed(), ram(), m.file.is_shared());
    let fps = m.video.as_ref().unwrap().fps;
    let cache = FrameCache::new(512 << 20);
    let t0 = Instant::now();
    let mut s = FrameServer::new(&m, 0).unwrap();
    println!("  читатель видео {:?}", t0.elapsed());
    let mut x = 88172645463325252u64;
    let mut ms = vec![];
    for _ in 0..25 {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        let t = fps.snap((x % m.dur as u64) as i64);
        let t0 = Instant::now();
        s.frame_at(t, Some(&cache), &|| false).unwrap();
        ms.push(t0.elapsed().as_secs_f64() * 1e3);
    }
    let first = ms[0];
    ms.sort_by(f64::total_cmp);
    println!("  прыжок: первый {first:.0} мс, медиана {:.0} мс, худший {:.0} мс", ms[12], ms[24]);
    let mut n = fps.index(m.dur) / 2;
    let mut ms = vec![];
    for _ in 0..240 {
        n -= 1;
        let t0 = Instant::now();
        s.frame_at(n * fps.frame(), Some(&cache), &|| false).unwrap();
        ms.push(t0.elapsed().as_secs_f64() * 1e3);
    }
    ms.sort_by(f64::total_cmp);
    println!("  кадр назад: медиана {:.3} мс, 95% {:.1} мс, худший {:.0} мс", ms[120], ms[228], ms[239]);
    let t0 = Instant::now();
    for i in 0..600 { s.frame_at((n + 300 + i) * fps.frame(), None, &|| false).unwrap(); }
    println!("  подряд {:.0} к/с", 600.0 / t0.elapsed().as_secs_f64());
    let mut out = vec![0f32; 9600];
    for a in &m.audio {
        let mut r = AudioReader::new(&m, a.stream).unwrap();
        let t0 = Instant::now();
        r.read(sample_mid(m.dur), &mut out);
        let seek = t0.elapsed();
        let t0 = Instant::now();
        for i in 1..600 { r.read(sample_mid(m.dur) + i * 4800, &mut out); }
        println!("  звук {}: прыжок {seek:?}, скорость {:.0}x", a.stream, 60.0 / t0.elapsed().as_secs_f64());
    }
    println!("  память {:.0} МБ", ram());
}
fn sample_mid(d: T) -> i64 { d / SMP / 2 }
