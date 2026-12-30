//! Кадры видео: последовательное чтение, точный переход к нужному кадру и кэш вокруг него.
use crate::demux::Cursor;
use crate::ff::*;
use crate::media::Media;
use crate::thumbs::Thumb;
use crate::time::{SEC, T, secs};
use anyhow::{Result, anyhow};
use ff_sys::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// Кадр показывается на отрезке `[pts, end)` времени файла. Всегда YUV420P, 8 бит, уже повёрнут.
#[derive(Clone)]
pub struct Frame {
    pub pts: T,
    pub end: T,
    pub av: Arc<AvFrame>,
}

impl Frame {
    /// Уменьшенная копия в RGBA.
    pub fn thumb(&self, h: i32) -> Result<Thumb> {
        let s = unsafe { &*self.av.0 };
        let w = ((s.width as i64 * h as i64 / s.height.max(1) as i64) as i32).clamp(2, 400);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        unsafe {
            let c = sws_getContext(s.width, s.height, s.format as AVPixelFormat, w, h, AV_PIX_FMT_RGBA, SWS_AREA as i32, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null());
            if c.is_null() {
                return Err(anyhow!("миниатюра"));
            }
            sws_setColorspaceDetails(c, sws_getCoefficients(matrix(s.colorspace as _, s.height)), is_full(&self.av) as i32, sws_getCoefficients(1), 1, 0, 1 << 16, 1 << 16);
            let sp = [s.data[0] as *const u8, s.data[1] as *const u8, s.data[2] as *const u8, std::ptr::null()];
            let dp = [rgba.as_mut_ptr()];
            sws_scale(c, sp.as_ptr(), s.linesize.as_ptr(), 0, s.height, [dp[0], std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()].as_ptr(), [w * 4, 0, 0, 0].as_ptr());
            sws_freeContext(c);
        }
        Ok(Thumb { w: w as usize, h: h as usize, rgba })
    }
}

/// Метки в MKV округлены до миллисекунды, поэтому «ровно этот кадр» ищем с допуском.
pub const TOL: T = SEC / 500;

pub struct VideoReader {
    cur: Cursor,
    dec: Codec,
    rotation: i32,
    held: Option<(T, T, AvFrame)>,
    /// Первый кадр после перехода в начало растягиваем до нуля: некоторые записи стартуют не с нуля.
    from_start: bool,
    /// После прыжка ждём ключевой кадр: в TS и битых файлах попадаем и в середину группы, а оттуда каша.
    need_key: bool,
    draining: bool,
    done: bool,
    scaler: Scaler,
    hdr: ToneMap,
}

impl VideoReader {
    pub fn new(m: &Media, threads: i32) -> Result<Self> {
        let v = m.video.as_ref().ok_or_else(|| anyhow!("В файле нет видео"))?;
        let dec = Codec::decoder(m.file.params(v.stream)?, threads)?;
        Ok(VideoReader {
            cur: Cursor::new(&m.file, v.stream)?,
            dec,
            rotation: v.rotation,
            held: None,
            from_start: true,
            need_key: false,
            draining: false,
            done: false,
            scaler: Scaler::default(),
            hdr: ToneMap::default(),
        })
    }
    /// Только ключевой кадр не позже `t`, без распаковки соседних: для миниатюр.
    pub fn keyframe(&mut self, t: T) -> Option<Frame> {
        self.cur.background = true;
        self.seek(t);
        for _ in 0..2000 {
            let p = self.cur.next()?;
            unsafe {
                if (*p.0).flags & AV_PKT_FLAG_KEY as i32 == 0 {
                    continue;
                }
                avcodec_send_packet(self.dec.0, p.0);
                avcodec_send_packet(self.dec.0, std::ptr::null());
                let f = AvFrame::new();
                let ok = avcodec_receive_frame(self.dec.0, f.0) >= 0;
                self.dec.flush();
                return if ok { self.finish(t, t, f).ok() } else { None };
            }
        }
        None
    }
    pub fn seek(&mut self, t: T) {
        self.cur.seek(t);
        self.dec.flush();
        self.held = None;
        self.from_start = t <= 0;
        self.need_key = t > 0;
        self.draining = false;
        self.done = false;
    }
    pub fn keyframe_before(&self, t: T) -> Option<T> {
        self.cur.keyframe_before(t)
    }

