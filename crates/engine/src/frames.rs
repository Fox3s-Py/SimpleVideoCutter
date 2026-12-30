//! Кадры линейки: по времени монтажа находит клип, его файл и нужный кадр.
use crate::model::*;
use crate::time::{SEC, T};
use crate::video::{Frame, FrameCache, FrameServer};
use std::sync::{Arc, Mutex};

type Slot = Arc<Mutex<Option<FrameServer>>>;

/// Держит несколько открытых декодеров: текущий клип и следующий, подготовленный заранее.
pub struct Frames {
    pub scene: Scene,
    cache: Option<Arc<FrameCache>>,
    slots: Vec<(Clip, Slot)>,
}

impl Frames {
    pub fn new(scene: Scene, cache: Option<Arc<FrameCache>>) -> Self {
        Frames { scene, cache, slots: vec![] }
    }

    /// Кадр в момент `t` линейки. `None` - пустое место. Второе значение - кадр точный.
    pub fn at(&mut self, t: T, stop: &dyn Fn() -> bool) -> (Option<Frame>, bool) {
        let tl = self.scene.tl.clone();
        let Some(c) = tl.at(Lane::V, t) else { return (None, true) };
        let slot = self.slot(c);
        let mut g = slot.lock().unwrap();
        if g.is_none() {
            *g = self.scene.pool.get(&c.media).and_then(|m| FrameServer::new(m, 0).ok());
        }
        match g.as_mut().map(|s| s.frame_at(c.src + (t - c.start), self.cache.as_deref(), stop)) {
            Some(Ok(r)) => r,
            _ => (None, true),
        }
    }

    fn slot(&mut self, c: &Clip) -> Slot {
        let i = self.slots.iter().position(|(o, _)| o.id == c.id && o.media == c.media).or_else(|| {
            // Свой декодер не готов: берём декодер того же файла, лучше всего от предыдущего куска.
            let same = |o: &Clip| o.media == c.media;
            self.slots.iter().rposition(|(o, _)| same(o) && c.continues(o)).or_else(|| self.slots.iter().rposition(|(o, _)| same(o)))
        });
        let mut s = match i {
            Some(i) => self.slots.remove(i),
            None => (c.clone(), Slot::default()),
        };
        s.0 = c.clone();
        let r = s.1.clone();
        // Последний использованный - в конце, лишние закрываем с начала.
        self.slots.push(s);
        while self.slots.len() > 3 {
            self.slots.remove(0);
        }
        r
    }

    /// Заранее встать на начало клипа, который начнётся в ближайшие `ahead`.
    pub fn prefetch(&mut self, t: T, ahead: T) {
        let tl = self.scene.tl.clone();
        let i = tl.video.partition_point(|c| c.start <= t);
        let Some(c) = tl.video.get(i).filter(|c| c.start - t < ahead) else { return };
        if (i > 0 && c.continues(&tl.video[i - 1])) || self.slots.iter().any(|(o, _)| o.id == c.id && o.media == c.media) {
            return;
        }
        let Some(m) = self.scene.pool.get(&c.media).cloned() else { return };
        let (slot, cache, src) = (Slot::default(), self.cache.clone(), c.src);
        // Не в конец: последний слот считается текущим.
        let at = self.slots.len().saturating_sub(1);
        self.slots.insert(at, (c.clone(), slot.clone()));
        if self.slots.len() > 3 {
            self.slots.remove(0);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut g = slot.lock().unwrap();
            let _ = tx.send(());
            if let Ok(mut s) = FrameServer::new(&m, 0) {
                let _ = s.frame_at(src, cache.as_deref(), &|| false);
                *g = Some(s);
            }
        });
        let _ = rx.recv();
    }
}
pub const AHEAD: T = SEC * 2;
