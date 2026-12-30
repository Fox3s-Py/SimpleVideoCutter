mod common;
use common::*;
use engine::export::*;
use engine::mixer::Mixer;
use engine::model::*;
use engine::time::*;
use engine::video::FrameServer;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const F: T = SEC / 60;

/// Запись 12 с, из которой вырезаны куски: остались кадры 100-199, пустота 20 кадров, 400-459, 30-59.
fn edited() -> (Scene, Vec<Option<i64>>) {
    let p = make("src_flac.mkv", &["-f", "lavfi", "-i", &bars("60"), "-f", "lavfi", "-i", "aevalsrc='0.4*sin(2*PI*(100+40*t)*t)':s=48000", "-t", "12", "-c:v", "libx264", "-bf", "3", "-g", "250", "-c:a", "flac"]);
    let m = open(&p);
    let mut tl = Timeline::default();
    let all = tl.add_media(&m, 0);
    let src = tl.copy(&all);
    tl.delete(&all, false);
    let piece = |a: i64, n: i64| src.iter().map(|(l, c)| (*l, Clip { src: a * F, dur: n * F, ..c.clone() })).collect::<Vec<_>>();
    tl.paste(&piece(100, 100), 0);
    tl.paste(&piece(400, 60), 120 * F);
    tl.paste(&piece(30, 30), 180 * F);
    let want = (100..200).map(Some).chain([None; 20]).chain((400..460).map(Some)).chain((30..60).map(Some)).collect();
    (Scene { tl: Arc::new(tl), pool: Arc::new([(1, m)].into()) }, want)
}
fn out(name: &str) -> PathBuf {
    let p = dir().join(format!("out_{name}"));
    let _ = std::fs::remove_file(&p);
    p
}
fn video(codec: VCodec, gpu: bool, rate: Rate) -> VideoOut {
    VideoOut { codec, w: 320, h: 64, fps: Fps::new(60, 1), rate, gpu }
}
fn aac() -> Option<AudioOut> {
    Some(AudioOut { codec: ACodec::Aac, kbps: 192, track: None })
}
fn check_frames(p: &PathBuf, want: &[Option<i64>], fps: Fps) {
    let m = open(p);
    let mut s = FrameServer::new(&m, 2).unwrap();
    let count = String::from_utf8(std::process::Command::new(root().join("third_party/ffmpeg/bin/ffprobe.exe")).args(["-v", "error", "-select_streams", "v", "-count_packets", "-show_entries", "stream=nb_read_packets", "-of", "csv=p=0"]).arg(p).output().unwrap().stdout).unwrap();
    assert_eq!(count.trim().trim_end_matches(',').parse::<usize>().unwrap(), want.len());
    for (i, w) in want.iter().enumerate() {
        let f = s.frame_at(i as i64 * fps.frame(), None, &|| false).unwrap().0.unwrap();
        assert_eq!(number(&f), w.unwrap_or(0), "{p:?}, кадр {i}");
    }
}

