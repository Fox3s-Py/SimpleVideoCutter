mod common;
use common::*;
use engine::audio::AudioReader;
use engine::time::*;
use engine::video::{FrameCache, FrameServer};
use std::path::PathBuf;

/// Случайные прыжки, шаги вперёд и назад: каждый раз должен прийти ровно тот кадр.
fn check(p: PathBuf, fps: Fps, count: i64) {
    let m = open(&p);
    assert_eq!(m.video.as_ref().unwrap().fps, fps, "{p:?}");
    let pts = pts(&p);
    assert_eq!(pts.len() as i64, count);
    for cached in [true, false] {
        let cache = FrameCache::new(40 << 20);
        let c = cached.then_some(&cache);
        let mut s = FrameServer::new(&m, 4).unwrap();
        let mut r = Rng(0x9E3779B97F4A7C15);
        let mut n = 0;
        for i in 0..120 {
            n = match i % 4 {
                0 => r.below(count),
                1 => (n + 1).min(count - 1),
                2 => (n - 1).max(0),
                _ => (n - 7).max(0),
            };
            let (f, exact) = s.frame_at(pts[n as usize], c, &|| false).unwrap();
            assert!(exact);
            assert_eq!(number(&f.unwrap()), n, "{p:?} шаг {i}, кэш {cached}");
        }
        // За концом держим последний кадр.
        let f = s.frame_at(m.dur + SEC, c, &|| false).unwrap().0.unwrap();
        assert_eq!(number(&f), count - 1);
    }
}

/// Настоящие метки кадров по версии ffprobe, от начала файла.
fn pts(p: &PathBuf) -> Vec<T> {
    let run = |e: &str| {
        let o = std::process::Command::new(root().join("third_party/ffmpeg/bin/ffprobe.exe")).args(["-v", "error", "-select_streams", "v:0", "-show_entries", e, "-of", "csv=p=0"]).arg(p).output().unwrap();
        String::from_utf8(o.stdout).unwrap().lines().filter_map(|l| l.split(',').next()?.trim().parse::<f64>().ok()).collect::<Vec<_>>()
    };
    let start = run("format=start_time")[0].max(0.0);
    let mut v: Vec<T> = run("packet=pts_time").into_iter().map(|x| secs(x - start)).collect();
    v.sort();
    v
}

#[test]
fn mp4_bframes() {
    check(h264("bf.mp4", "60", "12", &[]), Fps::new(60, 1), 720);
}
#[test]
fn mkv() {
    check(h264("bf.mkv", "60", "12", &[]), Fps::new(60, 1), 720);
}
#[test]
fn mkv_ntsc() {
    check(h264("ntsc.mkv", "60000/1001", "12.012", &[]), Fps::new(60000, 1001), 720);
}
#[test]
fn fragmented_mp4() {
    check(h264("frag.mp4", "30", "20", &["-movflags", "frag_keyframe+empty_moov"]), Fps::new(30, 1), 600);
}
#[test]
fn ts_with_nonzero_start() {
    check(h264("a.ts", "30", "12", &["-output_ts_offset", "5"]), Fps::new(30, 1), 360);
}

#[test]
fn variable_frame_rate() {
    let v = format!("{},select='gt(mod(n\\,60)\\,20)+not(mod(n\\,7))'", bars("30"));
    let p = make("vfr.mp4", &["-f", "lavfi", "-i", &v, "-t", "20", "-fps_mode", "vfr", "-c:v", "libx264", "-bf", "2", "-g", "100"]);
    let m = open(&p);
    let kept: Vec<i64> = (0..600).filter(|n| n % 60 > 20 || n % 7 == 0).collect();
    let mut s = FrameServer::new(&m, 4).unwrap();
    let mut r = Rng(77);
    for _ in 0..200 {
        let n = r.below(590);
        let want = *kept.iter().rev().find(|k| **k <= n).unwrap();
        let f = s.frame_at(n * Fps::new(30, 1).frame(), None, &|| false).unwrap().0.unwrap();
        assert_eq!(number(&f), want, "кадр {n}");
    }
}

#[test]
fn rotated_phone_video() {
    let src = h264("bf.mp4", "60", "12", &[]);
    let p = make("rot.mp4", &["-display_rotation", "90", "-i", src.to_str().unwrap(), "-c", "copy", "-t", "2"]);
    let m = open(&p);
    let v = m.video.as_ref().unwrap();
    assert_eq!((v.w, v.h), (64, 320));
    let f = FrameServer::new(&m, 2).unwrap().frame_at(0, None, &|| false).unwrap().0.unwrap();
    assert_eq!((f.av.w(), f.av.h()), (64, 320));
    // Сверяем с тем, как поворачивает сам ffmpeg.
    let want = ffmpeg(&["-i", p.to_str().unwrap(), "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray", "-"]);
    let (pl, l) = f.av.plane(0, 320).unwrap();
    for y in 0..320 {
        for x in 0..64 {
            assert!((pl[y * l + x] as i32 - want[y * 64 + x] as i32).abs() < 25, "{x},{y}");
        }
    }
}

