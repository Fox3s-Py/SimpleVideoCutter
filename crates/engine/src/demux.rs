//! Чтение пакетов из файла.
//!
//! У MP4 длиной в сутки одна только таблица кадров занимает сотни мегабайт. Плееру, волне,
//! миниатюрам и каждой звуковой дорожке нужно своё место в файле, но открывать файл на каждого
//! значит держать эту таблицу в памяти по нескольку раз и ждать её загрузки. Поэтому MP4 открыт
//! один раз, а «курсоры» по очереди переставляют общий указатель: по готовой таблице это мгновенно.
//! Для MKV и остальных всё наоборот: открыть файл дёшево, а перестановка дорогая, и у каждого
//! курсора свой.
use crate::ff::*;
use crate::time::{SEC, T};
use anyhow::{Result, anyhow};
use ff_sys::*;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub struct File {
    pub path: PathBuf,
    pub start: T,
    params: Vec<Option<Params>>,
    /// Поток видео: в MKV таблица переходов есть только у него.
    video: Option<i32>,
    shared: Option<Mutex<Shared>>,
    /// Сколько читателей ждут файл прямо сейчас: фоновое чтение при этом сразу его отпускает.
    waiting: AtomicUsize,
    /// Восстановленная таблица ключевых кадров для оборванных записей.
    index: crate::media::Index,
}
struct Shared {
    inp: Input,
    owner: u64,
}

impl File {
    pub fn new(path: &Path, inp: Input, index: crate::media::Index) -> Result<Arc<Self>> {
        let params = inp.streams().iter().map(|s| unsafe { Params::of(*s) }.ok()).collect();
        // MKV и TS начинаются с разгонного кусочка AAC до нуля (-21 мс). Отсчёт ведём от настоящего нуля,
        // иначе видео и звук вместе съезжают на долю кадра относительно сетки.
        let start = if inp.start() > -SEC / 5 { inp.start().max(0) } else { inp.start() };
        let video = inp.streams().iter().find(|s| unsafe { (*(***s).codecpar).codec_type == AVMEDIA_TYPE_VIDEO && (***s).disposition & AV_DISPOSITION_ATTACHED_PIC as i32 == 0 }).map(|s| unsafe { (**s).index });
        let shared = (index.is_empty() && inp.format_name().contains("mp4") && index_complete(&inp)).then(|| Mutex::new(Shared { inp, owner: 0 }));
        Ok(Arc::new(File { path: path.to_owned(), start, params, video, shared, waiting: AtomicUsize::new(0), index }))
    }
    pub fn params(&self, stream: i32) -> Result<&Params> {
        self.params.get(stream as usize).and_then(|p| p.as_ref()).ok_or_else(|| anyhow!("В файле нет потока {stream}"))
    }
    /// Для проверок: занять файл на время, как это делает медленный диск при фоновом чтении.
    #[doc(hidden)]
    pub fn stall(&self, d: std::time::Duration) {
        if let Some(m) = &self.shared {
            let _g = m.lock().unwrap();
            std::thread::sleep(d);
        }
    }
    pub fn is_shared(&self) -> bool {
        self.shared.is_some()
    }
}

/// Таблица есть целиком (обычный MP4), а не дописывается по ходу чтения (фрагментированный).
fn index_complete(inp: &Input) -> bool {
    unsafe {
        let total = (*inp.0).duration;
        if total <= 0 {
            return false;
        }
        inp.streams().iter().any(|&s| {
            let n = avformat_index_get_entries_count(s);
            if n == 0 {
                return false;
            }
            let e = avformat_index_get_entry(s, n - 1);
            !e.is_null() && av_rescale_q((*e).timestamp, (*s).time_base, AVRational { num: 1, den: 1_000_000 }) > total - total / 10 - 2_000_000
        })
    }
}

static NEXT: AtomicU64 = AtomicU64::new(1);

