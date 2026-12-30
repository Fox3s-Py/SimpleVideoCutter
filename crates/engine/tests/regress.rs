//! Ошибки, найденные независимой проверкой. Каждый тест сначала воспроизводил свою.
mod common;
use common::*;
use engine::audio::AudioReader;
use engine::export::*;
use engine::frames::Frames;
use engine::media::Media;
use engine::mixer::Mixer;
use engine::model::*;
use engine::time::*;
use engine::video::FrameServer;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn scene(m: &[Arc<Media>]) -> Scene {
    let mut tl = Timeline::default();
    for x in m {
        let at = if x.video.is_some() { tl.dur() } else { 0 };
        tl.add_media(x, at);
    }
    Scene { tl: Arc::new(tl), pool: Arc::new(m.iter().map(|x| (x.id, x.clone())).collect()) }
}
fn media(p: &Path, id: u32) -> Arc<Media> {
    engine::ff::init();
    Arc::new(Media::open(p, id).unwrap())
}
fn temp(name: &str) -> PathBuf {
    let d = dir().join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}
fn solid(name: &str, color: &str, hz: &str) -> PathBuf {
    let (v, a) = (format!("color=c={color}:s=320x180:r=60"), format!("sine=f={hz}:r=48000"));
    make(name, &["-f", "lavfi", "-i", &v, "-f", "lavfi", "-i", &a, "-t", "4", "-c:v", "libx264", "-c:a", "aac"])
}
fn video(w: i32, h: i32) -> Option<VideoOut> {
    Some(VideoOut { codec: VCodec::H264, w, h, fps: Fps::new(60, 1), rate: Rate::Kbps(8000), gpu: false })
}
fn go(s: &Scene, path: PathBuf, v: Option<VideoOut>) -> engine::Result<Report> {
    run(s, &Settings { path, range: (0, s.tl.dur()), video: v, audio: Some(AudioOut { codec: ACodec::Aac, kbps: 128, track: None }) }, &Progress::default())
}
fn rgb(p: &Path, x: i32, y: i32) -> Vec<i32> {
    ffmpeg(&["-i", p.to_str().unwrap(), "-frames:v", "1", "-vf", &format!("scale=out_range=full:in_color_matrix=auto,format=gbrp,format=rgb24,crop=1:1:{x}:{y}"), "-f", "rawvideo", "-"]).iter().map(|x| *x as i32).collect()
}

/// Отменили один файл, добавили другой: номера клипов те же, а картинка и звук обязаны быть новыми.
#[test]
fn same_clip_id_different_file() {
    let (a, b) = (media(&solid("red.mp4", "red", "440"), 1), media(&solid("blue.mp4", "blue", "1500"), 2));
    let (sa, sb) = (scene(&[a]), scene(&[b]));
    assert_eq!(sa.tl.video[0].id, sb.tl.video[0].id);
    let mut f = Frames::new(sa.clone(), None);
    let luma = |f: &mut Frames| f.at(SEC, &|| false).0.unwrap().av.plane(0, 1).unwrap().0[0];
    let red = luma(&mut f);
    f.scene = sb.clone();
    assert_ne!(luma(&mut f), red);
    let zero = |m: &mut Mixer| {
        let mut b = vec![0f32; 48000 * 2];
        m.render(&mut b);
        b.chunks(2).skip(24000).collect::<Vec<_>>().windows(2).filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0)).count()
    };
    let mut m = Mixer::new(sa, true);
    let n = zero(&mut m);
    assert!((430..450).contains(&n), "{n}");
    m.set_scene(sb);
    m.seek(0);
    let n = zero(&mut m);
    assert!((1490..1510).contains(&n), "{n}");
}