/// Два читателя одного MP4 вперемешку не должны мешать друг другу: указатель в файле у них общий.
#[test]
fn shared_file_cursors() {
    let p = make("two.mp4", &["-f", "lavfi", "-i", &bars("60"), "-f", "lavfi", "-i", "sine=f=300:r=48000", "-f", "lavfi", "-i", "sine=f=900:r=48000", "-t", "12", "-map", "0", "-map", "1", "-map", "2", "-c:v", "libx264", "-bf", "3", "-c:a", "aac"]);
    let m = open(&p);
    assert!(m.file.is_shared());
    let reference: Vec<Vec<f32>> = [0, 1].iter().map(|i| decode(&p, *i)).collect();
    let mut v = FrameServer::new(&m, 2).unwrap();
    let mut a: Vec<_> = m.audio.iter().map(|x| AudioReader::new(&m, x.stream).unwrap()).collect();
    let mut out = vec![0f32; 1600];
    for n in 0..700i64 {
        assert_eq!(number(&v.frame_at(n * Fps::new(60, 1).frame(), None, &|| false).unwrap().0.unwrap()), n);
        for i in 0..2 {
            a[i].read(n * 800, &mut out);
            same(&out, &reference[i], n * 800, "дорожка");
        }
    }
}

fn decode(p: &PathBuf, i: usize) -> Vec<f32> {
    // -af aresample=async нужен, чтобы ffmpeg тоже учёл начало записи и дыры.
    let b = ffmpeg(&["-i", p.to_str().unwrap(), "-map", &format!("0:a:{i}"), "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]);
    b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()
}
fn same(got: &[f32], want: &[f32], at: i64, what: &str) {
    for i in 0..got.len() / 2 {
        let w = want.get(at as usize + i).copied().unwrap_or(0.0);
        assert!((got[i * 2] - w).abs() < 2e-3, "{what}: отсчёт {} = {}, ждали {w}", at + i as i64, got[i * 2]);
    }
}

#[test]
fn audio_is_sample_accurate() {
    let sweep = "aevalsrc='0.5*sin(2*PI*(100+40*t)*t)':s=48000:d=20";
    for (name, codec) in [("a.flac", "flac"), ("a.m4a", "aac"), ("a_flac.mkv", "flac"), ("a.wav", "pcm_s16le"), ("a.mp3", "libmp3lame")] {
        let p = make(name, &["-f", "lavfi", "-i", sweep, "-c:a", codec]);
        let want = decode(&p, 0);
        let m = open(&p);
        let mut a = AudioReader::new(&m, m.audio[0].stream).unwrap();
        let mut r = Rng(5);
        let mut out = vec![0f32; 2000];
        for i in 0..60 {
            let at = r.below(19 * RATE);
            for k in 0..1 + i % 4 {
                a.read(at + k * 1000, &mut out);
                same(&out, &want, at + k * 1000, name);
            }
        }
    }
}

/// В MKV и TS звук ищется через видео: точность при этом та же.
#[test]
fn audio_next_to_video() {
    for name in ["av.mkv", "av.mp4"] {
        let b = bars("60");
        let args = vec!["-f", "lavfi", "-i", &b, "-f", "lavfi", "-i", "aevalsrc='0.5*sin(2*PI*(100+40*t)*t)':s=48000:d=20", "-t", "20", "-c:v", "libx264", "-g", "250", "-c:a", "flac", "-strict", "-2"];
        let p = make(name, &args);
        let m = open(&p);
        let mut a = AudioReader::new(&m, m.audio[0].stream).unwrap();
        let mut r = Rng(9);
        let mut out = vec![0f32; 2000];
        for _ in 0..60 {
            let at = r.below(19 * RATE);
            a.read(at, &mut out);
            for i in 0..1000 {
                let t = (at + i) as f64 / 48000.0;
                let w = 0.5 * (2.0 * std::f64::consts::PI * (100.0 + 40.0 * t) * t).sin();
                assert!((out[i as usize * 2] as f64 - w).abs() < 0.01, "{name} отсчёт {}: {} вместо {w}", at + i, out[i as usize * 2]);
            }
        }
    }
}

/// 44,1 кГц моно, как в записях созвонов: после пересчёта частоты сдвига быть не должно.
#[test]
fn resampled_audio_stays_in_place() {
    let p = make("m44.wav", &["-f", "lavfi", "-i", "aevalsrc='0.5*sin(2*PI*300*t)':s=44100:d=20", "-c:a", "pcm_s16le"]);
    let m = open(&p);
    let mut a = AudioReader::new(&m, 0).unwrap();
    let mut out = vec![0f32; 4000];
    for at in [0i64, 4800, 100_000, 500_001, 800_000, 30_000] {
        a.read(at, &mut out);
        for i in 200..1800 {
            let w = 0.5 * (2.0 * std::f64::consts::PI * 300.0 * (at + i as i64) as f64 / 48000.0).sin();
            assert!((out[i * 2] as f64 - w).abs() < 0.03, "{} {} {w}", at + i as i64, out[i * 2]);
        }
    }
}
