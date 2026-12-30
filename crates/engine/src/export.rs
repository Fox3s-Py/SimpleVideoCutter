//! Экспорт: видео со звуком или только звук.
use crate::ff::*;
use crate::frames::Frames;
use crate::mixer::Mixer;
use crate::model::*;
use crate::time::{Fps, RATE, SEC, T, to_secs};
use crate::video::Frame;
use anyhow::{Context, Result, anyhow, bail};
use ff_sys::*;
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, sync_channel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VCodec {
    H264,
    H265,
    Av1,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ACodec {
    Aac,
    Mp3,
    Opus,
    Flac,
    Wav,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rate {
    Kbps(i64),
    /// Уложиться в столько байт целиком, вместе со звуком.
    MaxBytes(u64),
}
#[derive(Clone, Debug, PartialEq)]
pub struct VideoOut {
    pub codec: VCodec,
    pub w: i32,
    pub h: i32,
    pub fps: Fps,
    pub rate: Rate,
    /// Кодировать видеокартой, если получится.
    pub gpu: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct AudioOut {
    pub codec: ACodec,
    pub kbps: i64,
    /// `None` - всё сведённое вместе, иначе только одна дорожка.
    pub track: Option<usize>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub path: PathBuf,
    pub range: (T, T),
    pub video: Option<VideoOut>,
    pub audio: Option<AudioOut>,
}

#[derive(Default)]
pub struct Progress {
    /// Готово, в тиках монтажа.
    pub done: AtomicU64,
    pub cancel: AtomicBool,
    /// Попытка номер (при подгонке под размер).
    pub pass: AtomicU64,
}
#[derive(Clone, Debug)]
pub struct Report {
    pub path: PathBuf,
    pub bytes: u64,
    pub encoder: String,
    pub secs: f64,
}

/// Разрешение, частота и битрейт, при которых ролик такой длины ещё хорошо выглядит в заданном размере.
pub fn fit(dur: T, bytes: u64, src: (i32, i32), fps: Fps, audio_kbps: i64) -> Option<(i32, i32, Fps, i64)> {
    let secs = to_secs(dur).max(0.1);
    let kbps = (bytes as f64 * 8.0 * 0.97 / secs / 1000.0) as i64 - audio_kbps;
    let half = if fps.hz() > 40.0 { Fps::new(fps.num, fps.den * 2) } else { fps };
    let mut best = None;
    let short = src.0.min(src.1);
    for side in [short, 1440, 1080, 720, 480, 360].into_iter().filter(|s| *s <= short) {
        for f in [fps, half] {
            let even = |v: i32| ((v as f64 * side as f64 / short as f64 / 2.0).round() as i32) * 2;
            let (w, h) = (even(src.0), even(src.1));
            let need = w as f64 * h as f64 * f.hz() * 0.038 / 1000.0;
            best = Some((w, h, f, kbps.min((need * 4.5) as i64)));
            if kbps as f64 >= need {
                return best;
            }
        }
    }
    // Меньше 150 кбит/с на видео - уже каша, честнее отказаться.
    best.filter(|_| kbps >= 150)
}

/// Битрейт, при котором разницу с оригиналом на глаз не видно.
pub fn good_kbps(codec: VCodec, w: i32, h: i32, fps: Fps) -> i64 {
    let k = match codec {
        VCodec::H264 => 0.115,
        VCodec::H265 => 0.075,
        VCodec::Av1 => 0.06,
    };
    ((w as f64 * h as f64 * fps.hz().powf(0.9) * 1.5 * k / 1000.0) / 100.0).round() as i64 * 100
}

pub fn run(scene: &Scene, s: &Settings, pr: &Progress) -> Result<Report> {
    let begun = std::time::Instant::now();
    if s.range.0 >= s.range.1 {
        bail!("Нечего экспортировать: отрезок пустой");
    }
    if s.video.is_none() && s.audio.is_none() {
        bail!("Не выбрано ни видео, ни звука");
    }
    let same = |a: &Path, b: &Path| a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y);
    if scene.pool.values().any(|m| same(&m.path, &s.path)) {
        bail!("Нельзя записать поверх исходного видео. Выбери другое имя файла");
    }
    check_sources(scene, s)?;
    // Занятый файл обнаруживаем до кодирования, а не после.
    if s.path.exists() {
        std::fs::OpenOptions::new().write(true).open(&s.path).with_context(|| format!("Файл {} занят другой программой. Закрой её или выбери другое имя", s.path.display()))?;
    }
    // Временное имя обязано быть свободным: под похожим может лежать чья-то запись.
    let tmp = free(&s.path, "сохраняется");
    let res = attempt_all(scene, s, &tmp, pr);
    let encoder = match res {
        Ok(e) => e,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    // Если файл заняли, пока шло кодирование, готовый ролик не теряем, а кладём рядом под другим именем.
    let path = if std::fs::rename(&tmp, &s.path).is_ok() {
        s.path.clone()
    } else {
        let other = free(&s.path, "новый");
        std::fs::rename(&tmp, &other).with_context(|| format!("Ролик готов, но переименовать его не удалось. Он лежит здесь: {}", tmp.display()))?;
        other
    };
    Ok(Report { bytes: std::fs::metadata(&path)?.len(), path, encoder, secs: begun.elapsed().as_secs_f64() })
}

/// Свободное имя рядом с `p`: «ролик (новый).mp4», «ролик (новый 2).mp4»...
fn free(p: &Path, what: &str) -> PathBuf {
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p.extension().unwrap_or_default().to_string_lossy();
    (1..).map(|i| p.with_file_name(if i == 1 { format!("{stem} ({what}).{ext}") } else { format!("{stem} ({what} {i}).{ext}") })).find(|p| !p.exists()).unwrap()
}

/// Все нужные файлы на месте и читаются. Иначе вместо них молча вышли бы чёрный экран и тишина.
fn check_sources(scene: &Scene, s: &Settings) -> Result<()> {
    let mut seen = std::collections::BTreeSet::new();
    let solo = scene.tl.tracks.iter().any(|t| t.solo);
    for (l, c) in scene.tl.clips().filter(|(_, c)| c.start < s.range.1 && c.end() > s.range.0) {
        let needed = match l {
            Lane::V => s.video.is_some(),
            Lane::A(i) => s.audio.as_ref().is_some_and(|a| match a.track {
                Some(t) => t == i,
                None => !scene.tl.tracks[i].mute && (!solo || scene.tl.tracks[i].solo),
            }),
        };
        if !needed || !seen.insert((c.media, c.stream)) {
            continue;
        }
        let m = scene.pool.get(&c.media).ok_or_else(|| anyhow!("Не найден исходный файл одного из клипов. Верни его на место или удали клип с таймлайна"))?;
        if !m.path.exists() {
            bail!("Не найден исходный файл {}", m.path.display());
        }
        m.file.params(c.stream).and_then(|p| Codec::decoder(p, 1)).with_context(|| format!("Не удалось прочитать {}", m.name))?;
    }
    Ok(())
}

fn attempt_all(scene: &Scene, s: &Settings, tmp: &Path, pr: &Progress) -> Result<String> {
    let Some(VideoOut { rate: Rate::MaxBytes(limit), .. }) = s.video else {
        let kbps = s.video.as_ref().map(|v| match v.rate {
            Rate::Kbps(k) => k,
            _ => unreachable!(),
        });
        return encode(scene, s, tmp, kbps.unwrap_or(0), pr);
    };
    let secs = to_secs(s.range.1 - s.range.0);
    let audio = s.audio.as_ref().map_or(0, |a| a.kbps);
    // Запас на служебные данные контейнера.
    let mut kbps = (limit as f64 * 8.0 * 0.965 / secs / 1000.0) as i64 - audio;
    let mut v = s.video.clone().unwrap();
    kbps = kbps.min(good_kbps(v.codec, v.w, v.h, v.fps) * 2);
    let first = kbps;
    for pass in 0..6 {
        if kbps < 60 {
            break;
        }
        if pass == 2 && v.gpu {
            // У видеокарты есть предел сжатия на сложной картинке, процессор сжимает сильнее.
            v.gpu = false;
            kbps = first;
        }
        pr.pass.store(pass, Relaxed);
        let e = encode(scene, &Settings { video: Some(v.clone()), ..s.clone() }, tmp, kbps, pr)?;
        let got = std::fs::metadata(tmp)?.len();
        if got <= limit {
            return Ok(e);
        }
        kbps = (kbps as f64 * (limit as f64 / got as f64) * 0.96) as i64;
    }
    bail!("Ролик длиной {} не помещается в {:.0} МБ. Укороти его или выбери больший размер", crate::time::human(s.range.1 - s.range.0), limit as f64 / 1048576.0)
}

struct Output {
    c: *mut AVFormatContext,
    /// Заголовок записан, значит, нужен и конец.
    open: bool,
}
impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            if !(*self.c).pb.is_null() {
                avio_closep(&mut (*self.c).pb);
            }
            avformat_free_context(self.c);
        }
    }
}
struct Enc {
    c: Codec,
    stream: i32,
}

