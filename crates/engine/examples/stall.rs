//! Плавность воспроизведения, когда файл время от времени занят фоновым чтением.
use engine::{media::Media, model::*, player::Player, time::*};
use std::{sync::Arc, time::{Duration, Instant}};
fn main() {
    engine::ff::init();
    let p = std::env::args().nth(1).unwrap();
    for (busy, free) in [(0u64, 100u64), (60, 60), (150, 50), (300, 100)] {
        let m = Arc::new(Media::open(p.as_ref(), 1).unwrap());
        let mut tl = Timeline::default();
        tl.add_media(&m, 0);
        tl.master = MIN_DB;
        let mut pl = Player::new(Scene { tl: Arc::new(tl), pool: Arc::new([(1, m.clone())].into()) }, || {});
        std::thread::sleep(Duration::from_millis(400));
        let t0 = Instant::now();
        let (f, stop) = (m.file.clone(), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let s = stop.clone();
        // Помеха длится 5 секунд, потом «волна загрузилась», и всё должно прийти в норму.
        let h = std::thread::spawn(move || while busy > 0 && t0.elapsed().as_secs() < 5 && !s.load(std::sync::atomic::Ordering::Relaxed) { f.stall(Duration::from_millis(busy)); std::thread::sleep(Duration::from_millis(free)); });
        pl.play(1);
        let mut line = vec![];
        for sec in 0..9 {
            let (mut last, mut at, mut worst, mut seen, mut lag) = (pl.shown_at(), Instant::now(), 0f64, 0, 0f64);
            let a = pl.missed();
            while t0.elapsed().as_secs() < sec + 1 {
                pl.frame();
                if pl.shown_at() != last { last = pl.shown_at(); at = Instant::now(); seen += 1; }
                worst = worst.max(at.elapsed().as_secs_f64());
                lag = lag.max(to_secs(pl.time() - pl.shown_at()));
                std::thread::sleep(Duration::from_millis(4));
            }
            line.push(format!("{sec}: кадров {seen}, замер {:.0} мс, отставание {:.0} мс, провал звука {:.0} мс", worst * 1e3, lag * 1e3, (pl.missed() - a) * 1e3));
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = h.join();
        println!("== занят {busy} мс из {}\n  {}", busy + free, line.join("\n  "));
    }
}