/// Место чтения одного потока.
pub struct Cursor {
    pub file: Arc<File>,
    pub stream: i32,
    pub tb: AVRational,
    id: u64,
    own: Option<Input>,
    q: VecDeque<Packet>,
    /// dts и смещение последнего прочитанного пакета: отсюда продолжаем, если указатель увели.
    last: Option<(i64, i64)>,
    seek_to: Option<i64>,
    eof: bool,
    /// Дальше этого времени искать пакеты не нужно: см. `next_until`.
    limit: Option<T>,
    /// Самое большое число чужих пакетов, прочитанных за один раз: по нему тест видит лишнее чтение.
    pub worst_skip: usize,
    /// Сколько пакетов брать за раз. Передача указателя другому курсору на суточном MP4 стоит
    /// несколько миллисекунд, поэтому фоновому чтению подряд выгодны большие порции.
    pub batch: usize,
    /// Фоновое чтение (волна, миниатюры): уступает файл воспроизведению.
    pub background: bool,
}

impl Cursor {
    pub fn new(file: &Arc<File>, stream: i32) -> Result<Self> {
        let tb = file.params(stream)?.1;
        let own = if file.is_shared() {
            None
        } else {
            let i = Self::reopen(&file.path, file.params.len())?;
            i.only(stream);
            unsafe {
                // Видео видим и при чтении звука: по нему понятно, что звук кончился раньше.
                if let Some(v) = file.video {
                    (*i.streams()[v as usize]).discard = AVDISCARD_DEFAULT;
                }
                for (s, pos, ts) in &file.index {
                    if let Some(st) = i.streams().get(*s as usize) {
                        av_add_index_entry(*st, *pos, *ts, 0, 0, AVINDEX_KEYFRAME as i32);
                    }
                }
            }
            Some(i)
        };
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        Ok(Cursor { file: file.clone(), stream, tb, id, own, q: VecDeque::new(), last: None, seek_to: None, eof: false, limit: None, worst_skip: 0, batch: 48, background: false })
    }

    /// Повторное открытие без долгого анализа, если состав потоков виден сразу.
    fn reopen(path: &Path, streams: usize) -> Result<Input> {
        unsafe {
            let mut c = std::ptr::null_mut();
            ck(avformat_open_input(&mut c, path_c(path).as_ptr(), std::ptr::null(), std::ptr::null_mut()), "Не удалось открыть файл")?;
            let i = Input(c);
            if (*c).nb_streams as usize != streams {
                ck(avformat_find_stream_info(c, std::ptr::null_mut()), "Не удалось прочитать файл")?;
            }
            Ok(i)
        }
    }

    /// Встать на ключевой кадр не позже `t`.
    pub fn seek(&mut self, t: T) {
        self.q.clear();
        self.last = None;
        self.eof = false;
        self.seek_to = Some(from_t(t + self.file.start, self.tb));
    }

    /// Начало ближайшего ключевого кадра не позже `t`, если таблица это знает.
    pub fn keyframe_before(&self, t: T) -> Option<T> {
        let ts = from_t(t + self.file.start, self.tb);
        let f = |i: &Input| unsafe {
            let s = i.streams()[self.stream as usize];
            let n = av_index_search_timestamp(s, ts, AVSEEK_FLAG_BACKWARD as i32);
            if n < 0 {
                return None;
            }
            let e = avformat_index_get_entry(s, n);
            if e.is_null() { None } else { Some(to_t((*e).timestamp, self.tb) - self.file.start) }
        };
        match (&self.own, &self.file.shared) {
            (Some(i), _) => f(i),
            (None, Some(m)) => f(&m.lock().unwrap().inp),
            _ => None,
        }
    }

    pub fn next_packet(&mut self) -> Option<Packet> {
        if self.q.is_empty() && !self.eof {
            self.fill();
        }
        self.q.pop_front()
    }

    /// Как `next_packet`, но не ищет дальше `t`. Если дорожка звука кончилась раньше видео, иначе пришлось бы
    /// дочитать до конца весь многогигабайтный файл. `Err` - до `t` пакетов нет, но файл не кончился.
    #[allow(clippy::result_unit_err)]
    pub fn next_until(&mut self, t: T) -> Result<Option<Packet>, ()> {
        self.limit = Some(t);
        let p = self.next_packet();
        self.limit = None;
        if p.is_none() && !self.eof { Err(()) } else { Ok(p) }
    }

