//! Звук одного потока файла: точное чтение с любого места, всегда 48 кГц, стерео, f32.
use crate::demux::Cursor;
use crate::ff::*;
use crate::media::Media;
use crate::time::{RATE, SMP, T};
use anyhow::{Result, bail};
use ff_sys::*;
use std::collections::VecDeque;
use std::ptr::{null, null_mut};
use std::sync::{Arc, Condvar, Mutex};

pub struct AudioReader {
    cur: Cursor,
    dec: Codec,
    swr: *mut SwrContext,
    /// Формат, под который настроен `swr`: частота, формат отсчёта, каналы.
    key: (i32, i32, i32),
    /// Готовые отсчёты (Л, П, Л, П...), первый из них имеет номер `pos`.
    buf: Vec<f32>,
    pos: i64,
    /// Всё от `floor` до `pos` уже проверено: там тишина.
    floor: i64,
    synced: bool,
    /// Сколько кусков без метки пропущено после перехода.
    unknown: u8,
    draining: bool,
    eof: bool,
}
unsafe impl Send for AudioReader {}

impl AudioReader {
    pub fn new(m: &Media, stream: i32) -> Result<Self> {
        Ok(AudioReader {
            cur: Cursor::new(&m.file, stream)?,
            dec: Codec::decoder(m.file.params(stream)?, 1)?,
            swr: null_mut(),
            key: (0, 0, 0),
            buf: vec![],
            pos: 0,
            floor: i64::MAX,
            synced: false,
            unknown: 0,
            draining: false,
            eof: false,
        })
    }
    /// Для фонового чтения подряд: реже отбирать файл у воспроизведения.
    pub fn bulk(mut self) -> Self {
        self.cur.batch = 600;
        self.cur.background = true;
        self
    }
    pub fn worst_skip(&self) -> usize {
        self.cur.worst_skip
    }
    fn end(&self) -> i64 {
        self.pos + self.buf.len() as i64 / 2
    }
    fn seek(&mut self, at: i64) {
        // Небольшой разбег: кодекам звука нужны предыдущие кадры, чтобы не щёлкнуть.
        self.cur.seek((at - RATE / 5) * SMP);
        self.dec.flush();
        self.free_swr();
        self.buf.clear();
        self.pos = at;
        self.floor = at;
        (self.synced, self.draining, self.eof) = (false, false, false);
        self.unknown = 0;
    }

    /// Заполняет `out` отсчётами начиная с номера `at`. Где звука нет, там тишина.
    pub fn read(&mut self, at: i64, out: &mut [f32]) {
        let n = out.len() as i64 / 2;
        if at < self.floor || at > self.end() + RATE {
            self.seek(at);
        }
        while self.end() < at + n && !self.eof {
            match self.more((at + n) * SMP) {
                Ok(true) => {}
                Ok(false) => {
                    // Здесь звука нет: считаем этот отрезок тишиной и не ищем его снова.
                    if self.end() < at + n {
                        self.buf.resize((at + n - self.pos).max(0) as usize * 2, 0.0);
                    }
                }
                Err(_) => self.eof = true,
            }
            // Разбег и пропущенное не копим.
            let extra = (at - self.pos).clamp(0, self.buf.len() as i64 / 2);
            self.buf.drain(..extra as usize * 2);
            self.pos += extra;
        }
        out.fill(0.0);
        let (a, b) = (at.max(self.pos), (at + n).min(self.end()));
        if a < b {
            let src = &self.buf[(a - self.pos) as usize * 2..(b - self.pos) as usize * 2];
            out[(a - at) as usize * 2..(b - at) as usize * 2].copy_from_slice(src);
        }
        let used = (at + n - self.pos).clamp(0, self.buf.len() as i64 / 2);
        self.buf.drain(..used as usize * 2);
        self.pos += used;
        self.floor = at + n;
    }

    /// `false` - до времени `until` звука в файле нет.
    fn more(&mut self, until: T) -> Result<bool> {
        let f = AvFrame::new();
        loop {
            let r = unsafe { avcodec_receive_frame(self.dec.0, f.0) };
            if r >= 0 {
                return self.push(&f).map(|_| true);
            }
            if r != AVERROR_EAGAIN || self.draining {
                self.eof = true;
                return Ok(true);
            }
            let Ok(p) = self.cur.next_until(until) else { return Ok(false) };
            match p {
                Some(p) => unsafe {
                    avcodec_send_packet(self.dec.0, p.0);
                },
                None => {
                    unsafe { avcodec_send_packet(self.dec.0, null()) };
                    self.draining = true;
                }
            }
        }
    }

