//! Тонкие безопасные обёртки над FFmpeg: каждая владеет своим указателем и освобождает его.
use crate::time::{SEC, T};
use anyhow::{Result, bail};
use ff_sys::*;
use std::ffi::{CStr, CString, c_char};
use std::path::Path;
use std::ptr::null_mut;

pub fn init() {
    unsafe { av_log_set_level(AV_LOG_FATAL as i32) }
}

pub fn err(code: i32) -> String {
    let mut b = [0 as c_char; 128];
    unsafe {
        av_strerror(code, b.as_mut_ptr(), b.len() as _);
        CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned()
    }
}
/// Превращает отрицательный код FFmpeg в ошибку с пояснением.
pub fn ck(code: i32, what: &str) -> Result<i32> {
    if code < 0 { bail!("{what}: {}", err(code)) } else { Ok(code) }
}
pub fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}
pub fn path_c(p: &Path) -> CString {
    cstr(&p.to_string_lossy())
}

pub fn q(r: AVRational) -> f64 {
    if r.den == 0 { 0.0 } else { r.num as f64 / r.den as f64 }
}
/// Метка времени потока в тики.
pub fn to_t(v: i64, tb: AVRational) -> T {
    (v as i128 * tb.num as i128 * SEC as i128 / tb.den.max(1) as i128) as T
}
/// Тики в метку времени потока (округление вниз).
pub fn from_t(t: T, tb: AVRational) -> i64 {
    (t as i128 * tb.den as i128).div_euclid(tb.num.max(1) as i128 * SEC as i128) as i64
}