    fn fill(&mut self) {
        let file = self.file.clone();
        let mut guard;
        let (inp, moved) = match (&self.own, &file.shared) {
            (Some(i), _) => (i.0, false),
            (None, Some(m)) => {
                if self.background {
                    while file.waiting.load(Ordering::SeqCst) > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    guard = m.lock().unwrap();
                } else {
                    file.waiting.fetch_add(1, Ordering::SeqCst);
                    guard = m.lock().unwrap();
                    file.waiting.fetch_sub(1, Ordering::SeqCst);
                }
                let moved = guard.owner != self.id;
                if moved {
                    guard.inp.only(self.stream);
                    guard.owner = self.id;
                }
                (guard.inp.0, moved)
            }
            _ => unreachable!(),
        };
        unsafe {
            let mut skip = None;
            if let Some(ts) = self.seek_to.take() {
                // Без общей таблицы звук ищем по видео, иначе демультиплексор читает файл подряд.
                let by_video = file.video.filter(|v| self.own.is_some() && *v != self.stream).is_some_and(|v| {
                    let vts = av_rescale_q(ts, self.tb, (**(*inp).streams.offset(v as isize)).time_base);
                    av_seek_frame(inp, v, vts, AVSEEK_FLAG_BACKWARD as i32) >= 0
                });
                if !by_video && av_seek_frame(inp, self.stream, ts, AVSEEK_FLAG_BACKWARD as i32) < 0 {
                    // Раньше первого пакета: у AAC и видео с B-кадрами он стоит до нуля, и терять его нельзя.
                    let s = *(*inp).streams.offset(self.stream as isize);
                    let first = avformat_index_get_entry(s, 0);
                    if first.is_null() || av_seek_frame(inp, self.stream, (*first).timestamp, (AVSEEK_FLAG_BACKWARD | AVSEEK_FLAG_ANY) as i32) < 0 {
                        avformat_seek_file(inp, self.stream, i64::MIN, ts, i64::MAX, 0);
                    }
                }
            } else if moved {
                let ts = self.last.map_or(i64::MIN / 2, |l| l.0);
                if av_seek_frame(inp, self.stream, ts, (AVSEEK_FLAG_BACKWARD | AVSEEK_FLAG_ANY) as i32) < 0 {
                    av_seek_frame(inp, self.stream, 0, AVSEEK_FLAG_BACKWARD as i32);
                }
                skip = self.last;
            }
            let mut foreign = 0;
            while self.q.len() < self.batch {
                if self.background && !self.q.is_empty() && file.waiting.load(Ordering::Relaxed) > 0 {
                    break;
                }
                let p = Packet::new();
                let r = av_read_frame(inp, p.0);
                if r < 0 {
                    // Повреждённый кусок пропускаем, конец файла запоминаем.
                    if r == AVERROR_EAGAIN || (r == AVERROR_INVALIDDATA && avio_feof((*inp).pb) == 0) {
                        continue;
                    }
                    self.eof = true;
                    break;
                }
                let k = &*p.0;
                if k.stream_index != self.stream {
                    foreign += 1;
                    self.worst_skip = self.worst_skip.max(foreign);
                    // dts в MKV часто неизвестен, пока файл не разобран целиком.
                    let ts = if k.dts != NOPTS { k.dts } else { k.pts };
                    if let (Some(lim), true) = (self.limit, ts != NOPTS) {
                        let tb = (**(*inp).streams.offset(k.stream_index as isize)).time_base;
                        // Звук в файле может лежать позже своего видео. Программы записи и ffmpeg допускают
                        // разброс до 10 секунд, поэтому раньше сдаваться нельзя: звук пропал бы.
                        if to_t(ts, tb) - file.start > lim + crate::time::SEC * 11 {
                            break;
                        }
                    }
                    continue;
                }
                let dts = if k.dts != NOPTS { k.dts } else { k.pts };
                if let Some((ld, lp)) = skip {
                    if dts < ld {
                        continue;
                    }
                    if dts == ld {
                        if k.pos == lp {
                            skip = None;
                        }
                        continue;
                    }
                    skip = None;
                }
                self.last = Some((dts, k.pos));
                self.q.push_back(p);
            }
        }
    }
}