fn encode(scene: &Scene, s: &Settings, tmp: &Path, kbps: i64, pr: &Progress) -> Result<String> {
    unsafe {
        let mut c = null_mut();
        ck(avformat_alloc_output_context2(&mut c, std::ptr::null(), std::ptr::null(), path_c(tmp).as_ptr()), "Неизвестный формат файла")?;
        let mut out = Output { c, open: false };
        let global = (*(*c).oformat).flags & AVFMT_GLOBALHEADER as i32 != 0;
        let (mut name, mut venc) = (String::new(), None);
        if let Some(v) = &s.video {
            let (e, n) = open_video(v, kbps, global)?;
            name = n;
            venc = Some(add_stream(c, e, v.codec == VCodec::H265)?);
        }
        let mut aenc = match &s.audio {
            Some(a) => Some(add_stream(c, open_audio(a, global)?, false)?),
            None => None,
        };
        ck(avio_open(&mut (*c).pb, path_c(tmp).as_ptr(), AVIO_FLAG_WRITE as i32), "Не удалось создать файл")?;
        let mut o = null_mut();
        // WAV длиннее шести часов не влезает в обычный заголовок.
        av_dict_set(&mut o, c"rf64".as_ptr(), c"auto".as_ptr(), 0);
        av_dict_set(&mut o, c"movflags".as_ptr(), c"+faststart".as_ptr(), 0);
        let r = avformat_write_header(c, &mut o);
        av_dict_free(&mut o);
        ck(r, "Этот формат файла не подходит для выбранных кодеков")?;
        out.open = true;

        let (a, b) = s.range;
        let frames = s.video.as_ref().map_or(0, |v| {
            let f = v.fps.frame();
            // Округление вверх: хвост короче кадра не теряем, но и лишний кадр из-за погрешности не добавляем.
            ((b - a) + f - f / 100 - 1) / f
        });
        let samples = (b - a) * RATE / SEC;
        let mut feed = AudioFeed::new(scene, s, a, &aenc)?;

        std::thread::scope(|sc| -> Result<()> {
            let rx: Option<Receiver<Result<AvFrame>>> = s.video.as_ref().map(|v| {
                let (tx, rx) = sync_channel(12);
                let scene = scene.clone();
                sc.spawn(move || {
                    let mut p = Painter::new(scene, v);
                    for n in 0..frames {
                        // Получатель исчез - экспорт отменён.
                        if tx.send(p.paint(a + n * v.fps.frame())).is_err() {
                            return;
                        }
                    }
                });
                rx
            });
            let (mut vn, mut an) = (0i64, 0i64);
            loop {
                if pr.cancel.load(Relaxed) {
                    bail!("Экспорт отменён");
                }
                let vt = s.video.as_ref().filter(|_| vn < frames).map(|v| vn * v.fps.frame());
                let at = aenc.as_ref().filter(|_| an < samples).map(|_| an * (SEC / RATE));
                match (vt, at) {
                    (Some(t), x) if x.is_none_or(|x| t <= x) => {
                        let f = rx.as_ref().unwrap().recv().map_err(|_| anyhow!("Сбой при подготовке кадров"))??;
                        (*f.0).pts = vn;
                        (*f.0).duration = 1;
                        send(c, venc.as_mut().unwrap(), f.0)?;
                        vn += 1;
                        pr.done.store(t as u64, Relaxed);
                    }
                    (_, Some(t)) => {
                        let e = aenc.as_mut().unwrap();
                        let n = feed.next(e, an, samples)?;
                        send(c, e, feed.frame.0)?;
                        an += n;
                        if s.video.is_none() {
                            pr.done.store(t as u64, Relaxed);
                        }
                    }
                    _ => break,
                }
            }
            for e in [&mut venc, &mut aenc].into_iter().flatten() {
                send(c, e, null_mut())?;
            }
            ck(av_write_trailer(c), "Не удалось дописать файл")?;
            Ok(())
        })?;
        // Ошибка закрытия - это чаще всего «кончилось место на диске».
        ck(avio_closep(&mut (*c).pb), "Не удалось дописать файл")?;
        pr.done.store((b - a) as u64, Relaxed);
        Ok(name)
    }
}

