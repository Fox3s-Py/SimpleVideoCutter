//! Исходный файл: что в нём есть.
use crate::demux::File;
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
                        video = Some(VideoInfo { stream: st.index, w, h, fps: Fps::standard(hz), codec: codec_name(p.codec_id), rotation });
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
        if dur <= 0 {
            bail!("Не удалось определить длительность. Возможно, запись оборвалась и файл повреждён");
        }
        Ok(Media {
            id,
            path: path.to_owned(),
            name: path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            dur,
            bytes: std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            video,
            audio,
            file: File::new(path, inp)?,
        })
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