#[test]
fn frames_match_the_edit() {
    let (s, want) = edited();
    std::thread::scope(|sc| {
        for (name, codec, gpu, rate) in [
            ("gpu.mp4", VCodec::H264, true, Rate::Kbps(4000)),
            ("cpu.mp4", VCodec::H264, false, Rate::Kbps(4000)),
            ("hevc.mp4", VCodec::H265, true, Rate::Kbps(4000)),
            ("av1.mkv", VCodec::Av1, false, Rate::Kbps(4000)),
        ] {
            let (s, want) = (&s, &want);
            sc.spawn(move || {
                let p = out(name);
                let r = run(s, &Settings { path: p.clone(), range: (0, s.tl.dur()), video: Some(video(codec, gpu, rate)), audio: aac() }, &Progress::default()).unwrap();
                eprintln!("{name}: {} {} байт", r.encoder, r.bytes);
                check_frames(&p, want, Fps::new(60, 1));
            });
        }
    });
}
#[test]
fn range_and_half_rate() {
    let (s, want) = edited();
    let p = out("r30.mp4");
    let v = VideoOut { fps: Fps::new(30, 1), ..video(VCodec::H264, false, Rate::Kbps(4000)) };
    run(&s, &Settings { path: p.clone(), range: (50 * F, 150 * F), video: Some(v), audio: aac() }, &Progress::default()).unwrap();
    let want: Vec<_> = want[50..150].iter().step_by(2).copied().collect();
    check_frames(&p, &want, Fps::new(30, 1));
}
/// Звук в готовом файле совпадает со сведением отсчёт в отсчёт, а у AAC не сдвинут.
#[test]
fn audio_matches_the_mix() {
    let (s, _) = edited();
    let n = (s.tl.dur() / SMP) as usize;
    let mut want = vec![0f32; n * 2];
    Mixer::new(s.clone(), false).render(&mut want);
    for (name, codec) in [("a.wav", ACodec::Wav), ("a.flac", ACodec::Flac), ("a.mp3", ACodec::Mp3), ("a.m4a", ACodec::Aac), ("a.opus", ACodec::Opus)] {
        let p = out(name);
        run(&s, &Settings { path: p.clone(), range: (0, s.tl.dur()), video: None, audio: Some(AudioOut { codec, kbps: 256, track: None }) }, &Progress::default()).unwrap();
        let got: Vec<f32> = ffmpeg(&["-i", p.to_str().unwrap(), "-ar", "48000", "-ac", "2", "-f", "f32le", "-"]).chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
        if matches!(codec, ACodec::Wav | ACodec::Flac) {
            assert_eq!(got.len(), want.len(), "{name}");
            assert!(got.iter().zip(&want).all(|(a, b)| (a - b).abs() < 1e-4), "{name}");
        }
        let corr = |lag: i64| (10_000..70_000i64).map(|i| got[((i + lag) * 2) as usize] as f64 * want[(i * 2) as usize] as f64).sum::<f64>();
        let best = (-1500..1500).max_by(|a, b| corr(*a).total_cmp(&corr(*b))).unwrap();
        assert!(best.abs() <= 1, "{name}: сдвиг {best}");
    }
}
#[test]
fn fits_into_requested_size() {
    let v = make("noise.mp4", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=60,noise=alls=40:allf=t", "-f", "lavfi", "-i", "anoisesrc=c=pink:a=0.2:r=48000", "-t", "10", "-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"]);
    let m = open(&v);
    let mut tl = Timeline::default();
    tl.add_media(&m, 0);
    let s = Scene { tl: Arc::new(tl), pool: Arc::new([(1, m)].into()) };
    std::thread::scope(|sc| {
        for gpu in [true, false] {
            let s = &s;
            sc.spawn(move || {
                let limit = 2 << 20;
                let (w, h, fps, _) = fit(s.tl.dur(), limit, (1280, 720), s.tl.fps, 96).unwrap();
                let p = out(&format!("fit{gpu}.mp4"));
                let r = run(s, &Settings { path: p, range: (0, s.tl.dur()), video: Some(VideoOut { codec: VCodec::H264, w, h, fps, rate: Rate::MaxBytes(limit), gpu }), audio: Some(AudioOut { codec: ACodec::Aac, kbps: 96, track: None }) }, &Progress::default()).unwrap();
                eprintln!("{} {w}x{h}@{}: {} из {limit}", r.encoder, fps.hz(), r.bytes);
                assert!(r.bytes <= limit && r.bytes > limit * 6 / 10);
            });
        }
    });
}
#[test]
fn refuses_and_cleans_up() {
    let (s, _) = edited();
    let src = s.pool[&1].path.clone();
    let before = std::fs::metadata(&src).unwrap().len();
    let set = |path: PathBuf| Settings { path, range: (0, s.tl.dur()), video: Some(video(VCodec::H264, false, Rate::Kbps(1000))), audio: aac() };
    assert!(run(&s, &set(src.clone()), &Progress::default()).unwrap_err().to_string().contains("поверх"));
    assert_eq!(std::fs::metadata(&src).unwrap().len(), before);
    let pr = Progress::default();
    pr.cancel.store(true, Ordering::Relaxed);
    let p = out("cancel.mp4");
    assert!(run(&s, &set(p.clone()), &pr).is_err());
    assert!(!p.exists() && !p.with_extension("part.mp4").exists());
    assert!(fit(3600 * SEC, 10 << 20, (1920, 1080), Fps::new(60, 1), 96).is_none());
}
#[test]
fn letterbox_keeps_proportions() {
    assert_eq!(letterbox((1920, 1080), (1920, 1080)), (0, 0, 1920, 1080));
    assert_eq!(letterbox((1080, 1920), (1920, 1080)), (656, 0, 608, 1080));
    assert_eq!(letterbox((2560, 1080), (1920, 1080)), (0, 134, 1920, 810));
    assert_eq!(letterbox((1366, 768), (1920, 1080)), (0, 0, 1920, 1080));
}