unsafe fn add_stream(c: *mut AVFormatContext, e: Codec, hvc1: bool) -> Result<Enc> {
    unsafe {
        let st = avformat_new_stream(c, std::ptr::null());
        ck(avcodec_parameters_from_context((*st).codecpar, e.0), "параметры потока")?;
        (*st).time_base = (*e.0).time_base;
        (*st).avg_frame_rate = (*e.0).framerate;
        let name = std::ffi::CStr::from_ptr((*(*c).oformat).name).to_string_lossy();
        if hvc1 && (name.contains("mp4") || name.contains("mov")) {
            // С этой меткой HEVC открывается на iPhone и в Telegram.
            (*(*st).codecpar).codec_tag = u32::from_le_bytes(*b"hvc1");
        }
        Ok(Enc { c: e, stream: (*st).index })
    }
}

unsafe fn send(c: *mut AVFormatContext, e: &mut Enc, f: *mut AVFrame) -> Result<()> {
    unsafe {
        ck(avcodec_send_frame(e.c.0, f), "Кодировщик")?;
        let p = Packet::new();
        loop {
            let r = avcodec_receive_packet(e.c.0, p.0);
            if r == AVERROR_EAGAIN || r == AVERROR_EOF {
                return Ok(());
            }
            ck(r, "Кодировщик")?;
            let st = *(*c).streams.offset(e.stream as isize);
            av_packet_rescale_ts(p.0, (*e.c.0).time_base, (*st).time_base);
            (*p.0).stream_index = e.stream;
            ck(av_interleaved_write_frame(c, p.0), "Не удалось записать файл. Проверь, есть ли место на диске")?;
        }
    }
}

