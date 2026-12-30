//! Монтажная линейка: одна дорожка видео, несколько дорожек звука и действия над ними.
//!
//! Всегда верно: клипы на дорожке отсортированы, не пересекаются, не короче кадра и не выходят
//! за пределы исходного файла. `check()` проверяет это в тестах после каждого действия.
use crate::media::Media;
use crate::time::{Fps, SEC, T};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

pub type Pool = BTreeMap<u32, Arc<Media>>;
pub type Ids = BTreeSet<u32>;

/// Всё, что нужно плееру и экспорту: линейка и открытые файлы.
#[derive(Clone)]
pub struct Scene {
    pub tl: Arc<Timeline>,
    pub pool: Arc<Pool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u32,
    /// Клипы с одинаковым `link` двигаются и режутся вместе: видео и его звук.
    pub link: u32,
    pub media: u32,
    pub stream: i32,
    pub start: T,
    pub dur: T,
    /// С какого места исходного файла начинается клип.
    pub src: T,
    #[serde(default)]
    pub gain: f32,
}
impl Clip {
    pub fn end(&self) -> T {
        self.start + self.dur
    }
    /// Второй клип продолжает первый без склейки (просто разрезано и не сдвинуто).
    pub fn continues(&self, prev: &Clip) -> bool {
        prev.end() == self.start && prev.media == self.media && prev.stream == self.stream && prev.src + prev.dur == self.src
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fx {
    pub denoise: bool,
    /// 0..1
    pub denoise_amount: f32,
    /// Глушить всё, что между фразами: клавиатуру, дыхание, комнату.
    pub gate: bool,
    pub hum: bool,
    pub lowcut: bool,
    pub level: bool,
    pub level_amount: f32,
}
impl Default for Fx {
    fn default() -> Self {
        Fx { denoise: false, denoise_amount: 0.85, gate: false, hum: false, lowcut: false, level: false, level_amount: 0.5 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub name: String,
    pub clips: Vec<Clip>,
    /// Громкость в децибелах. Ниже `MIN_DB` - тишина.
    pub gain: f32,
    /// -1 слева, 1 справа.
    pub pan: f32,
    pub mute: bool,
    pub solo: bool,
    pub fx: Fx,
}
impl Default for Track {
    fn default() -> Self {
        Track { name: String::new(), clips: vec![], gain: 0.0, pan: 0.0, mute: false, solo: false, fx: Fx::default() }
    }
}
pub const MIN_DB: f32 = -60.0;
pub const MAX_DB: f32 = 15.0;
pub const MAX_TRACKS: usize = 8;

pub fn db_gain(db: f32) -> f32 {
    if db <= MIN_DB { 0.0 } else { 10f32.powf(db / 20.0) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Lane {
    V,
    A(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Start,
    End,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timeline {
    pub fps: Fps,
    pub w: i32,
    pub h: i32,
    pub video: Vec<Clip>,
    pub tracks: Vec<Track>,
    pub master: f32,
    pub markers: Vec<T>,
    pub mark_in: Option<T>,
    pub mark_out: Option<T>,
    pub next_id: u32,
}
impl Default for Timeline {
    fn default() -> Self {
        Timeline {
            fps: Fps::new(60, 1),
            w: 1920,
            h: 1080,
            video: vec![],
            tracks: vec![Track::default(), Track::default()],
            master: 0.0,
            markers: vec![],
            mark_in: None,
            mark_out: None,
            next_id: 1,
        }
    }
}

impl Timeline {
    pub fn is_empty(&self) -> bool {
        self.video.is_empty() && self.tracks.iter().all(|t| t.clips.is_empty())
    }
    pub fn lanes(&self) -> Vec<Lane> {
        std::iter::once(Lane::V).chain((0..self.tracks.len()).map(Lane::A)).collect()
    }
    pub fn lane(&self, l: Lane) -> &Vec<Clip> {
        match l {
            Lane::V => &self.video,
            Lane::A(i) => &self.tracks[i].clips,
        }
    }
    fn lane_mut(&mut self, l: Lane) -> &mut Vec<Clip> {
        match l {
            Lane::V => &mut self.video,
            Lane::A(i) => &mut self.tracks[i].clips,
        }
    }
    pub fn clips(&self) -> impl Iterator<Item = (Lane, &Clip)> {
        self.video.iter().map(|c| (Lane::V, c)).chain(self.tracks.iter().enumerate().flat_map(|(i, t)| t.clips.iter().map(move |c| (Lane::A(i), c))))
    }
    fn clips_mut(&mut self) -> impl Iterator<Item = &mut Clip> {
        self.video.iter_mut().chain(self.tracks.iter_mut().flat_map(|t| t.clips.iter_mut()))
    }
    pub fn find(&self, id: u32) -> Option<(Lane, &Clip)> {
        self.clips().find(|(_, c)| c.id == id)
    }
    pub fn clip_mut(&mut self, id: u32) -> Option<&mut Clip> {
        self.clips_mut().find(|c| c.id == id)
    }
    pub fn remap_media(&mut self, f: &dyn Fn(u32) -> u32) {
        self.clips_mut().for_each(|c| c.media = f(c.media));
    }
    pub fn dur(&self) -> T {
        self.clips().map(|(_, c)| c.end()).max().unwrap_or(0)
    }
    /// Клип под моментом `t`.
    pub fn at(&self, l: Lane, t: T) -> Option<&Clip> {
        let v = self.lane(l);
        let i = v.partition_point(|c| c.start <= t);
        v[..i].last().filter(|c| t < c.end())
    }
    /// Все клипы, связанные с выбранными.
    pub fn linked(&self, ids: &Ids) -> Ids {
        let links: BTreeSet<u32> = self.clips().filter(|(_, c)| ids.contains(&c.id)).map(|(_, c)| c.link).collect();
        self.clips().filter(|(_, c)| links.contains(&c.link)).map(|(_, c)| c.id).collect()
    }
    /// Отрезок между метками. Без одной из них берётся край линейки.
    pub fn range(&self) -> Option<(T, T)> {
        if self.mark_in.is_none() && self.mark_out.is_none() {
            return None;
        }
        let (a, b) = (self.mark_in.unwrap_or(0), self.mark_out.unwrap_or(self.dur()));
        (a < b).then_some((a, b))
    }
    /// Границы склеек, по возрастанию.
    pub fn edits(&self) -> Vec<T> {
        let mut v: Vec<T> = self.clips().flat_map(|(_, c)| [c.start, c.end()]).chain([0]).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
    fn id(&mut self) -> u32 {
        let i = self.next_id;
        self.next_id += 1;
        i
    }
    fn tidy(&mut self) {
        for l in self.lanes() {
            let v = self.lane_mut(l);
            v.retain(|c| c.dur > 0);
            v.sort_by_key(|c| c.start);
        }
        self.markers.sort_unstable();
        self.markers.dedup();
    }

    /// Разрезать в момент `t`. `only` - какие клипы, `None` - все. Возвращает, было ли что резать.
    pub fn split(&mut self, t: T, only: Option<&Ids>) -> bool {
        self.split_with(t, only, &mut HashMap::new())
    }
    /// `links` помнит, какую связь получили правые половины: если дорожки режутся по очереди,
    /// видео и звук после разреза должны остаться вместе.
    fn split_with(&mut self, t: T, only: Option<&Ids>, links: &mut HashMap<(u32, T), u32>) -> bool {
        let mut any = false;
        for l in self.lanes() {
            let Some(i) = self.lane(l).iter().position(|c| c.start < t && t < c.end() && only.is_none_or(|o| o.contains(&c.id))) else { continue };
            let id = self.id();
            let old = self.lane(l)[i].clone();
            let link = *links.entry((old.link, t)).or_insert(id);
            let left = t - old.start;
            let v = self.lane_mut(l);
            v[i].dur = left;
            v.insert(i + 1, Clip { id, link, start: t, src: old.src + left, dur: old.dur - left, ..old });
            any = true;
        }
        any
    }
    fn split_lane(&mut self, l: Lane, t: T, links: &mut HashMap<(u32, T), u32>) {
        if let Some(id) = self.lane(l).iter().find(|c| c.start < t && t < c.end()).map(|c| c.id) {
            self.split_with(t, Some(&Ids::from([id])), links);
        }
    }
    /// Стереть отрезок на одной дорожке, остальное не двигать.
    fn clear_lane(&mut self, l: Lane, a: T, b: T, links: &mut HashMap<(u32, T), u32>) {
        self.split_lane(l, a, links);
        self.split_lane(l, b, links);
        self.lane_mut(l).retain(|c| c.start < a || c.start >= b);
    }
    /// Стереть отрезок на всех дорожках. `ripple` - сразу сомкнуть.
    pub fn cut_range(&mut self, a: T, b: T, ripple: bool) {
        if a >= b {
            return;
        }
        // Режем все дорожки сразу, чтобы видео и звук остались связаны.
        let mut links = HashMap::new();
        self.split_with(a, None, &mut links);
        self.split_with(b, None, &mut links);
        for l in self.lanes() {
            self.lane_mut(l).retain(|c| c.start < a || c.start >= b);
        }
        if ripple {
            self.part_links(b, &mut links);
            self.clips_mut().filter(|c| c.start >= b).for_each(|c| c.start -= b - a);
            self.shift_marks(a, b);
        }
        self.tidy();
    }
    /// Группа, части которой лежат по обе стороны от `t`, распадается на две: дальше правая часть
    /// сдвинется, а левая нет.
    fn part_links(&mut self, t: T, links: &mut HashMap<(u32, T), u32>) {
        let left: BTreeSet<u32> = self.clips().filter(|(_, c)| c.start < t).map(|(_, c)| c.link).collect();
        let right: Vec<(u32, u32)> = self.clips().filter(|(_, c)| c.start >= t && left.contains(&c.link)).map(|(_, c)| (c.id, c.link)).collect();
        for (id, old) in right {
            let fresh = self.id();
            let link = *links.entry((old, t)).or_insert(fresh);
            if let Some(c) = self.clip_mut(id) {
                c.link = link;
            }
        }
    }
    fn shift_marks(&mut self, a: T, b: T) {
        let f = |t: T| if t < a { t } else if t < b { a } else { t - (b - a) };
        self.markers.retain(|t| *t < a || *t >= b);
        self.markers.iter_mut().for_each(|t| *t = f(*t));
        self.mark_in = self.mark_in.map(f);
        self.mark_out = self.mark_out.map(f);
        if let (Some(i), Some(o)) = (self.mark_in, self.mark_out) {
            if i >= o {
                (self.mark_in, self.mark_out) = (None, None);
            }
        }
        self.markers.dedup();
    }
    /// Оставить только отрезок и сдвинуть его в начало.
    pub fn keep_range(&mut self, a: T, b: T) {
        let end = self.dur();
        self.cut_range(b, end.max(b), true);
        self.cut_range(0, a, true);
        (self.mark_in, self.mark_out) = (None, None);
    }

    /// Удалить клипы. С `ripple` дырки смыкаются на всех дорожках, и ничего не рассинхронизируется.
    pub fn delete(&mut self, ids: &Ids, ripple: bool) {
        let mut holes: Vec<(T, T)> = self.clips().filter(|(_, c)| ids.contains(&c.id)).map(|(_, c)| (c.start, c.end())).collect();
        for l in self.lanes() {
            self.lane_mut(l).retain(|c| !ids.contains(&c.id));
        }
        if ripple {
            holes.sort_unstable();
            let mut merged: Vec<(T, T)> = vec![];
            for (a, b) in holes {
                match merged.last_mut() {
                    Some(m) if a <= m.1 => m.1 = m.1.max(b),
                    _ => merged.push((a, b)),
                }
            }
            for (a, b) in merged.into_iter().rev() {
                self.close(a, b);
            }
        }
        self.tidy();
    }
    /// Сомкнуть пустоту `[a, b)`: всё, что правее, сдвигается влево. На некоторых дорожках в этом месте
    /// может что-то лежать, например музыка подо всем роликом. Для каждой такой дорожки решаем:
    /// - дальше на ней звук, связанный со сдвигаемым видео, - вырезаем кусок и из неё;
    /// - связи нет, а места хватает - лежащее не режем, остальное двигаем;
    /// - места нет - дорожка стоит, и вместе с ней стоят все, кто с ней связан.
    /// Главное правило: связанные клипы либо едут вместе, либо не едет никто.
    fn close(&mut self, a: T, b: T) {
        let lanes = self.lanes();
        // Всё, что звучит или видно правее пустоты, в том числе начавшееся раньше неё.
        let links: Vec<BTreeSet<u32>> = lanes.iter().map(|l| self.lane(*l).iter().filter(|c| c.end() > b).map(|c| c.link).collect()).collect();
        // Добавляет в набор дорожки, связанные с уже входящими, пока есть что добавлять.
        let spread = |set: &mut Vec<bool>, allowed: &[bool]| loop {
            let Some(i) = (0..set.len()).find(|&i| !set[i] && allowed[i] && (0..set.len()).any(|k| set[k] && !links[i].is_disjoint(&links[k]))) else { break };
            set[i] = true;
        };
        let busy: Vec<bool> = lanes.iter().map(|l| self.lane(*l).iter().any(|c| c.start < b && c.end() > a)).collect();
        let all = vec![true; lanes.len()];
        let mut moves: Vec<bool> = busy.iter().map(|b| !b).collect();
        spread(&mut moves, &all);
        let cut: Vec<bool> = (0..lanes.len()).map(|i| moves[i] && busy[i]).collect();
        let free: Vec<bool> = moves.iter().map(|m| !m).collect();
        let mut stays: Vec<bool> = (0..lanes.len())
            .map(|i| {
                let v = self.lane(lanes[i]);
                let end = v.iter().filter(|c| c.start < b).map(|c| c.end()).max().unwrap_or(0);
                // Клип перекрывает правый край пустоты и связан с другой дорожкой: резать его не просили.
                let held = v.iter().any(|c| c.start < b && c.end() > b && (0..lanes.len()).any(|k| k != i && links[k].contains(&c.link)));
                free[i] && (held || v.iter().any(|c| c.start >= b && c.start - (b - a) < end))
            })
            .collect();
        spread(&mut stays, &free);

        let mut halves = HashMap::new();
        for (i, l) in lanes.iter().enumerate() {
            if cut[i] {
                self.clear_lane(*l, a, b, &mut halves);
            }
        }
        self.part_links(b, &mut halves);
        for (i, l) in lanes.iter().enumerate() {
            if !stays[i] {
                self.lane_mut(*l).iter_mut().filter(|c| c.start >= b).for_each(|c| c.start -= b - a);
            }
        }
        if !busy[0] || cut[0] {
            self.shift_marks(a, b);
        }
    }
    /// Пустой промежуток на дорожке, в который попал `t`.
    pub fn gap_at(&self, l: Lane, t: T) -> Option<(T, T)> {
        let v = self.lane(l);
        let i = v.partition_point(|c| c.start <= t);
        let a = v[..i].last().map_or(0, |c| c.end());
        let b = v.get(i)?.start;
        (a <= t && a < b).then_some((a, b))
    }
    pub fn close_gap(&mut self, l: Lane, t: T) {
        if let Some((a, b)) = self.gap_at(l, t) {
            self.close(a, b);
            self.tidy();
        }
    }

    /// Насколько можно сдвинуть клипы, чтобы не уйти левее нуля.
    pub fn clamp_move(&self, ids: &Ids, dt: T) -> T {
        let first = self.clips().filter(|(_, c)| ids.contains(&c.id)).map(|(_, c)| c.start).min().unwrap_or(0);
        dt.max(-first)
    }
    /// Переместить клипы. То, на что они легли, перезаписывается, как в Premiere.
    /// `dlane` сдвигает звук между дорожками, видео остаётся на своей.
    pub fn shift(&mut self, ids: &Ids, dt: T, dlane: i32) {
        let dt = self.clamp_move(ids, dt);
        let mut moved = vec![];
        for l in self.lanes() {
            let v = self.lane_mut(l);
            for c in v.iter().filter(|c| ids.contains(&c.id)) {
                moved.push((l, Clip { start: c.start + dt, ..c.clone() }));
            }
            v.retain(|c| !ids.contains(&c.id));
        }
        let n = self.tracks.len() as i32;
        let fits = moved.iter().all(|(l, _)| match l {
            Lane::V => true,
            Lane::A(i) => (0..n).contains(&(*i as i32 + dlane)),
        });
        let dlane = if fits { dlane } else { 0 };
        for (l, _) in &mut moved {
            if let Lane::A(i) = l {
                *i = (*i as i32 + dlane) as usize;
            }
        }
        self.put(moved);
    }
    fn put(&mut self, items: Vec<(Lane, Clip)>) {
        let mut links = HashMap::new();
        for (l, c) in &items {
            self.clear_lane(*l, c.start, c.end(), &mut links);
        }
        for (l, c) in items {
            self.lane_mut(l).push(c);
        }
        self.tidy();
    }

    /// Подвинуть край клипа (и связанных с ним). Край упирается в соседа и в границы файла.
    /// Возвращает, насколько получилось сдвинуть.
    pub fn trim(&mut self, ids: &Ids, edge: Edge, dt: T, pool_dur: &dyn Fn(u32) -> T) -> T {
        let min = self.fps.frame();
        let (mut lo, mut hi) = (T::MIN / 4, T::MAX / 4);
        for l in self.lanes() {
            let v = self.lane(l);
            for (i, c) in v.iter().enumerate().filter(|(_, c)| ids.contains(&c.id)) {
                match edge {
                    Edge::Start => {
                        let prev = if i > 0 { v[i - 1].end() } else { 0 };
                        lo = lo.max(prev - c.start).max(-c.src);
                        hi = hi.min((c.dur - min).max(0));
                    }
                    Edge::End => {
                        let next = v.get(i + 1).map_or(T::MAX / 8, |n| n.start);
                        lo = lo.max(-(c.dur - min).max(0));
                        hi = hi.min(next - c.end()).min((pool_dur(c.media) - c.src - c.dur).max(0));
                    }
                }
            }
        }
        if lo > hi {
            return 0;
        }
        let dt = dt.clamp(lo, hi);
        for c in self.clips_mut().filter(|c| ids.contains(&c.id)) {
            match edge {
                Edge::Start => {
                    c.start += dt;
                    c.src += dt;
                    c.dur -= dt;
                }
                Edge::End => c.dur += dt,
            }
        }
        dt
    }

    /// Добавить файл. Видео и его дорожки ложатся на V, A1, A2...; отдельный звук - на первую
    /// свободную дорожку, чтобы не затереть запись. Возвращает новые клипы.
    pub fn add_media(&mut self, m: &Media, at: T) -> Ids {
        let link = self.next_id;
        let mut items = vec![];
        if let Some(v) = &m.video {
            if self.is_empty() {
                (self.fps, self.w, self.h) = (v.fps, v.w & !1, v.h & !1);
            }
        }
        let at = self.fps.snap(at.max(0));
        // Длину режем до целого числа кадров, чтобы следующий клип встал встык и на сетку.
        let f = self.fps.frame();
        let dur = if m.video.is_some() { (m.dur / f * f).max(f) } else { m.dur.max(f) };
        let mk = |me: &mut Self, stream| Clip { id: me.id(), link, media: m.id, stream, start: at, dur, src: 0, gain: 0.0 };
        if let Some(v) = &m.video {
            items.push((Lane::V, mk(self, v.stream)));
        }
        let free = |me: &Self, i: usize| me.tracks[i].clips.iter().all(|c| c.end() <= at || c.start >= at + dur);
        let mut i = 0;
        for a in m.audio.iter().take(MAX_TRACKS) {
            if m.video.is_none() {
                while i < self.tracks.len() && !free(self, i) {
                    i += 1;
                }
            }
            if i >= MAX_TRACKS {
                break;
            }
            while i >= self.tracks.len() {
                self.tracks.push(Track::default());
            }
            if self.tracks[i].name.is_empty() {
                if let Some(t) = &a.title {
                    self.tracks[i].name = t.chars().take(24).collect();
                }
            }
            items.push((Lane::A(i), mk(self, a.stream)));
            i += 1;
        }
        let ids = items.iter().map(|(_, c)| c.id).collect();
        self.put(items);
        ids
    }

    pub fn copy(&self, ids: &Ids) -> Vec<(Lane, Clip)> {
        self.clips().filter(|(_, c)| ids.contains(&c.id)).map(|(l, c)| (l, c.clone())).collect()
    }
    /// Вставить скопированное так, чтобы самый левый клип начался в `at`.
    pub fn paste(&mut self, items: &[(Lane, Clip)], at: T) -> Ids {
        let Some(first) = items.iter().map(|(_, c)| c.start).min() else { return Ids::new() };
        let mut links = HashMap::new();
        let mut out = vec![];
        for (l, c) in items {
            if let Lane::A(i) = l {
                while *i >= self.tracks.len() {
                    self.tracks.push(Track::default());
                }
            }
            let id = self.id();
            let link = *links.entry(c.link).or_insert(id);
            out.push((*l, Clip { id, link, start: c.start - first + at, ..c.clone() }));
        }
        let ids = out.iter().map(|(_, c)| c.id).collect();
        self.put(out);
        ids
    }
    /// Разорвать или восстановить связь видео со звуком.
    pub fn set_linked(&mut self, ids: &Ids, on: bool) {
        let common = self.id();
        for i in ids {
            let own = self.id();
            if let Some(c) = self.clip_mut(*i) {
                c.link = if on { common } else { own };
            }
        }
    }
    pub fn remove_track(&mut self, i: usize) {
        if i < self.tracks.len() && self.tracks.len() > 1 {
            self.tracks.remove(i);
        }
    }
    pub fn toggle_marker(&mut self, t: T) {
        let near = self.fps.frame() / 2;
        match self.markers.iter().position(|m| (m - t).abs() <= near) {
            Some(i) => {
                self.markers.remove(i);
            }
            None => self.markers.push(t),
        }
        self.markers.sort_unstable();
    }

    /// Проверка обещаний из шапки файла.
    pub fn check(&self, pool_dur: &dyn Fn(u32) -> T) -> Result<(), String> {
        let mut seen = BTreeSet::new();
        for l in self.lanes() {
            let mut end = 0;
            for c in self.lane(l) {
                if c.start < end {
                    return Err(format!("{l:?}: клип {} начинается в {}, а предыдущий кончается в {end}", c.id, c.start));
                }
                if c.dur <= 0 || c.src < 0 || c.src + c.dur > pool_dur(c.media) + SEC {
                    return Err(format!("{l:?}: клип {} вне файла", c.id));
                }
                if !seen.insert(c.id) || c.id >= self.next_id {
                    return Err(format!("номер клипа {} повторяется или из будущего", c.id));
                }
                end = c.end();
            }
        }
        Ok(())
    }
}

/// Отмена и повтор. Снимки дешёвые: линейка - это только числа.
#[derive(Default)]
pub struct History {
    undo: Vec<Arc<Timeline>>,
    redo: Vec<Arc<Timeline>>,
}
impl History {
    pub fn push(&mut self, before: Arc<Timeline>) {
        self.undo.push(before);
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    pub fn undo(&mut self, now: Arc<Timeline>) -> Option<Arc<Timeline>> {
        let t = self.undo.pop()?;
        self.redo.push(now);
        Some(t)
    }
    pub fn redo(&mut self, now: Arc<Timeline>) -> Option<Arc<Timeline>> {
        let t = self.redo.pop()?;
        self.undo.push(now);
        Some(t)
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const F: T = SEC / 60;
    fn clip(tl: &mut Timeline, l: Lane, link: u32, start: T, src: T, dur: T) -> u32 {
        let id = tl.id();
        tl.lane_mut(l).push(Clip { id, link, media: 1, stream: 0, start: start * F, dur: dur * F, src: src * F, gain: 0.0 });
        tl.tidy();
        id
    }
    fn dur(_: u32) -> T {
        1000 * F
    }
    /// Запись на 100 кадров: видео и два звука.
    fn rec() -> Timeline {
        let mut t = Timeline::default();
        for l in [Lane::V, Lane::A(0), Lane::A(1)] {
            clip(&mut t, l, 900, 0, 0, 100);
        }
        t.next_id = 1000;
        t
    }
    fn show(t: &Timeline, l: Lane) -> Vec<(i64, i64, i64)> {
        t.lane(l).iter().map(|c| (c.start / F, c.src / F, c.dur / F)).collect()
    }

    #[test]
    fn split_keeps_link_groups() {
        let mut t = rec();
        assert!(t.split(30 * F, None));
        assert!(!t.split(30 * F, None));
        assert_eq!(show(&t, Lane::V), [(0, 0, 30), (30, 30, 70)]);
        let right = t.at(Lane::V, 50 * F).unwrap().id;
        assert_eq!(t.linked(&Ids::from([right])).len(), 3);
        assert!(t.at(Lane::V, 50 * F).unwrap().continues(t.at(Lane::V, 0).unwrap()));
    }
    #[test]
    fn cut_out_the_boring_part() {
        let mut t = rec();
        t.markers = vec![10 * F, 50 * F, 90 * F];
        t.cut_range(40 * F, 60 * F, true);
        for l in t.lanes() {
            assert_eq!(show(&t, l), [(0, 0, 40), (40, 60, 40)]);
        }
        assert_eq!(t.markers, [10 * F, 70 * F]);
        t.keep_range(30 * F, 50 * F);
        assert_eq!(show(&t, Lane::V), [(0, 30, 10), (10, 60, 10)]);
        t.check(&dur).unwrap();
    }
    #[test]
    fn ripple_delete_leaves_background_music_alone() {
        let mut t = rec();
        t.tracks.push(Track::default());
        clip(&mut t, Lane::A(2), 77, 0, 0, 200);
        t.next_id = 2000;
        t.split(20 * F, Some(&t.linked(&Ids::from([t.video[0].id]))));
        t.split(50 * F, Some(&t.linked(&Ids::from([t.at(Lane::V, 30 * F).unwrap().id]))));
        let mid = t.linked(&Ids::from([t.at(Lane::V, 30 * F).unwrap().id]));
        t.delete(&mid, true);
        assert_eq!(show(&t, Lane::V), [(0, 0, 20), (20, 50, 50)]);
        assert_eq!(show(&t, Lane::A(1)), [(0, 0, 20), (20, 50, 50)]);
        assert_eq!(show(&t, Lane::A(2)), [(0, 0, 200)]);
    }
    #[test]
    fn ripple_delete_of_one_part_keeps_sync() {
        // Удаляем только видео в середине, звук там остаётся: следующий кусок обязан остаться синхронным.
        let mut t = rec();
        t.split(20 * F, None);
        t.split(50 * F, None);
        let mid = Ids::from([t.at(Lane::V, 30 * F).unwrap().id]);
        t.delete(&mid, true);
        assert_eq!(show(&t, Lane::V), [(0, 0, 20), (20, 50, 50)]);
        assert_eq!(show(&t, Lane::A(0)), [(0, 0, 20), (20, 50, 50)]);
        t.check(&dur).unwrap();
    }
    /// Раскладка из независимой проверки: видео уезжало от куска своего же звука на второй дорожке.
    #[test]
    fn linked_clips_move_together_or_not_at_all() {
        let mut t = Timeline::default();
        t.tracks.push(Track::default());
        t.next_id = 5000;
        for (l, link, at, d) in [(Lane::V, 1, 0, 100), (Lane::A(0), 1, 0, 100), (Lane::V, 2, 200, 100), (Lane::A(0), 2, 200, 100), (Lane::A(1), 2, 200, 100), (Lane::A(1), 3, 122, 12)] {
            clip(&mut t, l, link, at, 0, d);
        }
        let x = clip(&mut t, Lane::A(2), 4, 72, 0, 88);
        t.delete(&Ids::from([x]), true);
        let at: Vec<T> = [Lane::V, Lane::A(0), Lane::A(1)].iter().map(|l| t.lane(*l).last().unwrap().start / F).collect();
        assert!(at.iter().all(|x| *x == at[0]), "{at:?}");
        t.check(&dur).unwrap();
    }
    #[test]
    fn move_overwrites() {
        let mut t = rec();
        t.split(50 * F, None);
        let right = t.linked(&Ids::from([t.at(Lane::V, 60 * F).unwrap().id]));
        t.shift(&right, -30 * F, 0);
        assert_eq!(show(&t, Lane::V), [(0, 0, 20), (20, 50, 50)]);
        t.shift(&right, -500 * F, 0);
        assert_eq!(show(&t, Lane::V), [(0, 50, 50)]);
        t.check(&dur).unwrap();
    }
    #[test]
    fn insert_into_the_middle_keeps_links() {
        let mut t = rec();
        let c: Vec<_> = t.copy(&t.linked(&Ids::from([t.video[0].id]))).into_iter().map(|(l, c)| (l, Clip { dur: 10 * F, ..c })).collect();
        t.paste(&c, 40 * F);
        assert_eq!(show(&t, Lane::V), [(0, 0, 40), (40, 0, 10), (50, 50, 50)]);
        for x in [10, 45, 80] {
            assert_eq!(t.linked(&Ids::from([t.at(Lane::V, x * F).unwrap().id])).len(), 3, "{x}");
        }
    }
    #[test]
    fn trim_stops_at_file_and_neighbours() {
        let mut t = rec();
        let all = t.linked(&Ids::from([t.video[0].id]));
        assert_eq!(t.trim(&all, Edge::Start, -5 * F, &dur), 0);
        assert_eq!(t.trim(&all, Edge::End, 5000 * F, &dur), 900 * F);
        assert_eq!(t.trim(&all, Edge::Start, 10 * F, &dur), 10 * F);
        assert_eq!(show(&t, Lane::V), [(10, 10, 990)]);
        t.split(50 * F, None);
        let left = t.linked(&Ids::from([t.at(Lane::V, 20 * F).unwrap().id]));
        assert_eq!(t.trim(&left, Edge::End, 10 * F, &dur), 0);
        assert_eq!(t.trim(&left, Edge::End, -1000 * F, &dur), -39 * F);
        t.check(&dur).unwrap();
    }
    #[test]
    fn undo_redo() {
        let (a, mut h) = (Arc::new(rec()), History::default());
        let mut b = (*a).clone();
        b.cut_range(0, 10 * F, true);
        h.push(a.clone());
        let b = Arc::new(b);
        let back = h.undo(b.clone()).unwrap();
        assert_eq!(back, a);
        assert_eq!(h.redo(back).unwrap(), b);
    }

    /// Много случайных действий подряд: обещания модели не должны нарушаться,
    /// а связанные видео и звук - расходиться.
    #[test]
    fn random_edits_never_break_the_timeline() {
        for seed in 1..3000u64 {
            let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15);
            let mut r = |n: i64| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % n as u64) as i64
            };
            let mut t = rec();
            t.tracks.push(Track::default());
            // Посторонние звуки и связанный с видео кусок на третьей дорожке: самый трудный случай для смыкания.
            for k in 0..6 {
                let (l, at, d) = (Lane::A(r(3) as usize), r(300), 5 + r(60));
                if t.lane(l).iter().all(|c| c.end() <= at * F || c.start >= (at + d) * F) {
                    let link = if k == 0 { 900 } else { 500 + k };
                    clip(&mut t, l, link, at, if k == 0 { at } else { 0 }, d);
                }
            }
            for step in 0..40 {
                let before = t.clone();
                let all: Vec<u32> = t.clips().map(|(_, c)| c.id).collect();
                let pick = |r: &mut dyn FnMut(i64) -> i64| if all.is_empty() { Ids::new() } else { t.linked(&Ids::from([all[r(all.len() as i64) as usize]])) };
                let ids = pick(&mut r);
                let end = (t.dur() / F).max(1);
                let (a, b) = (r(end) * F, r(end) * F);
                let op = r(8);
                match op {
                    0 | 1 => {
                        t.split(a, None);
                    }
                    2 => t.cut_range(a.min(b), a.max(b).min(a.min(b) + 20 * F), r(2) == 0),
                    3 => t.delete(&ids, r(2) == 0),
                    4 => t.shift(&ids, a - b, 0),
                    5 => {
                        t.trim(&ids, if r(2) == 0 { Edge::Start } else { Edge::End }, (r(60) - 30) * F, &dur);
                    }
                    6 => {
                        let c = t.copy(&ids);
                        t.paste(&c, a);
                    }
                    _ => t.close_gap(Lane::V, a),
                }
                t.check(&dur).unwrap_or_else(|e| panic!("зерно {seed}, шаг {step}, действие {op}: {e}\n{before:#?}"));
                for (_, c) in t.clips() {
                    for (_, o) in t.clips().filter(|(_, o)| o.link == c.link) {
                        assert_eq!(c.start - c.src, o.start - o.src, "зерно {seed}, шаг {step}, действие {op}: рассинхрон");
                    }
                }
            }
        }
    }
}