    /// Следующий кадр в порядке показа.
    pub fn next(&mut self) -> Result<Option<Frame>> {
        loop {
            if self.done {
                return self.held.take().map(|(p, d, f)| self.finish(p, p + d, f)).transpose();
            }
            let f = AvFrame::new();
            let r = unsafe { avcodec_receive_frame(self.dec.0, f.0) };
            if r >= 0 {
                let a = unsafe { &*f.0 };
                let ts = if a.best_effort_timestamp != NOPTS { a.best_effort_timestamp } else { a.pts };
                let dur = if a.duration > 0 { to_t(a.duration, self.cur.tb) } else { SEC / 30 };
                let mut pts = match (ts, &self.held) {
                    (NOPTS, Some(h)) => h.0 + h.1,
                    (NOPTS, None) => 0,
                    _ => to_t(ts, self.cur.tb) - self.cur.file.start,
                };
                if std::mem::take(&mut self.from_start) {
                    pts = pts.min(0);
                }
                if let Some((p, d, old)) = self.held.replace((pts, dur, f)) {
                    if pts <= p {
                        // Сбитая метка: новый кадр показываем сразу после старого.
                        self.held.as_mut().unwrap().0 = p + d;
                        return self.finish(p, p + d, old).map(Some);
                    }
                    return self.finish(p, pts, old).map(Some);
                }
            } else if r == AVERROR_EAGAIN && !self.draining {
                match self.cur.next() {
                    Some(p) if self.need_key && unsafe { (*p.0).flags } & AV_PKT_FLAG_KEY as i32 == 0 => {}
                    // Ошибку одного пакета не считаем фатальной: битые места в записях бывают.
                    Some(p) => unsafe {
                        self.need_key = false;
                        avcodec_send_packet(self.dec.0, p.0);
                    },
                    None => {
                        unsafe { avcodec_send_packet(self.dec.0, std::ptr::null()) };
                        self.draining = true;
                    }
                }
            } else {
                self.done = true;
            }
        }
    }

    fn finish(&mut self, pts: T, end: T, mut f: AvFrame) -> Result<Frame> {
        let hdr = matches!(unsafe { (*f.0).color_trc }, AVCOL_TRC_SMPTE2084 | AVCOL_TRC_ARIB_STD_B67);
        if hdr {
            f = self.hdr.run(&f)?;
        } else if !matches!(f.fmt(), AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P) {
            let d = AvFrame::video(f.w(), f.h(), AV_PIX_FMT_YUV420P)?;
            unsafe { ((*d.0).colorspace, (*d.0).color_range) = ((*f.0).colorspace, AVCOL_RANGE_MPEG) }
            self.scaler.run(&f, &d, (0, 0, f.w(), f.h()), SWS_BILINEAR as u32)?;
            f = d;
        }
        if self.rotation != 0 {
            f = rotate(&f, self.rotation)?;
        }
        Ok(Frame { pts, end, av: Arc::new(f) })
    }
}

fn rotate(s: &AvFrame, deg: i32) -> Result<AvFrame> {
    let (w, h) = ((s.w() & !1) as usize, (s.h() & !1) as usize);
    let (dw, dh) = if deg == 180 { (w, h) } else { (h, w) };
    let mut d = AvFrame::video(dw as i32, dh as i32, s.fmt())?;
    unsafe { ((*d.0).colorspace, (*d.0).color_range) = ((*s.0).colorspace, (*s.0).color_range) }
    for i in 0..3 {
        let k = if i == 0 { 1 } else { 2 };
        let (pw, ph, dw, dh) = (w / k, h / k, dw / k, dh / k);
        let (sp, sl) = s.plane(i, ph).ok_or_else(|| anyhow!("кадр в неожиданном формате"))?;
        let (dp, dl) = d.plane_mut(i, dh);
        for y in 0..dh {
            for x in 0..dw {
                let (sx, sy) = match deg {
                    90 => (y, ph - 1 - x),
                    180 => (pw - 1 - x, ph - 1 - y),
                    _ => (pw - 1 - y, x),
                };
                dp[y * dl + x] = sp[sy * sl + sx];
            }
        }
    }
    Ok(d)
}