pub struct Packet(pub *mut AVPacket);
unsafe impl Send for Packet {}
impl Packet {
    pub fn new() -> Self {
        Packet(unsafe { av_packet_alloc() })
    }
}
impl Default for Packet {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for Packet {
    fn drop(&mut self) {
        unsafe { av_packet_free(&mut self.0) }
    }
}

/// Кадр изображения или звука. После создания не меняется, поэтому его можно делить между потоками.
pub struct AvFrame(pub *mut AVFrame);
unsafe impl Send for AvFrame {}
unsafe impl Sync for AvFrame {}
impl AvFrame {
    pub fn new() -> Self {
        AvFrame(unsafe { av_frame_alloc() })
    }
    pub fn video(w: i32, h: i32, fmt: AVPixelFormat) -> Result<Self> {
        let f = Self::new();
        unsafe {
            (*f.0).width = w;
            (*f.0).height = h;
            (*f.0).format = fmt;
            ck(av_frame_get_buffer(f.0, 0), "память кадра")?;
        }
        Ok(f)
    }
    pub fn w(&self) -> i32 {
        unsafe { (*self.0).width }
    }
    pub fn h(&self) -> i32 {
        unsafe { (*self.0).height }
    }
    pub fn fmt(&self) -> AVPixelFormat {
        unsafe { (*self.0).format as AVPixelFormat }
    }
    pub fn colorspace(&self) -> i32 {
        unsafe { (*self.0).colorspace as i32 }
    }
    /// Плоскость целиком и её шаг. `None` для перевёрнутых кадров с отрицательным шагом.
    pub fn plane(&self, i: usize, rows: usize) -> Option<(&[u8], usize)> {
        unsafe {
            let (p, l) = ((*self.0).data[i], (*self.0).linesize[i]);
            if p.is_null() || l <= 0 { None } else { Some((std::slice::from_raw_parts(p, l as usize * rows), l as usize)) }
        }
    }
    /// Только для кадра, который ещё никому не отдан.
    #[allow(clippy::mut_from_ref)]
    pub fn plane_mut(&mut self, i: usize, rows: usize) -> (&mut [u8], usize) {
        unsafe {
            let l = (*self.0).linesize[i] as usize;
            (std::slice::from_raw_parts_mut((*self.0).data[i], l * rows), l)
        }
    }
}
impl Default for AvFrame {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for AvFrame {
    fn drop(&mut self) {
        unsafe { av_frame_free(&mut self.0) }
    }
}

pub struct Input(pub *mut AVFormatContext);
unsafe impl Send for Input {}
impl Input {
    pub fn open(path: &Path) -> Result<Self> {
        unsafe {
            let mut c = null_mut();
            let r = avformat_open_input(&mut c, path_c(path).as_ptr(), std::ptr::null(), null_mut());
            if r == AVERROR_INVALIDDATA {
                bail!("это не видео и не звук, либо файл повреждён");
            }
            ck(r, "Не удалось открыть файл")?;
            let me = Input(c);
            ck(avformat_find_stream_info(c, null_mut()), "Не удалось прочитать файл")?;
            Ok(me)
        }
    }
    pub fn streams(&self) -> &[*mut AVStream] {
        unsafe {
            if (*self.0).nb_streams == 0 { &[] } else { std::slice::from_raw_parts((*self.0).streams, (*self.0).nb_streams as usize) }
        }
    }
    /// Читать только один поток: остальные демультиплексор пропускает, не поднимая с диска.
    pub fn only(&self, stream: i32) {
        for s in self.streams() {
            unsafe { (**s).discard = if (**s).index == stream { AVDISCARD_DEFAULT } else { AVDISCARD_ALL } }
        }
    }
    pub fn format_name(&self) -> String {
        unsafe { CStr::from_ptr((*(*self.0).iformat).name).to_string_lossy().into_owned() }
    }
    pub fn start(&self) -> T {
        unsafe {
            let s = (*self.0).start_time;
            if s == NOPTS { 0 } else { to_t(s, AVRational { num: 1, den: 1_000_000 }) }
        }
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        unsafe { avformat_close_input(&mut self.0) }
    }
}

pub struct Codec(pub *mut AVCodecContext);
unsafe impl Send for Codec {}
impl Codec {
    pub fn decoder(par: &Params, threads: i32) -> Result<Self> {
        unsafe {
            let id = (*par.0).codec_id;
            let d = avcodec_find_decoder(id);
            if d.is_null() {
                bail!("Нет декодера для формата {}", codec_name(id));
            }
            let me = Codec(avcodec_alloc_context3(d));
            ck(avcodec_parameters_to_context(me.0, par.0), "параметры декодера")?;
            (*me.0).thread_count = threads;
            (*me.0).pkt_timebase = par.1;
            ck(avcodec_open2(me.0, d, null_mut()), "Не удалось запустить декодер")?;
            Ok(me)
        }
    }
    pub fn flush(&self) {
        unsafe { avcodec_flush_buffers(self.0) }
    }
}
impl Drop for Codec {
    fn drop(&mut self) {
        unsafe { avcodec_free_context(&mut self.0) }
    }
}

pub fn codec_name(id: AVCodecID) -> String {
    unsafe { CStr::from_ptr(avcodec_get_name(id)).to_string_lossy().into_owned() }
}

/// Своя копия параметров потока, чтобы декодер не зависел от открытого файла.
pub struct Params(pub *mut AVCodecParameters, pub AVRational);
unsafe impl Send for Params {}
unsafe impl Sync for Params {}
impl Params {
    /// # Safety
    /// `s` - поток открытого файла.
    pub unsafe fn of(s: *mut AVStream) -> Result<Self> {
        unsafe {
            let p = Params(avcodec_parameters_alloc(), (*s).time_base);
            ck(avcodec_parameters_copy(p.0, (*s).codecpar), "параметры потока")?;
            Ok(p)
        }
    }
}
impl Drop for Params {
    fn drop(&mut self) {
        unsafe { avcodec_parameters_free(&mut self.0) }
    }
}

/// # Safety
/// `d` - словарь открытого файла или ноль.
pub unsafe fn dict_get(d: *mut AVDictionary, key: &str) -> Option<String> {
    unsafe {
        let e = av_dict_get(d, cstr(key).as_ptr(), std::ptr::null(), 0);
        if e.is_null() { None } else { Some(CStr::from_ptr((*e).value).to_string_lossy().into_owned()).filter(|s| !s.is_empty()) }
    }
}

/// Масштабирование и смена формата пикселей. Пересоздаётся сам при смене размеров.
pub struct Scaler {
    ctx: *mut SwsContext,
    key: [i32; 8],
}
unsafe impl Send for Scaler {}
impl Default for Scaler {
    fn default() -> Self {
        Self { ctx: null_mut(), key: [0; 8] }
    }
}
impl Scaler {
    /// Вписывает `src` в прямоугольник `(x, y, w, h)` кадра `dst` (YUV420P, ТВ-диапазон).
    pub fn run(&mut self, src: &AvFrame, dst: &AvFrame, rect: (i32, i32, i32, i32), flags: u32) -> Result<()> {
        unsafe {
            let (s, d) = (&*src.0, &*dst.0);
            let (x, y, w, h) = rect;
            let full = is_full(src);
            let sm = matrix(s.colorspace as _, s.height);
            let dm = matrix(d.colorspace as _, d.height);
            let key = [s.width, s.height, s.format, w, h, full as i32, sm * 16 + dm, flags as i32];
            if self.key != key || self.ctx.is_null() {
                sws_freeContext(self.ctx);
                self.ctx = sws_alloc_context();
                let c = &mut *self.ctx;
                (c.src_w, c.src_h, c.src_format) = (s.width, s.height, s.format);
                (c.dst_w, c.dst_h, c.dst_format) = (w, h, d.format);
                c.flags = flags;
                c.threads = 4;
                ck(sws_init_context(self.ctx, null_mut(), null_mut()), "масштабирование")?;
                // Диапазон и матрицу задаём явно, иначе цвета «плывут».
                sws_setColorspaceDetails(self.ctx, sws_getCoefficients(sm), full as i32, sws_getCoefficients(dm), 0, 0, 1 << 16, 1 << 16);
                self.key = key;
            }
            let sp = [s.data[0] as *const u8, s.data[1] as *const u8, s.data[2] as *const u8, s.data[3] as *const u8];
            let sl = [s.linesize[0], s.linesize[1], s.linesize[2], s.linesize[3]];
            let ls = |i: usize| d.linesize[i];
            let dp = [
                d.data[0].offset((y * ls(0) + x) as isize),
                d.data[1].offset((y / 2 * ls(1) + x / 2) as isize),
                d.data[2].offset((y / 2 * ls(2) + x / 2) as isize),
                null_mut(),
            ];
            let dl = [ls(0), ls(1), ls(2), 0];
            ck(sws_scale(self.ctx, sp.as_ptr(), sl.as_ptr(), 0, s.height, dp.as_ptr(), dl.as_ptr()), "масштабирование")?;
            Ok(())
        }
    }
}
impl Drop for Scaler {
    fn drop(&mut self) {
        unsafe { sws_freeContext(self.ctx) }
    }
}

/// Яркость, до которой растягиваем светлое при переводе HDR, в нитах.
const HDR_PEAK: i32 = 600;

/// HDR в обычный диапазон: без этого запись выглядит серой и блёклой.
pub struct ToneMap(*mut SwsContext);
unsafe impl Send for ToneMap {}
impl Default for ToneMap {
    fn default() -> Self {
        ToneMap(null_mut())
    }
}
impl ToneMap {
    pub fn run(&mut self, src: &AvFrame) -> Result<AvFrame> {
        unsafe {
            if self.0.is_null() {
                self.0 = sws_alloc_context();
                (*self.0).flags = SWS_BILINEAR;
                (*self.0).threads = 0;
                (*self.0).intent = SWS_INTENT_PERCEPTUAL as i32;
            }
            let d = AvFrame::video(src.w(), src.h(), AV_PIX_FMT_YUV420P)?;
            let o = &mut *d.0;
            (o.color_range, o.colorspace, o.color_primaries, o.color_trc) = (AVCOL_RANGE_MPEG, AVCOL_SPC_BT709, AVCOL_PRI_BT709, AVCOL_TRC_BT709);
            // Без сведений о яркости преобразователь рассчитывает на 10 000 нит, и картинка выходит тёмной.
            // Обычная белая яркость в HDR-играх около 200 нит, выше 600 только вспышки.
            av_frame_remove_side_data(src.0, AV_FRAME_DATA_MASTERING_DISPLAY_METADATA);
            let m = av_mastering_display_metadata_create_side_data(src.0);
            if !m.is_null() {
                (*m).has_luminance = 1;
                (*m).min_luminance = AVRational { num: 1, den: 1000 };
                (*m).max_luminance = AVRational { num: HDR_PEAK, den: 1 };
            }
            ck(sws_scale_frame(self.0, d.0, src.0), "перевод HDR")?;
            Ok(d)
        }
    }
}
impl Drop for ToneMap {
    fn drop(&mut self) {
        unsafe { sws_free_context(&mut self.0) }
    }
}

/// Полный диапазон яркости (0-255) вместо обычного для видео 16-235.
pub fn is_full(f: &AvFrame) -> bool {
    unsafe { (*f.0).color_range == AVCOL_RANGE_JPEG || matches!(f.fmt(), AV_PIX_FMT_YUVJ420P | AV_PIX_FMT_YUVJ422P | AV_PIX_FMT_YUVJ444P) }
}

/// Матрица цвета (номера swscale): если в файле не указана, решает высота кадра, как у всех плееров.
pub fn matrix(cs: i32, h: i32) -> i32 {
    match cs as AVColorSpace {
        AVCOL_SPC_BT709 => 1,
        AVCOL_SPC_BT470BG | AVCOL_SPC_SMPTE170M => 5,
        AVCOL_SPC_BT2020_NCL | AVCOL_SPC_BT2020_CL => 9,
        _ => {
            if h >= 720 {
                1
            } else {
                5
            }
        }
    }
}
