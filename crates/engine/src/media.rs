//! Исходный файл: что в нём есть.
use crate::demux::{Cursor, File};
use crate::ff::*;
use crate::time::{Fps, T};
use anyhow::{Result, bail};
use ff_sys::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct VideoInfo {
    pub stream: i32,
    /// Размер уже с учётом поворота и формы пикселя.
    pub w: i32,
    pub h: i32,
    pub fps: Fps,
    /// Средняя частота по словам файла.
    pub avg: f64,
    pub codec: String,
    pub rotation: i32,
}
#[derive(Clone, Debug)]
pub struct AudioInfo {
    pub stream: i32,
    pub channels: i32,
    pub rate: i32,
    pub codec: String,
    pub title: Option<String>,
}
pub struct Media {
    pub id: u32,
    pub path: PathBuf,
    pub name: String,
    pub dur: T,
    pub bytes: u64,
    pub video: Option<VideoInfo>,
    pub audio: Vec<AudioInfo>,
    pub file: Arc<File>,
}

impl Media {
    pub fn open(path: &Path, id: u32) -> Result<Self> {
        let inp = Input::open(path)?;
        let (mut video, mut audio) = (None, vec![]);
        let mut longest = 0;
        for &s in inp.streams() {
            unsafe {
                let (st, p) = (&*s, &*(*s).codecpar);
                if st.duration != NOPTS && st.duration > 0 {
                    longest = longest.max(to_t(st.duration, st.time_base));
                }
                match p.codec_type {
                    AVMEDIA_TYPE_VIDEO if video.is_none() && st.disposition & AV_DISPOSITION_ATTACHED_PIC as i32 == 0 && p.width > 0 => {
                        let rotation = rotation(p);
                        let sar = if st.sample_aspect_ratio.num > 0 { st.sample_aspect_ratio } else { p.sample_aspect_ratio };
                        let k = if sar.num > 0 && sar.den > 0 { q(sar) } else { 1.0 };
                        let (w, h) = (((p.width as f64 * k).round() as i32).max(2), p.height.max(2));
                        let (w, h) = if rotation % 180 == 0 { (w, h) } else { (h, w) };
                        let avg = q(st.avg_frame_rate);
                        let hz = if avg > 0.0 { avg } else { q(st.r_frame_rate) };
                        video = Some(VideoInfo { stream: st.index, w, h, fps: Fps::standard(hz), avg: hz, codec: codec_name(p.codec_id), rotation });
                    }
                    AVMEDIA_TYPE_AUDIO if p.sample_rate > 0 && p.ch_layout.nb_channels > 0 => audio.push(AudioInfo {
                        stream: st.index,
                        channels: p.ch_layout.nb_channels,
                        rate: p.sample_rate,
                        codec: codec_name(p.codec_id),
                        // «SoundHandle» и подобное пишет сама программа записи, это не название.
                        title: dict_get(st.metadata, "title")
                            .or_else(|| dict_get(st.metadata, "handler_name"))
                            .filter(|t| !t.to_lowercase().contains("handle") && !t.starts_with("Core Media")),
                    }),
                    _ => {}
                }
            }
        }
        if video.is_none() && audio.is_empty() {
            bail!("В файле нет ни видео, ни звука");
        }
        let total = unsafe { (*inp.0).duration };
        let dur = if total > 0 { to_t(total, AVRational { num: 1, den: 1_000_000 }) } else { longest };
        // Запись оборвалась (OBS в MKV после сбоя): длительности и таблицы переходов в файле нет,
        // но сами кадры целы. Читаем файл один раз и восстанавливаем и то и другое.
        let (dur, index) = if dur > 0 { (dur, vec![]) } else { rebuild(&inp)? };
        let file = File::new(path, inp, index)?;
        if let Some(v) = &mut video {
            // Рваные метки (10, 10, 30 мс) дают ложные 100 к/с: при высокой средней верим ей.
            let real = real_rate(&file, v.stream).unwrap_or(0.0);
            v.fps = Fps::standard(if v.avg >= 50.0 && real > v.avg * 1.35 { v.avg } else { real.max(v.avg) });
        }
        Ok(Media {
            id,
            path: path.to_owned(),
            name: path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            dur,
            bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            video,
            audio,
            file,
        })
    }
}

/// Настоящая частота по началу записи: если часть кадров пропущена, средняя занижена, и шаг по
/// кадрам перескакивал бы через некоторые из них.
fn real_rate(f: &std::sync::Arc<File>, stream: i32) -> Option<f64> {
    let mut c = Cursor::new(f, stream).ok()?;
    c.seek(0);
    let tb = c.tb;
    let mut t: Vec<T> = (0..400).map_while(|_| c.next_packet()).filter_map(|p| unsafe { ((*p.0).pts != NOPTS).then(|| to_t((*p.0).pts, tb)) }).collect();
    t.sort_unstable();
    let mut d: Vec<T> = t.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 0).collect();
    d.sort_unstable();
    let mid = *d.get(d.len() / 2)?;
    // Среднее по обычным промежуткам: в MKV метки округлены до миллисекунды.
    let near: Vec<T> = d.into_iter().filter(|x| *x * 2 > mid && *x * 2 < mid * 3).collect();
    let hz = crate::time::SEC as f64 * near.len() as f64 / near.iter().sum::<T>() as f64;
    (hz <= 250.0).then_some(hz)
}

pub type Index = Vec<(i32, i64, i64)>;
/// Полное чтение файла: длительность и ключевые кадры `(поток, смещение, метка)`.
fn rebuild(inp: &Input) -> Result<(T, Index)> {
    let start = inp.start();
    let mut end = 0;
    let p = Packet::new();
    unsafe {
        while av_read_frame(inp.0, p.0) >= 0 {
            let k = &*p.0;
            let tb = (*inp.streams()[k.stream_index as usize]).time_base;
            let ts = if k.pts != NOPTS { k.pts } else { k.dts };
            if ts != NOPTS {
                end = end.max(to_t(ts + k.duration.max(0), tb) - start);
            }
            av_packet_unref(p.0);
        }
        if end <= 0 {
            bail!("Не удалось определить длительность. Возможно, запись оборвалась и файл повреждён");
        }
        let mut index = vec![];
        for &s in inp.streams() {
            for i in 0..avformat_index_get_entries_count(s) {
                let e = avformat_index_get_entry(s, i);
                if !e.is_null() && (*e).flags() & AVINDEX_KEYFRAME as i32 != 0 {
                    index.push(((*s).index, (*e).pos, (*e).timestamp));
                }
            }
        }
        Ok((end, index))
    }
}

/// На сколько градусов по часовой стрелке надо повернуть кадр: 0, 90, 180, 270.
fn rotation(p: &AVCodecParameters) -> i32 {
    unsafe {
        let sd = av_packet_side_data_get(p.coded_side_data, p.nb_coded_side_data, AV_PKT_DATA_DISPLAYMATRIX);
        if sd.is_null() || (*sd).size < 36 {
            return 0;
        }
        let a = av_display_rotation_get((*sd).data as *const i32);
        if a.is_nan() { 0 } else { (((-a / 90.0).round() as i32) * 90).rem_euclid(360) }
    }
}