/// Недавние кадры. Благодаря ему шаг назад на кадр мгновенный, хотя видео умеет играть только вперёд.
pub struct FrameCache {
    m: Mutex<CacheInner>,
    budget: usize,
}
#[derive(Default)]
struct CacheInner {
    map: BTreeMap<(u32, T), Frame>,
    bytes: usize,
}
impl FrameCache {
    pub fn new(budget: usize) -> Self {
        Self { m: Mutex::default(), budget }
    }
    pub fn get(&self, media: u32, t: T) -> Option<Frame> {
        let g = self.m.lock().unwrap();
        let (_, f) = g.map.range((media, T::MIN)..=(media, t + TOL)).next_back()?;
        (t + TOL < f.end).then(|| f.clone())
    }
    /// `focus` - куда сейчас смотрит пользователь: при нехватке места уходят самые далёкие от него кадры.
    fn put(&self, media: u32, f: &Frame, focus: T) {
        let size = |f: &Frame| (f.av.w() * f.av.h()) as usize * 3 / 2;
        let mut g = self.m.lock().unwrap();
        g.bytes += size(f);
        if let Some(old) = g.map.insert((media, f.pts), f.clone()) {
            g.bytes -= size(&old);
        }
        while g.bytes > self.budget && g.map.len() > 1 {
            let far = |k: &(u32, T)| if k.0 == media { (k.1 - focus).abs() } else { T::MAX };
            let (a, b) = (*g.map.keys().next().unwrap(), *g.map.keys().next_back().unwrap());
            let k = if far(&a) >= far(&b) { a } else { b };
            let old = g.map.remove(&k).unwrap();
            g.bytes -= size(&old);
        }
    }
    pub fn clear(&self) {
        *self.m.lock().unwrap() = CacheInner::default();
    }
}

/// Отвечает на вопрос «какой кадр виден в момент `t`» и сам решает, дочитать вперёд или прыгнуть.
pub struct FrameServer {
    media: Arc<Media>,
    r: VideoReader,
    last: Option<Frame>,
}
impl FrameServer {
    pub fn new(m: &Arc<Media>, threads: i32) -> Result<Self> {
        Ok(FrameServer { media: m.clone(), r: VideoReader::new(m, threads)?, last: None })
    }

    /// Возвращает кадр и признак, что он точный. Если `stop` сработал раньше, отдаёт ближайший из уже
    /// готовых: так при быстрой прокрутке картинка не замирает.
    pub fn frame_at(&mut self, t: T, cache: Option<&FrameCache>, stop: &dyn Fn() -> bool) -> Result<(Option<Frame>, bool)> {
        let t = t.max(0);
        if let Some(f) = cache.and_then(|c| c.get(self.media.id, t)) {
            return Ok((Some(f), true));
        }
        let forward = match &self.last {
            Some(l) if t + TOL >= l.pts => {
                if t + TOL < l.end {
                    return Ok((Some(l.clone()), true));
                }
                t - l.end < secs(0.3)
                    || match self.r.keyframe_before(t) {
                        Some(k) => k <= l.end,
                        None => t - l.end < secs(4.0),
                    }
            }
            _ => false,
        };
        if !forward {
            self.last = None;
            self.r.seek(t);
        }
        let mut back = SEC;
        let mut fresh = !forward;
        loop {
            match self.r.next()? {
                Some(f) => {
                    if fresh && f.pts > t + TOL {
                        // Ключевой кадр оказался позже нужного момента: отступаем раньше.
                        let to = t - back;
                        back *= 4;
                        self.r.seek(to);
                        continue;
                    }
                    fresh = false;
                    if let Some(c) = cache {
                        c.put(self.media.id, &f, t);
                    }
                    let hit = t + TOL < f.end;
                    self.last = Some(f);
                    if hit || stop() {
                        return Ok((self.last.clone(), hit));
                    }
                }
                None => {
                    // Дальше конца показываем последний кадр.
                    if let (Some(l), Some(c)) = (&mut self.last, cache) {
                        if t >= l.pts {
                            l.end = T::MAX / 2;
                            c.put(self.media.id, l, t);
                        }
                    }
                    if self.last.is_none() && t > 0 && back < 3600 * SEC {
                        let to = t - back;
                        back *= 4;
                        self.r.seek(to);
                        continue;
                    }
                    return Ok((self.last.clone(), true));
                }
            }
        }
    }
}