fn open_video(v: &VideoOut, kbps: i64, global: bool) -> Result<(Codec, String)> {
    if v.w < 16 || v.h < 16 || v.w % 2 != 0 || v.h % 2 != 0 {
        bail!("Размер кадра должен быть чётным и не меньше 16");
    }
    let (gpu, cpu): (&[&str], &str) = match v.codec {
        VCodec::H264 => (&["h264_nvenc", "h264_amf", "h264_qsv"], "libx264"),
        VCodec::H265 => (&["hevc_nvenc", "hevc_amf", "hevc_qsv"], "libx265"),
        VCodec::Av1 => (&["av1_nvenc", "av1_amf", "av1_qsv"], "libsvtav1"),
    };
    let mut last = anyhow!("Нет подходящего кодировщика");
    // Видеокарта может отказать (старый драйвер, занята другой программой) - тогда считаем процессором.
    for n in gpu.iter().filter(|_| v.gpu).chain([&cpu]) {
        match try_video(n, v, kbps, global) {
            Ok(c) => return Ok((c, n.to_string())),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn try_video(name: &str, v: &VideoOut, kbps: i64, global: bool) -> Result<Codec> {
    unsafe {
        let d = avcodec_find_encoder_by_name(cstr(name).as_ptr());
        if d.is_null() {
            bail!("Нет кодировщика {name}");
        }
        let e = Codec(avcodec_alloc_context3(d));
        let c = &mut *e.0;
        (c.width, c.height) = (v.w, v.h);
        c.pix_fmt = AV_PIX_FMT_YUV420P;
        c.time_base = AVRational { num: v.fps.den, den: v.fps.num };
        c.framerate = AVRational { num: v.fps.num, den: v.fps.den };
        c.sample_aspect_ratio = AVRational { num: 1, den: 1 };
        c.gop_size = (v.fps.hz() * 2.0).round() as i32;
        c.bit_rate = kbps * 1000;
        c.color_range = AVCOL_RANGE_MPEG;
        let hd = v.h >= 720;
        c.colorspace = if hd { AVCOL_SPC_BT709 } else { AVCOL_SPC_SMPTE170M };
        c.color_primaries = if hd { AVCOL_PRI_BT709 } else { AVCOL_PRI_SMPTE170M };
        c.color_trc = AVCOL_TRC_BT709;
        if global {
            c.flags |= AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        }
        let tight = matches!(v.rate, Rate::MaxBytes(_));
        if name != "libsvtav1" {
            c.rc_max_rate = kbps * if tight { 1250 } else { 1500 };
            c.rc_buffer_size = (kbps * 2000).min(i32::MAX as i64) as i32;
        }
        if v.codec != VCodec::Av1 && !name.ends_with("amf") {
            c.max_b_frames = 2;
        }
        let set = |k: &str, x: &str| {
            av_opt_set(c.priv_data, cstr(k).as_ptr(), cstr(x).as_ptr(), 0);
        };
        match name {
            n if n.ends_with("nvenc") => {
                set("preset", "p5");
                set("tune", "hq");
                set("rc", "vbr");
                set("spatial-aq", "1");
                if tight {
                    set("multipass", "fullres");
                }
                if v.codec == VCodec::H264 {
                    set("profile", "high");
                }
            }
            n if n.ends_with("amf") => {
                set("quality", "quality");
                set("rc", "vbr_peak");
            }
            "libx264" => {
                set("preset", if tight { "medium" } else { "fast" });
                set("profile", "high");
            }
            "libx265" => {
                set("preset", "fast");
                set("x265-params", "log-level=error");
            }
            "libsvtav1" => {
                set("preset", "8");
                set("svtav1-params", "rc=1");
            }
            _ => {}
        }
        ck(avcodec_open2(e.0, d, null_mut()), name)?;
        Ok(e)
    }
}

fn open_audio(a: &AudioOut, global: bool) -> Result<Codec> {
    unsafe {
        let (name, fmt) = match a.codec {
            ACodec::Aac => ("aac", AV_SAMPLE_FMT_FLTP),
            ACodec::Mp3 => ("libmp3lame", AV_SAMPLE_FMT_FLTP),
            ACodec::Opus => ("libopus", AV_SAMPLE_FMT_FLT),
            ACodec::Flac => ("flac", AV_SAMPLE_FMT_S16),
            ACodec::Wav => ("pcm_s16le", AV_SAMPLE_FMT_S16),
        };
        let d = avcodec_find_encoder_by_name(cstr(name).as_ptr());
        if d.is_null() {
            bail!("Нет кодировщика {name}");
        }
        let e = Codec(avcodec_alloc_context3(d));
        let c = &mut *e.0;
        c.sample_fmt = fmt;
        c.sample_rate = RATE as i32;
        c.time_base = AVRational { num: 1, den: RATE as i32 };
        av_channel_layout_default(&mut c.ch_layout, 2);
        if !matches!(a.codec, ACodec::Flac | ACodec::Wav) {
            c.bit_rate = a.kbps * 1000;
        }
        if global {
            c.flags |= AV_CODEC_FLAG_GLOBAL_HEADER as i32;
        }
        ck(avcodec_open2(e.0, d, null_mut()), name)?;
        Ok(e)
    }
}

/// Отдаёт кодировщику сведённый звук порциями нужного размера и формата.
struct AudioFeed {
    mix: Mixer,
    swr: *mut SwrContext,
    frame: AvFrame,
}
unsafe impl Send for AudioFeed {}
impl AudioFeed {
    fn new(scene: &Scene, s: &Settings, from: T, e: &Option<Enc>) -> Result<Self> {
        let mut scene = scene.clone();
        if let Some(k) = s.audio.as_ref().and_then(|a| a.track) {
            let mut t = (*scene.tl).clone();
            for (i, x) in t.tracks.iter_mut().enumerate() {
                (x.solo, x.mute) = (false, i != k);
            }
            scene.tl = Arc::new(t);
        }
        let mut mix = Mixer::new(scene, false);
        mix.seek(from);
        let mut swr = null_mut();
        if let Some(e) = e {
            unsafe {
                let c = &*e.c.0;
                ck(swr_alloc_set_opts2(&mut swr, &c.ch_layout, c.sample_fmt, c.sample_rate, &c.ch_layout, AV_SAMPLE_FMT_FLT, c.sample_rate, 0, null_mut()), "звук")?;
                ck(swr_init(swr), "звук")?;
            }
        }
        Ok(AudioFeed { mix, swr, frame: AvFrame::new() })
    }
    fn next(&mut self, e: &Enc, at: i64, total: i64) -> Result<i64> {
        unsafe {
            let c = &*e.c.0;
            let n = if c.frame_size > 0 { c.frame_size as i64 } else { 1024 }.min(total - at);
            let mut buf = vec![0f32; n as usize * 2];
            self.mix.render(&mut buf);
            self.frame = AvFrame::new();
            let f = &mut *self.frame.0;
            f.nb_samples = n as i32;
            f.format = c.sample_fmt;
            f.sample_rate = c.sample_rate;
            f.pts = at;
            ck(av_channel_layout_copy(&mut f.ch_layout, &c.ch_layout), "звук")?;
            ck(av_frame_get_buffer(self.frame.0, 0), "звук")?;
            let ip = [buf.as_ptr() as *const u8];
            ck(swr_convert(self.swr, f.extended_data, n as i32, ip.as_ptr() as *mut *const u8, n as i32), "звук")?;
            Ok(n)
        }
    }
}
impl Drop for AudioFeed {
    fn drop(&mut self) {
        unsafe { swr_free(&mut self.swr) }
    }
}

/// Готовит кадры нужного размера: берёт из линейки, вписывает с полями, пустоты заливает чёрным.
struct Painter {
    fr: Frames,
    w: i32,
    h: i32,
    sc: Scaler,
    last: Option<(Arc<AvFrame>, AvFrame)>,
}
impl Painter {
    fn new(scene: Scene, v: &VideoOut) -> Self {
        Painter { fr: Frames::new(scene, None), w: v.w, h: v.h, sc: Scaler::default(), last: None }
    }
    fn paint(&mut self, t: T) -> Result<AvFrame> {
        let (f, _) = self.fr.at(t, &|| false);
        let Some(Frame { av, .. }) = f else { return self.black() };
        // Один и тот же кадр подряд (плавающая частота, 30 в 60) второй раз не масштабируем.
        if self.last.as_ref().is_none_or(|(s, _)| !Arc::ptr_eq(s, &av)) {
            let c = self.fr.scene.tl.at(Lane::V, t).map(|c| c.media);
            let v = c.and_then(|m| self.fr.scene.pool.get(&m)).and_then(|m| m.video.clone());
            let (vw, vh) = v.map_or((av.w(), av.h()), |v| (v.w, v.h));
            let r = letterbox((vw, vh), (self.w, self.h));
            let made = if r == (0, 0, self.w, self.h) && (av.w(), av.h()) == (self.w, self.h) && av.fmt() == AV_PIX_FMT_YUV420P && !is_full(&av) && matrix(av.colorspace(), av.h()) == matrix(AVCOL_SPC_UNSPECIFIED as i32, self.h) {
                own(&av)
            } else {
                let d = self.black()?;
                self.sc.run(&av, &d, r, SWS_BICUBIC as u32)?;
                d
            };
            self.last = Some((av, made));
        }
        Ok(own(&self.last.as_ref().unwrap().1))
    }
    fn black(&self) -> Result<AvFrame> {
        let mut d = AvFrame::video(self.w, self.h, AV_PIX_FMT_YUV420P)?;
        unsafe {
            (*d.0).color_range = AVCOL_RANGE_MPEG;
            (*d.0).colorspace = if self.h >= 720 { AVCOL_SPC_BT709 } else { AVCOL_SPC_SMPTE170M };
        }
        let h = self.h as usize;
        d.plane_mut(0, h).0.fill(16);
        d.plane_mut(1, h.div_ceil(2)).0.fill(128);
        d.plane_mut(2, h.div_ceil(2)).0.fill(128);
        Ok(d)
    }
}
/// Новая ссылка на те же пиксели: номер кадра у неё свой.
fn own(f: &AvFrame) -> AvFrame {
    unsafe {
        let d = AvFrame(av_frame_clone(f.0));
        (*d.0).pict_type = AV_PICTURE_TYPE_NONE;
        d
    }
}

/// Прямоугольник картинки внутри кадра с сохранением пропорций, на чётных координатах.
pub fn letterbox((w, h): (i32, i32), (dw, dh): (i32, i32)) -> (i32, i32, i32, i32) {
    let k = (dw as f64 / w as f64).min(dh as f64 / h as f64);
    let near = |v: f64, max: i32| {
        let v = ((v / 2.0).round() as i32 * 2).clamp(2, max);
        if max - v <= 2 { max } else { v }
    };
    let (rw, rh) = (near(w as f64 * k, dw), near(h as f64 * k, dh));
    ((dw - rw) / 4 * 2, (dh - rh) / 4 * 2, rw, rh)
}
