//! Миниатюры для видеодорожки. Берём ближайший ключевой кадр: он распаковывается без соседей.
use crate::media::Media;
use crate::time::T;
use crate::video::VideoReader;
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex};

pub type Key = (u32, T);
pub struct Thumb {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}
#[derive(Default)]
struct St {
    want: Vec<(Key, Arc<Media>)>,
    done: Vec<(Key, Thumb)>,
    quit: bool,
}
pub struct Thumbs(Arc<(Mutex<St>, Condvar)>);

pub const HEIGHT: i32 = 72;

impl Thumbs {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let s: Arc<(Mutex<St>, Condvar)> = Arc::default();
        let a = s.clone();
        std::thread::Builder::new().name("thumbs".into()).spawn(move || work(a, wake)).unwrap();
        Thumbs(s)
    }
    /// Заменяет очередь: то, что ушло с экрана, больше не делаем.
    pub fn request(&self, want: Vec<(Key, Arc<Media>)>) {
        self.0.0.lock().unwrap().want = want;
        self.0.1.notify_all();
    }
    pub fn take(&self) -> Vec<(Key, Thumb)> {
        std::mem::take(&mut self.0.0.lock().unwrap().done)
    }
}
impl Drop for Thumbs {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().quit = true;
        self.0.1.notify_all();
    }
}

fn work(s: Arc<(Mutex<St>, Condvar)>, wake: impl Fn()) {
    let mut readers: HashMap<u32, Option<VideoReader>> = HashMap::new();
    loop {
        let (key, m) = {
            let mut g = s.0.lock().unwrap();
            loop {
                if g.quit {
                    return;
                }
                if !g.want.is_empty() {
                    break g.want.remove(0);
                }
                g = s.1.wait(g).unwrap();
            }
        };
        if readers.len() > 4 {
            readers.clear();
        }
        let r = readers.entry(key.0).or_insert_with(|| VideoReader::new(&m, 1).ok());
        let t = r.as_mut().and_then(|r| r.keyframe(key.1)).and_then(|f| f.thumb(HEIGHT).ok());
        // Неудачу тоже запоминаем, чтобы не пытаться вечно.
        let t = t.unwrap_or(Thumb { w: 1, h: 1, rgba: vec![30, 30, 34, 255] });
        s.0.lock().unwrap().done.push((key, t));
        wake();
    }
}