    fn push(&mut self, f: &AvFrame) -> Result<()> {
        unsafe {
            let a = &*f.0;
            // Кусок без метки сразу после перехода - разгон кодека, где его место, неизвестно. Если меток
            // нет и дальше, значит, их нет во всём файле, и читаем подряд.
            if !self.synced && a.best_effort_timestamp == NOPTS && a.pts == NOPTS && self.unknown < 8 {
                self.unknown += 1;
                return Ok(());
            }
            let ch = a.ch_layout.nb_channels;
            let key = (a.sample_rate, a.format, ch);
            if self.swr.is_null() || self.key != key {
                self.free_swr();
                let mut inp: AVChannelLayout = std::mem::zeroed();
                if a.ch_layout.order == AV_CHANNEL_ORDER_UNSPEC { av_channel_layout_default(&mut inp, ch) } else { ck(av_channel_layout_copy(&mut inp, &a.ch_layout), "каналы")?; }
                let mut out: AVChannelLayout = std::mem::zeroed();
                // Моно размножаем сами: библиотека при этом делает звук тише на 3 дБ.
                av_channel_layout_default(&mut out, if ch == 1 { 1 } else { 2 });
                ck(swr_alloc_set_opts2(&mut self.swr, &out, AV_SAMPLE_FMT_FLT, RATE as i32, &inp, a.format as AVSampleFormat, a.sample_rate, 0, null_mut()), "преобразование звука")?;
                ck(swr_init(self.swr), "преобразование звука")?;
                self.key = key;
            }
            // Сколько отсчётов из начала этого куска уже в прошлом.
            let mut late = 0;
            let ts = if a.best_effort_timestamp != NOPTS { a.best_effort_timestamp } else { a.pts };
            if ts != NOPTS {
                let p = (to_t(ts, self.cur.tb) - self.cur.file.start + SMP / 2).div_euclid(SMP);
                let want = self.end() + swr_get_delay(self.swr, RATE);
                if !self.synced {
                    self.buf.clear();
                    self.pos = p;
                    self.synced = true;
                } else if p > want + RATE / 50 {
                    // Дыра в записи: заполняем тишиной, чтобы звук не уехал от картинки.
                    let gap = p - want;
                    if gap > RATE * 30 {
                        self.buf.clear();
                        self.pos = p;
                    } else {
                        self.buf.resize(self.buf.len() + gap as usize * 2, 0.0);
                    }
                } else if p < want - RATE / 50 {
                    let cut = ((want - p) as usize * 2).min(self.buf.len());
                    self.buf.truncate(self.buf.len() - cut);
                    late = (want - p) as usize - cut / 2;
                }
            }
            let max = swr_get_out_samples(self.swr, a.nb_samples);
            if max < 0 {
                bail!("преобразование звука");
            }
            let k = if ch == 1 { 1 } else { 2 };
            let old = self.buf.len();
            let mut tmp = vec![0f32; max as usize * k];
            let mut op = tmp.as_mut_ptr() as *mut u8;
            let got = ck(swr_convert(self.swr, &mut op, max, a.extended_data as *mut *const u8, a.nb_samples), "преобразование звука")? as usize;
            if k == 1 {
                self.buf.extend(tmp[..got].iter().flat_map(|&s| [s, s]));
            } else {
                self.buf.extend_from_slice(&tmp[..got * 2]);
            }
            // Пакет пришёл слишком поздно: его время уже отыграно, и вставлять его сюда нельзя.
            self.buf.drain(old..old + (late * 2).min(self.buf.len() - old));
            Ok(())
        }
    }
    fn free_swr(&mut self) {
        unsafe { swr_free(&mut self.swr) }
    }
}
impl Drop for AudioReader {
    fn drop(&mut self) {
        self.free_swr()
    }
}

/// То же чтение, но с запасом в две секунды, который пополняет отдельный поток. Задержка диска не
/// долетает до звуковой карты. Эффекты и громкость накладываются позже, поэтому ползунки отзываются сразу.
pub struct Ahead(Arc<(Mutex<Store>, Condvar)>);
struct Store {
    /// Номер первого отсчёта в `buf`.
    pos: i64,
    buf: VecDeque<f32>,
    /// Растёт при переходе: по нему поток узнаёт, что начатое чтение уже не нужно.
    jump: u64,
    dead: bool,
    quit: bool,
}
const STORE: usize = 2 * RATE as usize * 2;

impl Ahead {
    pub fn new(m: Arc<Media>, stream: i32, at: i64) -> Self {
        let s = Arc::new((Mutex::new(Store { pos: at, buf: VecDeque::new(), jump: 0, dead: false, quit: false }), Condvar::new()));
        let a = s.clone();
        std::thread::Builder::new().name("audio-read".into()).spawn(move || Self::work(a, m, stream)).unwrap();
        Ahead(s)
    }
    fn work(s: Arc<(Mutex<Store>, Condvar)>, m: Arc<Media>, stream: i32) {
        let mut r = match AudioReader::new(&m, stream) {
            Ok(r) => r,
            Err(_) => {
                s.0.lock().unwrap().dead = true;
                s.1.notify_all();
                return;
            }
        };
        let mut tmp = vec![0f32; RATE as usize / 20 * 2];
        loop {
            let (at, jump) = {
                let mut g = s.0.lock().unwrap();
                while g.buf.len() >= STORE && !g.quit {
                    g = s.1.wait(g).unwrap();
                }
                if g.quit {
                    return;
                }
                (g.pos + g.buf.len() as i64 / 2, g.jump)
            };
            r.read(at, &mut tmp);
            let mut g = s.0.lock().unwrap();
            if g.jump == jump {
                g.buf.extend(&tmp);
                s.1.notify_all();
            }
        }
    }
    pub fn read(&mut self, at: i64, out: &mut [f32]) {
        let mut g = self.0.0.lock().unwrap();
        // Небольшой пропуск вперёд берём из запаса, остальное - переход.
        let skip = (at - g.pos) * 2;
        if skip < 0 || skip as usize > g.buf.len() {
            g.pos = at;
            g.buf.clear();
            g.jump += 1;
        } else {
            g.buf.drain(..skip as usize);
            g.pos = at;
        }
        self.0.1.notify_all();
        while g.buf.len() < out.len() && !g.dead {
            g = self.0.1.wait(g).unwrap();
        }
        if g.dead {
            return out.fill(0.0);
        }
        let n = out.len();
        for (o, s) in out.iter_mut().zip(g.buf.drain(..n)) {
            *o = s;
        }
        g.pos += n as i64 / 2;
        self.0.1.notify_all();
    }
}
impl Drop for Ahead {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().quit = true;
        self.0.1.notify_all();
    }
}

/// Отсчёт, в который попадает время.
pub fn sample_of(t: T) -> i64 {
    t.div_euclid(SMP)
}
