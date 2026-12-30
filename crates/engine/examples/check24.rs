//! Экспортирует секунду из середины файла и сверяет каждый кадр с исходными, взятыми независимо через ffmpeg.
use engine::{export::*, media::Media, model::*, time::*};
use std::sync::Arc;
fn main() {
    engine::ff::init();
    let p = std::env::args().nth(1).unwrap();
    let t: f64 = std::env::args().nth(2).unwrap().parse().unwrap();
    let m = Arc::new(Media::open(p.as_ref(), 1).unwrap());
    let mut tl = Timeline::default();
    tl.add_media(&m, 0);
    let fps = tl.fps;
    let a = fps.snap(secs(t));
    let out = std::env::temp_dir().join("vc_check24.mp4");
    let v = VideoOut { codec: VCodec::H264, w: tl.w, h: tl.h, fps, rate: Rate::Kbps(60000), gpu: true };
    run(&Scene { tl: Arc::new(tl), pool: Arc::new([(1, m)].into()) }, &Settings { path: out.clone(), range: (a, a + SEC / 2), video: Some(v), audio: None }, &Progress::default()).unwrap();
    let grab = |f: &str, ss: f64, n: usize| {
        let o = std::process::Command::new("third_party/ffmpeg/bin/ffmpeg.exe").args(["-v", "error", "-ss", &format!("{ss:.6}"), "-i", f, "-frames:v", &n.to_string(), "-fps_mode", "passthrough", "-vf", "crop=480:270:600:400,extractplanes=y", "-pix_fmt", "gray", "-f", "rawvideo", "-"]).output().unwrap();
        o.stdout.chunks(480 * 270).map(|c| c.to_vec()).collect::<Vec<_>>()
    };
    let got = grab(out.to_str().unwrap(), 0.0, 30);
    // На 5 кадров раньше: ищем, какой из соседей совпал лучше всего.
    let src = grab(&p, to_secs(a) - 5.0 * to_secs(fps.frame()) - 0.002, 45);
    for (i, g) in got.iter().enumerate().step_by(3) {
        let d: Vec<f64> = src.iter().map(|s| s.iter().zip(g).map(|(x, y)| (*x as f64 - *y as f64).powi(2)).sum::<f64>() / s.len() as f64).collect();
        let best = (0..d.len()).min_by(|a, b| d[*a].total_cmp(&d[*b])).unwrap();
        println!("кадр {i}: лучший исходный {:+} (ошибка {:.2}, соседи {:.2} и {:.2})", best as i64 - 5 - i as i64, d[best], d[best.saturating_sub(1)], d[(best + 1).min(d.len() - 1)]);
    }
    let _ = std::fs::remove_file(out);
}