#[test]
fn export_never_touches_neighbours() {
    let d = temp("neighbours");
    let src = d.join("clip.part.mp4");
    std::fs::copy(solid("red.mp4", "red", "440"), &src).unwrap();
    let before = std::fs::read(&src).unwrap();
    let r = go(&scene(&[media(&src, 1)]), d.join("clip.mp4"), video(320, 180)).unwrap();
    assert_eq!(r.path, d.join("clip.mp4"));
    assert!(std::fs::read(&src).unwrap() == before);
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 2, "временный файл не убран");
}
#[test]
fn busy_target_is_reported_before_encoding() {
    use std::os::windows::fs::OpenOptionsExt;
    let d = temp("busy");
    let p = d.join("out.mp4");
    std::fs::write(&p, b"old").unwrap();
    let hold = std::fs::OpenOptions::new().read(true).share_mode(1).open(&p).unwrap();
    let e = go(&scene(&[media(&solid("red.mp4", "red", "440"), 1)]), p.clone(), video(320, 180)).unwrap_err();
    assert!(e.to_string().contains("занят"), "{e}");
    drop(hold);
    assert_eq!(std::fs::read(&p).unwrap(), b"old");
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
}
#[test]
fn missing_source_is_an_error() {
    let s = scene(&[media(&solid("red.mp4", "red", "440"), 1)]);
    let lost = Scene { tl: s.tl.clone(), pool: Arc::default() };
    let p = temp("missing").join("a.mp4");
    assert!(go(&lost, p.clone(), video(320, 180)).unwrap_err().to_string().contains("Не найден"));
    // Заглушённая дорожка из пропавшего файла экспорту не мешает.
    assert!(!p.exists());
}

/// OBS упала во время записи в MKV: конец файла обрезан, длительности и таблицы нет.
#[test]
fn crashed_mkv_opens_and_seeks() {
    let whole = make("crash_src.mkv", &["-f", "lavfi", "-i", &bars("60"), "-f", "lavfi", "-i", "sine=f=440:r=48000", "-t", "30", "-c:v", "libx264", "-g", "120", "-bf", "2", "-c:a", "aac", "-live", "1"]);
    let mut b = std::fs::read(&whole).unwrap();
    b.truncate(b.len() * 8 / 10);
    let p = temp("crash").join("crash.mkv");
    std::fs::write(&p, b).unwrap();
    let m = media(&p, 1);
    assert!(to_secs(m.dur) > 20.0 && to_secs(m.dur) < 28.0, "{}", to_secs(m.dur));
    let mut s = FrameServer::new(&m, 2).unwrap();
    for n in [900i64, 100, 1200, 3, 700] {
        assert_eq!(number(&s.frame_at(n * SEC / 60, None, &|| false).unwrap().0.unwrap()), n);
    }
}

/// 60 к/с, где пропал каждый десятый кадр: по сетке должны быть видны все оставшиеся.
#[test]
fn dropped_frames_do_not_lower_the_grid() {
    let v = format!("{},select='mod(n\\,10)'", bars("60"));
    for name in ["drop.mp4", "drop.mkv"] {
        let p = make(name, &["-f", "lavfi", "-i", &v, "-t", "10", "-fps_mode", "vfr", "-c:v", "libx264"]);
        let m = media(&p, 1);
        assert_eq!(m.video.as_ref().unwrap().fps, Fps::new(60, 1), "{name}");
        let mut s = FrameServer::new(&m, 2).unwrap();
        let seen: std::collections::BTreeSet<i64> = (0..600).map(|n| number(&s.frame_at(n * SEC / 60, None, &|| false).unwrap().0.unwrap())).collect();
        assert_eq!(seen.len(), 540, "{name}");
    }
}

/// Дорожка звука кончилась раньше: дальше тишина, и файл из-за неё не перечитывается.
#[test]
fn short_audio_track_is_silence_not_a_scan() {
    let p = make("short_audio.mkv", &["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=60,noise=alls=30:allf=t", "-f", "lavfi", "-t", "5", "-i", "sine=f=440:r=48000", "-t", "40", "-c:v", "libx264", "-preset", "ultrafast", "-b:v", "30M", "-c:a", "aac"]);
    let m = media(&p, 1);
    let mut a = AudioReader::new(&m, m.audio[0].stream).unwrap();
    let mut b = vec![0f32; 9600];
    for i in 0..340 {
        a.read(i * 4800, &mut b);
        let loud = b.iter().any(|x| x.abs() > 0.05);
        assert_eq!(loud, i < 51 && (i < 50 || loud), "{i}");
    }
    // В файле 2400 кадров видео, после конца звука их 2100. Заглядываем вперёд не дальше 11 секунд.
    eprintln!("чужих пакетов за раз: {}", a.worst_skip());
    assert!(a.worst_skip() < 750);
    // И звук, начавшийся позже, на своём месте.
    let p = make("late_audio.mkv", &["-f", "lavfi", "-i", &bars("60"), "-itsoffset", "8", "-f", "lavfi", "-i", "sine=f=440:r=48000", "-t", "20", "-c:v", "libx264", "-c:a", "flac"]);
    let m = media(&p, 1);
    let mut a = AudioReader::new(&m, m.audio[0].stream).unwrap();
    let first = (0..200i64).find(|i| { a.read(i * 4800, &mut b); b.iter().any(|x| x.abs() > 0.01) }).unwrap();
    assert_eq!(first, 80);
}

/// Звук записан в файле на 6 секунд позже своего видео, метки верные. В начале каждой секунды короткий
/// сигнал: ни один не должен пропасть, откуда бы ни начали и какими бы порциями ни читали.
#[test]
fn late_interleaved_audio_is_not_lost() {
    for (file, from, step) in [("6s", 0i64, 480usize), ("6s", 0, 4800), ("6s", 20, 480), ("6s", 13, 1000), ("3s", 0, 480), ("3s", 20, 4800)] {
        let m = media(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/late_audio_{file}.mkv")), 1);
        let mut a = AudioReader::new(&m, m.audio[0].stream).unwrap();
        let mut all = vec![];
        while all.len() < 15 * 96_000 {
            let mut b = vec![0f32; step * 2];
            a.read(from * RATE + all.len() as i64 / 2, &mut b);
            all.extend(b);
        }
        // Начало сигнала обязано попасть в пределах 5 мс от начала секунды.
        let heard: Vec<usize> = (0..15).filter(|s| all[s * 96_000..].iter().position(|x| x.abs() > 0.05).is_some_and(|k| k < 480)).collect();
        assert_eq!(heard.len(), 15, "с {from} с, порции {step}: слышно {heard:?}");
    }
}
#[test]
fn jittery_timestamps_keep_the_average_rate() {
    let v = format!("{},setpts='(floor(N/3)*50+mod(N,3)*10)/1000/TB'", bars("60"));
    let p = make("jitter.mp4", &["-f", "lavfi", "-i", &v, "-t", "8", "-fps_mode", "passthrough", "-video_track_timescale", "90000", "-c:v", "libx264"]);
    assert_eq!(media(&p, 1).video.as_ref().unwrap().fps, Fps::new(60, 1));
}

#[test]
fn bt601_source_keeps_its_colors() {
    let p = make("c601.mp4", &["-f", "lavfi", "-i", "color=c=0xE02020:s=1920x1080:r=60,format=yuv444p,scale=out_color_matrix=bt601,format=yuv420p", "-t", "1", "-c:v", "libx264", "-qp", "4", "-colorspace", "smpte170m"]);
    let out = temp("c601").join("o.mp4");
    go(&scene(&[media(&p, 1)]), out.clone(), video(1920, 1080)).unwrap();
    let (a, b) = (rgb(&p, 500, 500), rgb(&out, 500, 500));
    assert!(a.iter().zip(&b).all(|(x, y)| (x - y).abs() <= 6), "{a:?} стало {b:?}");
}
/// HDR переводится в обычный диапазон: белый остаётся светлым, красный - насыщенным.
#[test]
fn hdr_is_not_washed_out() {
    // Цвета в PQ: 203 нита (обычный белый) это код 0,58, то есть около 594 из 1023.
    for (name, c, check) in [("hdr_w.mp4", "0x949494", 0), ("hdr_r.mp4", "0x940000", 1)] {
        let f = format!("color=c={c}:s=640x360:r=60,format=gbrp10,scale=out_color_matrix=bt2020:out_range=tv,format=yuv420p10le");
        let p = make(name, &["-f", "lavfi", "-i", &f, "-t", "1", "-c:v", "libx265", "-x265-params", "log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc", "-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc"]);
        let out = temp("hdr").join("o.mp4");
        go(&scene(&[media(&p, 1)]), out.clone(), video(640, 360)).unwrap();
        let b = rgb(&out, 300, 200);
        eprintln!("{name}: {b:?}");
        if check == 0 {
            assert!(b.iter().all(|x| *x > 170), "{b:?}");
        } else {
            assert!(b[0] > 170 && b[1] < 90 && b[2] < 90, "{b:?}");
        }
    }
}

#[test]
fn size_fit_respects_the_short_side() {
    let f = Fps::new(60, 1);
    assert_eq!(&fit(5 * SEC, 50 << 20, (1080, 1920), f, 128).unwrap().0, &1080);
    let (w, h, ..) = fit(20 * SEC, 500 << 20, (2560, 1440), f, 128).unwrap();
    assert_eq!((w, h), (2560, 1440));
    assert_eq!(fit(60 * SEC, 10 << 20, (1920, 1080), f, 128).unwrap().1, 720);
}
#[test]
fn av1_goes_into_mp4() {
    let s = scene(&[media(&solid("red.mp4", "red", "440"), 1)]);
    let v = video(320, 180).map(|v| VideoOut { codec: VCodec::Av1, ..v });
    assert!(go(&s, temp("av1").join("a.mp4"), v).unwrap().bytes > 1000);
}
#[test]
fn project_opens_when_a_source_got_shorter() {
    let d = temp("shorter");
    let src = d.join("a.mp4");
    std::fs::copy(solid("red.mp4", "red", "440"), &src).unwrap();
    let s = scene(&[media(&src, 1)]);
    let p = d.join("p.vcproj");
    engine::project::save(&p, &s.tl, &s.pool, &Default::default()).unwrap();
    let pool = s.pool.clone();
    drop((s, pool));
    ffmpeg(&["-i", solid("red.mp4", "red", "440").to_str().unwrap(), "-t", "1", "-c", "copy", src.to_str().unwrap()]);
    let l = engine::project::load(&p, &|| 9).unwrap();
    assert_eq!((l.tl.video.len(), l.shorter.len(), l.lost.len()), (1, 1, 0));
}

/// Музыка подо всем роликом лежит, а метки и отдельный звук после неё едут вместе с видео.
#[test]
fn ripple_moves_markers_and_free_sounds() {
    let (v, a) = (media(&solid("red.mp4", "red", "440"), 1), media(&make("beep.wav", &["-f", "lavfi", "-i", "sine=f=700:r=48000", "-t", "0.5"]), 2));
    let mut t = Timeline::default();
    t.add_media(&v, 0);
    t.tracks.push(Track::default());
    let ids = t.add_media(&a, SEC / 2);
    let id = *ids.iter().next().unwrap();
    assert!(matches!(t.find(id).unwrap().0, Lane::A(1)));
    let late = t.copy(&ids);
    let late = *t.paste(&late, 3 * SEC).iter().next().unwrap();
    t.toggle_marker(3 * SEC);
    t.split(SEC / 2, Some(&t.linked(&Ids::from([t.video[0].id]))));
    t.split(3 * SEC / 2, Some(&t.linked(&Ids::from([t.at(Lane::V, SEC).unwrap().id]))));
    let mid = t.linked(&Ids::from([t.at(Lane::V, SEC).unwrap().id]));
    t.delete(&mid, true);
    assert_eq!(t.markers, [2 * SEC]);
    assert_eq!(t.find(id).unwrap().1.start, SEC / 2, "звук под вырезанным местом не трогаем");
    assert_eq!(t.find(late).unwrap().1.start, 2 * SEC);
}
