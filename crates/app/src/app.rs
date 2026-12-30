//! Состояние программы, действия и общий вид окна.
use crate::export_ui::ExportDialog;
use crate::theme::{self, icon, *};
use crate::timeline::View;
use crate::view::Screen;
use eframe::egui::{self, *};
use engine::media::Media;
use engine::model::{Scene, *};
use engine::player::Player;
use engine::project::{self, Loaded, Lost};
use engine::thumbs::{Key as ThumbKey, Thumbs};
use engine::time::*;
use engine::wave::{Wave, data_dir};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

/// То, что программа помнит между запусками.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Prefs {
    pub recent: Vec<PathBuf>,
    pub preset: usize,
    pub export_dir: Option<PathBuf>,
}

pub enum Job {
    Opened { path: PathBuf, at: Option<T>, res: engine::Result<Media> },
    Project { path: PathBuf, temp: bool, res: engine::Result<Loaded> },
    Files(Vec<PathBuf>),
    /// Пользователь показал, где теперь лежит пропавший файл.
    Found { id: u32, res: engine::Result<Media> },
    SaveTo(PathBuf),
    ExportTo(PathBuf),
}

/// Что сделать после вопроса о сохранении.
#[derive(Clone, PartialEq)]
enum After {
    New,
    Project(PathBuf, bool),
}

#[derive(Default)]
pub struct Meter {
    pub now: [f32; 2],
    pub hold: [f32; 2],
    since: [f32; 2],
    pub clip: f32,
}

pub struct App {
    pub ctx: Context,
    pub tl: Arc<Timeline>,
    pub pool: Arc<Pool>,
    pub hist: History,
    /// Состояние до начала движения мышью: попадёт в историю одним шагом.
    pending: Option<Arc<Timeline>>,
    pub player: Player,
    pub sel: Ids,
    copied: Vec<(Lane, Clip)>,
    pub view: View,
    pub track: usize,
    pub waves: HashMap<(u32, i32), Wave>,
    pub thumbs: Thumbs,
    pub thumb_tex: BTreeMap<ThumbKey, (TextureHandle, f64)>,
    pub meters: Vec<Meter>,
    path: Option<PathBuf>,
    /// Изменено после последнего сохранения в файл проекта.
    dirty: bool,
    autosave_at: Option<Instant>,
    /// Номера файлов не повторяются до закрытия программы, см. `project::load`.
    next_media: Arc<AtomicU32>,
    lost: Lost,
    /// Своё автосохранение у каждого монтажа: новый не затирает прошлый.
    auto_file: Option<PathBuf>,
    resume: Vec<(PathBuf, String)>,
    busy: usize,
    tx: Sender<Job>,
    rx: Receiver<Job>,
    toast: Option<(String, Instant, bool)>,
    pub export: Option<ExportDialog>,
    help: bool,
    ask: Option<After>,
    pub screen: Screen,
    /// Увеличение просмотра и точка в центре.
    look: (f32, Vec2),
    /// Какое поле таймкода открыто для ввода и что в нём.
    goto: Option<(u8, String)>,
    pub prefs: Prefs,
    title: String,
    pub mixer_scrolls: bool,
    #[cfg(feature = "robot")]
    pub frames_seen: std::collections::BTreeSet<T>,
    #[cfg(feature = "robot")]
    robot: Option<crate::robot::Robot>,
}

fn autosave_dir() -> Option<PathBuf> {
    let d = data_dir()?.join("autosave");
    std::fs::create_dir_all(&d).ok()?;
    Some(d)
}
/// Прошлые монтажи, свежие впереди. Имя файла: `время_название.vcproj`. Старше десятого удаляем.
fn autosaves() -> Vec<(PathBuf, String)> {
    let Some(rd) = autosave_dir().and_then(|d| std::fs::read_dir(d).ok()) else { return vec![] };
    let mut v: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "vcproj")).filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p))).collect();
    v.sort();
    v.reverse();
    for (_, p) in v.iter().skip(10) {
        let _ = std::fs::remove_file(p);
    }
    v.into_iter()
        .take(2)
        .map(|(t, p)| {
            let min = t.elapsed().map_or(0, |d| d.as_secs() / 60);
            let ago = match min {
                0 => "только что".into(),
                1..60 => format!("{min} мин назад"),
                60..1440 => format!("{} ч назад", min / 60),
                _ => format!("{} дн. назад", min / 1440),
            };
            let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let name: String = stem.split_once('_').map_or(stem.as_str(), |x| x.1).chars().take(18).collect();
            (p, format!("{name}, {ago}"))
        })
        .collect()
}
fn prefs_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("settings.json"))
}

impl App {
    pub fn new(cc: &eframe::CreationContext, args: Vec<PathBuf>) -> Self {
        theme::install(&cc.egui_ctx);
        crate::win::dark_title(cc);
        let ctx = cc.egui_ctx.clone();
        let (tl, pool) = (Arc::new(Timeline::default()), Arc::new(Pool::new()));
        let wake = || {
            let c = ctx.clone();
            move || c.request_repaint()
        };
        let (tx, rx) = channel();
        let prefs = prefs_path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut a = App {
            player: Player::new(Scene { tl: tl.clone(), pool: pool.clone() }, wake()),
            thumbs: Thumbs::new(wake()),
            ctx,
            tl,
            pool,
            hist: History::default(),
            pending: None,
            sel: Ids::new(),
            copied: vec![],
            view: View::default(),
            track: 0,
            waves: HashMap::new(),
            thumb_tex: BTreeMap::new(),
            meters: vec![],
            path: None,
            dirty: false,
            autosave_at: None,
            next_media: Arc::new(AtomicU32::new(1)),
            lost: Lost::new(),
            auto_file: None,
            resume: autosaves(),
            busy: 0,
            tx,
            rx,
            toast: None,
            export: None,
            help: false,
            ask: None,
            screen: Screen::default(),
            look: (1.0, Vec2::ZERO),
            goto: None,
            prefs,
            title: String::new(),
            mixer_scrolls: false,
            #[cfg(feature = "robot")]
            frames_seen: Default::default(),
            #[cfg(feature = "robot")]
            robot: crate::robot::Robot::from_env(),
        };
        if !args.is_empty() {
            a.open_files(args, None);
        }
        a
    }

    // ---------- изменения линейки ----------

    pub fn scene(&self) -> Scene {
        Scene { tl: self.tl.clone(), pool: self.pool.clone() }
    }
    fn set_tl(&mut self, t: Arc<Timeline>) {
        self.tl = t;
        let tl = self.tl.clone();
        self.sel.retain(|i| tl.find(*i).is_some());
        self.track = self.track.min(tl.tracks.len() - 1);
        self.player.set_scene(self.scene());
        self.dirty = true;
        self.autosave_at = Some(Instant::now());
    }
    /// Одно законченное действие: один шаг отмены.
    pub fn edit(&mut self, f: impl FnOnce(&mut Timeline)) {
        self.settle();
        let before = self.tl.clone();
        let mut t = (*before).clone();
        f(&mut t);
        if t != *before {
            self.hist.push(before);
            self.set_tl(Arc::new(t));
        }
    }
    /// Изменение во время движения мышью. В историю попадёт, когда кнопку отпустят.
    pub fn live(&mut self, from: Option<&Arc<Timeline>>, f: impl FnOnce(&mut Timeline)) {
        let now = self.tl.clone();
        let mut t = (**from.unwrap_or(&now)).clone();
        f(&mut t);
        if t != *now {
            self.pending.get_or_insert(now);
            self.set_tl(Arc::new(t));
        }
    }
    fn settle(&mut self) {
        if let Some(p) = self.pending.take().filter(|p| **p != *self.tl) {
            self.hist.push(p);
        }
    }
    fn step_history(&mut self, back: bool) {
        self.settle();
        let now = self.tl.clone();
        if let Some(t) = if back { self.hist.undo(now) } else { self.hist.redo(now) } {
            self.set_tl(t);
            let t = self.player.time().min(self.tl.dur());
            self.seek(t);
        }
    }

    // ---------- перемещение ----------

    pub fn seek(&mut self, t: T) {
        self.player.seek(self.tl.fps.snap(t.clamp(0, self.tl.dur())));
    }
    fn step(&mut self, frames: i64) {
        self.player.pause();
        self.seek(self.player.time() + frames * self.tl.fps.frame());
        self.view.follow = true;
    }
    pub fn toggle_play(&mut self) {
        if self.player.speed() != 0 {
            self.player.pause();
        } else if !self.tl.is_empty() {
            if self.player.time() >= self.tl.dur() - self.tl.fps.frame() {
                self.player.seek(0);
            }
            self.view.follow = true;
            self.player.play(1);
        }
    }
    fn shuttle(&mut self, dir: i32) {
        let s = self.player.speed() * dir;
        let next = if s <= 0 { 1 } else { (s * 2).min(4) };
        if !self.tl.is_empty() {
            self.view.follow = true;
            self.player.play(next * dir);
        }
    }
    fn jump(&mut self, points: Vec<T>, fwd: bool) {
        let t = self.player.time();
        // Сравниваем кадры, а не точное время: звук может кончаться посреди кадра, и указатель на нём застревал.
        let fps = self.tl.fps;
        let mut points: Vec<T> = points.into_iter().map(|p| fps.snap(p)).collect();
        points.dedup();
        let to = if fwd { points.into_iter().find(|p| *p > t) } else { points.into_iter().rev().find(|p| *p < t) };
        if let Some(p) = to {
            self.player.pause();
            self.seek(p);
            self.view.follow = true;
        }
    }

    // ---------- монтаж ----------

    /// Начало кадра, который сейчас виден. Монтируем только по границам кадров, даже на ходу.
    fn here(&self) -> T {
        self.tl.fps.index(self.player.time() + 1000) * self.tl.fps.frame()
    }
    pub fn split_here(&mut self) {
        let t = self.here();
        let sel = self.sel.clone();
        let hit = sel.iter().any(|i| self.tl.find(*i).is_some_and(|(_, c)| c.start < t && t < c.end()));
        self.edit(|l| {
            l.split(t, hit.then_some(&sel));
        });
    }
    /// Отрезать всё от начала клипа до указателя (или от указателя до конца) и сомкнуть.
    fn trim_to_playhead(&mut self, start: bool) {
        let t = self.here();
        let c = self.tl.at(Lane::V, t).or_else(|| (0..self.tl.tracks.len()).find_map(|i| self.tl.at(Lane::A(i), t))).cloned();
        let Some(c) = c else { return };
        let (a, b) = if start { (c.start, t) } else { (t, c.end()) };
        if a < b {
            self.edit(|l| l.cut_range(a, b, true));
            self.seek(a);
        }
    }
    pub fn delete(&mut self, ripple: bool) {
        if self.sel.is_empty() {
            if self.tl.range().is_some() {
                return self.cut_range(ripple);
            }
            return self.say("Сначала выдели клип: щёлкни по нему на таймлайне");
        }
        let s = std::mem::take(&mut self.sel);
        let at = s.iter().filter_map(|i| self.tl.find(*i)).map(|(_, c)| c.start).min().unwrap_or(0);
        self.edit(|l| l.delete(&s, ripple));
        if ripple && self.player.time() > at {
            self.seek(at);
        }
    }
    pub fn cut_range(&mut self, ripple: bool) {
        if let Some((a, b)) = self.tl.range() {
            self.edit(|l| {
                l.cut_range(a, b, ripple);
                (l.mark_in, l.mark_out) = (None, None);
            });
            self.seek(a);
        }
    }
    pub fn keep_range(&mut self) {
        if let Some((a, b)) = self.tl.range() {
            self.edit(|l| l.keep_range(a, b));
            self.seek(0);
            self.view.fit = true;
        }
    }
    fn copy(&mut self) {
        if !self.sel.is_empty() {
            self.copied = self.tl.copy(&self.sel);
        }
    }
    fn paste(&mut self) {
        if self.copied.is_empty() {
            return;
        }
        let (items, at) = (self.copied.clone(), self.here());
        let mut ids = Ids::new();
        self.edit(|l| ids = l.paste(&items, at));
        let end = ids.iter().filter_map(|i| self.tl.find(*i)).map(|(_, c)| c.end()).max();
        self.sel = ids;
        if let Some(e) = end {
            self.seek(e);
        }
    }
    fn mark(&mut self, start: bool) {
        let t = self.here();
        self.edit(|l| {
            if start {
                l.mark_in = Some(t);
                l.mark_out = l.mark_out.filter(|o| *o > t);
            } else {
                // Кадр под указателем входит в отрезок.
                let t = t + l.fps.frame();
                l.mark_out = Some(t);
                l.mark_in = l.mark_in.filter(|i| *i < t);
            }
        });
    }

    // ---------- файлы ----------

    /// Показать, где теперь лежит пропавший файл.
    pub fn find_lost(&mut self, id: u32) {
        let old = self.lost.get(&id).cloned().unwrap_or_default();
        self.job(move || {
            let name = old.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let p = rfd::FileDialog::new().set_title(format!("Где теперь {name}?")).set_file_name(name).pick_file()?;
            Some(Job::Found { id, res: Media::open(&p, id) })
        });
    }

    pub fn say(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now(), false));
        self.ctx.request_repaint();
    }
    pub fn fail(&mut self, s: impl Into<String>) {
        self.toast = Some((s.into(), Instant::now(), true));
        self.ctx.request_repaint();
    }
    pub fn job(&self, f: impl FnOnce() -> Option<Job> + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            if let Some(j) = f() {
                let _ = tx.send(j);
            }
            ctx.request_repaint();
        });
    }
    pub fn pick_files(&mut self) {
        self.job(|| {
            rfd::FileDialog::new()
                .set_title("Открыть видео, звук или проект")
                .add_filter("Видео, звук и проекты", &["mp4", "mkv", "mov", "webm", "avi", "ts", "m4v", "flv", "wmv", "mpg", "mts", "m2ts", "3gp", "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma", "vcproj"])
                .add_filter("Все файлы", &["*"])
                .pick_files()
                .map(Job::Files)
        });
    }
    /// `at` - куда положить звук; видео всегда добавляется в конец.
    pub fn open_files(&mut self, files: Vec<PathBuf>, at: Option<T>) {
        if let Some(p) = files.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("vcproj"))) {
            return self.open_project(p.clone(), false);
        }
        let mut new = vec![];
        for p in files {
            let known = self.pool.values().find(|m| m.path == p).cloned();
            match known {
                // Файл уже открыт: второй раз не читаем.
                Some(m) if new.is_empty() => self.place(&m, at),
                _ => {
                    new.push((p, self.next_media.fetch_add(1, Relaxed)));
                }
            }
        }
        if new.is_empty() {
            return;
        }
        self.busy += new.len();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        // По очереди, чтобы файлы легли на линейку в том порядке, в каком их выбрали.
        std::thread::spawn(move || {
            for (path, id) in new {
                let res = Media::open(&path, id);
                let _ = tx.send(Job::Opened { path, at, res });
                ctx.request_repaint();
            }
        });
    }
    fn place(&mut self, m: &Arc<Media>, at: Option<T>) {
        let first = self.tl.is_empty();
        let at = if m.video.is_some() { self.tl.dur() } else { at.unwrap_or(self.player.time()) };
        self.edit(|l| {
            l.add_media(m, at);
        });
        self.view.fit = first || self.view.fitted;
        // Новое не выделяем: иначе следующий разрез достался бы только ему, а не всем дорожкам.
        self.sel.clear();
    }
    /// Проект заменяет текущий монтаж, поэтому сначала спрашиваем о несохранённом.
    pub fn open_project(&mut self, path: PathBuf, temp: bool) {
        self.leave(After::Project(path, temp));
    }
    fn load_project(&mut self, path: PathBuf, temp: bool) {
        self.busy += 1;
        let n = self.next_media.clone();
        self.job(move || {
            let res = project::load(&path, &|| n.fetch_add(1, Relaxed));
            Some(Job::Project { path, temp, res })
        });
    }
    fn reset(&mut self, tl: Timeline, pool: Pool, lost: Lost) {
        self.pool = Arc::new(pool);
        self.lost = lost;
        self.path = None;
        self.auto_file = None;
        self.copied.clear();
        self.waves.clear();
        self.thumb_tex.clear();
        self.player.clear_cache();
        self.hist.clear();
        self.pending = None;
        self.sel.clear();
        self.set_tl(Arc::new(tl));
        self.player.pause();
        self.seek(0);
        self.view.fit = true;
        self.dirty = false;
        // Только что открытое пересохранять незачем: ждём первой правки.
        self.autosave_at = None;
        self.resume = autosaves();
    }
    fn save(&mut self, ask: bool) {
        match self.path.clone().filter(|_| !ask) {
            Some(p) => self.save_to(p),
            None => {
                let name = self.default_name();
                self.job(move || rfd::FileDialog::new().set_title("Сохранить проект").add_filter("Проект SimpleVideoCutter", &["vcproj"]).set_file_name(format!("{name}.vcproj")).save_file().map(Job::SaveTo));
            }
        }
    }
    fn save_to(&mut self, p: PathBuf) {
        match project::save(&p, &self.tl, &self.pool, &self.lost) {
            Ok(()) => {
                self.remember(&p);
                self.path = Some(p);
                self.dirty = false;
                self.say("Проект сохранён");
            }
            Err(e) => self.fail(e.to_string()),
        }
    }
    fn remember(&mut self, p: &Path) {
        self.prefs.recent.retain(|r| r != p);
        self.prefs.recent.insert(0, p.to_owned());
        self.prefs.recent.truncate(6);
        self.save_prefs();
    }
    pub fn save_prefs(&self) {
        if let (Some(p), Ok(b)) = (prefs_path(), serde_json::to_vec_pretty(&self.prefs)) {
            let _ = std::fs::write(p, b);
        }
    }
    /// Имя для нового файла: по проекту или по первому видео на линейке.
    pub fn default_name(&self) -> String {
        let p = self.path.clone().or_else(|| self.tl.clips().next().and_then(|(_, c)| self.pool.get(&c.media)).map(|m| m.path.clone()));
        p.and_then(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned())).unwrap_or("Новый проект".into())
    }
    pub fn source_dir(&self) -> Option<PathBuf> {
        self.tl.clips().next().and_then(|(_, c)| self.pool.get(&c.media)).and_then(|m| m.path.parent().map(|p| p.to_owned()))
    }
    fn autosave(&mut self, now: bool) {
        if self.autosave_at.is_some_and(|t| now || t.elapsed().as_secs_f32() > 2.0) {
            self.autosave_at = None;
            if self.tl.is_empty() {
                return;
            }
            if self.auto_file.is_none() {
                let t = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
                let name: String = self.default_name().chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).take(40).collect();
                self.auto_file = autosave_dir().map(|d| d.join(format!("{t}_{name}.vcproj")));
            }
            if let Some(p) = &self.auto_file {
                let _ = project::save(p, &self.tl, &self.pool, &self.lost);
            }
        }
    }
    fn leave(&mut self, what: After) {
        if self.dirty && !self.tl.is_empty() {
            self.ask = Some(what);
        } else {
            self.go(what);
        }
    }
    fn go(&mut self, what: After) {
        match what {
            After::New => {
                self.autosave(true);
                self.reset(Timeline::default(), Pool::new(), Lost::new());
            }
            After::Project(p, temp) => {
                self.autosave(true);
                self.load_project(p, temp);
            }
        }
    }

    fn run_jobs(&mut self) {
        while let Ok(j) = self.rx.try_recv() {
            match j {
                Job::Opened { path, at, res } => {
                    self.busy -= 1;
                    match res {
                        Ok(m) => {
                            let m = Arc::new(m);
                            let mut p = (*self.pool).clone();
                            p.insert(m.id, m.clone());
                            self.pool = Arc::new(p);
                            self.place(&m, at);
                        }
                        Err(e) => self.fail(format!("{}: {e}", path.file_name().unwrap_or_default().to_string_lossy())),
                    }
                }
                Job::Project { path, temp, res } => {
                    self.busy -= 1;
                    match res {
                        Ok(l) => {
                            self.reset(l.tl, l.pool, l.lost);
                            if temp {
                                self.dirty = true;
                                self.auto_file = Some(path);
                            } else {
                                self.remember(&path);
                                self.path = Some(path);
                            }
                            let n = self.lost.len();
                            if let Some(m) = self.lost.values().next() {
                                let more = if n > 1 { format!(" и ещё {}", n - 1) } else { String::new() };
                                self.fail(format!("Не найден файл {}{more}. Щёлкни по его клипу правой кнопкой, чтобы указать, где он теперь", m.display()));
                            } else if let Some(s) = l.shorter.first() {
                                self.fail(format!("Файл {s} стал короче, чем был при монтаже. Проверь концы его клипов"));
                            }
                        }
                        Err(e) => self.fail(e.to_string()),
                    }
                }
                Job::Files(f) => self.open_files(f, None),
                Job::Found { id, res } => match res {
                    Ok(m) => {
                        let fits = self.tl.clips().filter(|(_, c)| c.media == id).all(|(_, c)| m.video.iter().map(|v| v.stream).chain(m.audio.iter().map(|a| a.stream)).any(|s| s == c.stream) && c.src + c.dur <= m.dur + SEC / 20);
                        if fits {
                            let mut p = (*self.pool).clone();
                            p.insert(id, Arc::new(m));
                            self.pool = Arc::new(p);
                            self.lost.remove(&id);
                            self.set_tl(self.tl.clone());
                        } else {
                            self.fail("Это другая запись: у неё не та длина или другие дорожки");
                        }
                    }
                    Err(e) => self.fail(e.to_string()),
                },
                Job::SaveTo(p) => self.save_to(p),
                Job::ExportTo(p) => {
                    if let Some(e) = &mut self.export {
                        e.set_path(p);
                    }
                }
            }
        }
    }

    // ---------- клавиатура ----------

    fn keys(&mut self, ctx: &Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let ev: Vec<_> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    Event::Key { key, pressed: true, repeat, modifiers, .. } => Some((*key, *modifiers, *repeat)),
                    _ => None,
                })
                .collect()
        });
        for (k, m, repeat) in ev {
            let (ctrl, shift, alt) = (m.command, m.shift, m.alt);
            if typing {
                // Сочетания буфера обмена у нас отключены (Windows считает Shift+Delete вырезанием),
                // поэтому в полях ввода вставку запрашиваем сами.
                if ctrl {
                    let c = match k {
                        Key::V => ViewportCommand::RequestPaste,
                        Key::C => ViewportCommand::RequestCopy,
                        Key::X => ViewportCommand::RequestCut,
                        _ => continue,
                    };
                    ctx.send_viewport_cmd(c);
                }
                continue;
            }
            if k == Key::Escape {
                if self.help {
                    self.help = false;
                } else if self.view.razor {
                    self.view.razor = false;
                } else {
                    self.sel.clear();
                }
                continue;
            }
            // Удерживать имеет смысл только перемещение, иначе одно нажатие удалит полмонтажа.
            if repeat && !matches!(k, Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Plus | Key::Equals | Key::Minus) {
                continue;
            }
            match (k, ctrl, shift) {
                (Key::Z, true, false) => self.step_history(true),
                (Key::Z, true, true) | (Key::Y, true, _) => self.step_history(false),
                (Key::S, true, _) => self.save(shift),
                (Key::O | Key::I, true, _) => self.pick_files(),
                (Key::N, true, _) => self.leave(After::New),
                (Key::M | Key::E, true, _) => self.open_export(),
                (Key::K, true, _) => self.split_here(),
                (Key::C, true, _) => self.copy(),
                (Key::X, true, _) => {
                    self.copy();
                    self.delete(false);
                }
                (Key::V, true, _) => self.paste(),
                (Key::A, true, _) => self.sel = self.tl.clips().map(|(_, c)| c.id).collect(),
                (_, true, _) => {}
                (Key::Space, ..) => self.toggle_play(),
                (Key::K, ..) => self.player.pause(),
                (Key::L, ..) => self.shuttle(1),
                (Key::J, ..) => self.shuttle(-1),
                (Key::ArrowLeft, _, s) => self.step(if s { -10 } else { -1 }),
                (Key::ArrowRight, _, s) => self.step(if s { 10 } else { 1 }),
                (Key::ArrowUp, ..) => self.jump(self.tl.edits(), false),
                (Key::ArrowDown, ..) => self.jump(self.tl.edits(), true),
                (Key::Home, ..) => {
                    self.seek(0);
                    self.view.follow = true;
                }
                (Key::End, ..) => {
                    self.seek(self.tl.dur());
                    self.view.follow = true;
                }
                (Key::I, ..) if alt => self.clear_marks(),
                (Key::I, ..) => self.mark(true),
                (Key::O, ..) => self.mark(false),
                (Key::X, ..) => self.clear_marks(),
                (Key::C | Key::B, ..) => self.view.razor = true,
                (Key::V, ..) => self.view.razor = false,
                (Key::S, ..) => self.view.snap = !self.view.snap,
                (Key::Q, ..) => self.trim_to_playhead(true),
                (Key::W, ..) => self.trim_to_playhead(false),
                (Key::Delete | Key::Backspace, _, s) => self.delete(s),
                (Key::M, _, false) => {
                    self.marker();
                }
                (Key::M, _, true) => self.jump(self.tl.markers.clone(), true),
                (Key::Plus | Key::Equals, ..) => self.view.zoom_by(1.5, None),
                (Key::Minus, ..) => self.view.zoom_by(1.0 / 1.5, None),
                (Key::Backslash, ..) => self.view.fit = true,
                (Key::F1, ..) => self.help = !self.help,
                _ => {}
            }
        }
    }
    pub fn marker(&mut self) {
        let t = self.here();
        self.edit(|l| l.toggle_marker(t));
    }
    pub fn clear_marks(&mut self) {
        self.edit(|l| (l.mark_in, l.mark_out) = (None, None));
    }
    fn open_export(&mut self) {
        if self.tl.is_empty() {
            return self.say("Сначала открой видео");
        }
        self.player.pause();
        self.export = Some(ExportDialog::new(self));
    }

    // ---------- окно ----------

    fn top_bar(&mut self, ui: &mut Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if text_button(ui, icon::OPEN, "Открыть", false, true).tip("Видео, звук или проект (Ctrl+O)").clicked() {
                self.pick_files();
            }
            ui.add_space(8.0);
            let some = !self.tl.is_empty();
            if icon_button(ui, icon::NEW, 15.0, false, some, "Новый проект (Ctrl+N)").clicked() {
                self.leave(After::New);
            }
            if icon_button(ui, icon::SAVE, 15.0, false, some, "Сохранить проект (Ctrl+S)").clicked() {
                self.save(false);
            }
            ui.add_space(8.0);
            if icon_button(ui, icon::UNDO, 15.0, false, self.hist.can_undo(), "Отменить (Ctrl+Z)").clicked() {
                self.step_history(true);
            }
            if icon_button(ui, icon::REDO, 15.0, false, self.hist.can_redo(), "Повторить (Ctrl+Shift+Z)").clicked() {
                self.step_history(false);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if text_button(ui, icon::EXPORT, "Экспорт", true, some).tip("Сохранить готовый ролик (Ctrl+E)").clicked() {
                    self.open_export();
                }
                ui.add_space(6.0);
                if icon_button(ui, icon::KEYS, 16.0, self.help, true, "Горячие клавиши (F1)").clicked() {
                    self.help = !self.help;
                }
                // Название по центру окна.
                if some {
                    let c = pos2(ui.ctx().content_rect().center().x, ui.max_rect().center().y);
                    let p = ui.painter().with_clip_rect(Rect::from_center_size(c, vec2(420.0, 40.0)));
                    let r = p.text(c, Align2::CENTER_CENTER, self.default_name(), bold(13.5), TEXT);
                    if self.dirty {
                        p.circle_filled(pos2(r.right() + 10.0, c.y + 1.0), 3.0, MUTED);
                    }
                }
            });
        });
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let hover = ui.input(|i| !i.raw.hovered_files.is_empty());
        let r = ui.max_rect().shrink(24.0);
        let box_ = Rect::from_center_size(r.center(), vec2(r.width().min(620.0), r.height().min(340.0)));
        let resp = ui.interact(box_, ui.scope_id().with("drop"), Sense::click());
        let lit = hover || resp.hovered();
        let glow = ui.ctx().animate_bool_with_time(resp.id.with("lit"), lit, 0.15);
        ui.painter().rect(box_, 18.0, mix(WELL, RAISED, glow), Stroke::new(1.5, mix(LINE, FAINT, glow)), StrokeKind::Inside);
        let c = box_.center();
        let p = ui.painter();
        p.text(c - vec2(0.0, 74.0), Align2::CENTER_CENTER, icon::FILM, icons(44.0), mix(FAINT, TEXT, glow));
        p.text(c - vec2(0.0, 18.0), Align2::CENTER_CENTER, if self.busy > 0 { "Открываю..." } else { "Перетащи сюда запись" }, bold(22.0), TEXT);
        p.text(c + vec2(0.0, 14.0), Align2::CENTER_CENTER, "или щёлкни, чтобы выбрать файл. Подойдут MP4, MKV, MOV, звук, даже запись на сутки", font(14.0), MUTED);
        if resp.clicked() {
            self.pick_files();
        }
        // Незаконченная работа важнее всего остального.
        // Ширину ряда узнаём из прошлой отрисовки, чтобы поставить его ровно по центру.
        let key = Id::unique("welcome_row");
        let w: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(0.0);
        let row = Rect::from_min_size(c + vec2(-w / 2.0, 55.0), vec2(box_.width(), 34.0));
        let mut open = None;
        let made = ui.scope_builder(UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)), |ui| {
            for (p, name) in &self.resume {
                if text_button(ui, icon::UNDO, name, false, true).tip("Продолжить этот монтаж").clicked() {
                    open = Some((p.clone(), true));
                }
            }
            for p in self.prefs.recent.iter().filter(|p| p.exists()).take(1) {
                let n: String = p.file_stem().unwrap_or_default().to_string_lossy().chars().take(22).collect();
                if text_button(ui, "", &n, false, true).tip(p.display().to_string()).clicked() {
                    open = Some((p.clone(), false));
                }
            }
        });
        if made.response.rect.width() != w {
            ui.data_mut(|d| d.insert_temp(key, made.response.rect.width()));
            ui.ctx().request_repaint();
        }
        if let Some((p, t)) = open {
            self.open_project(p, t);
        }
    }

    fn preview(&mut self, ui: &mut Ui) {
        let all = ui.available_rect_before_wrap();
        let empty = self.tl.is_empty();
        let area = Rect::from_min_max(all.min + vec2(6.0, 0.0), all.max - vec2(if empty { 6.0 } else { 3.0 }, 3.0));
        panel(ui, area);
        if empty {
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| self.welcome(ui));
            return;
        }
        heading(ui, pos2(area.left() + 16.0, area.top() + 20.0), "Просмотр", "");
        let note = format!("{}×{}   {} к/с", self.tl.w, self.tl.h, trim_num(self.tl.fps.hz()));
        ui.painter().text(pos2(area.right() - 16.0, area.top() + 20.0), Align2::RIGHT_CENTER, note, font(13.0), FAINT);

        let stage = Rect::from_min_max(pos2(area.left() + 14.0, area.top() + 38.0), pos2(area.right() - 14.0, area.bottom() - 84.0));
        let k = (stage.width() / self.tl.w as f32).min(stage.height() / self.tl.h as f32);
        let screen = Rect::from_center_size(stage.center(), vec2(self.tl.w as f32, self.tl.h as f32) * k);
        let (f, _) = self.player.frame();
        #[cfg(feature = "robot")]
        if let Some(f) = &f {
            self.frames_seen.insert(f.pts);
        }
        if let Some(f) = &f {
            // Отсвет кадра вокруг картинки. Он же даёт стеклу пульта, что преломлять.
            let halo = Rect::from_min_max(pos2(screen.left() - 90.0, screen.top() - 40.0), pos2(screen.right() + 90.0, area.bottom() + 24.0));
            ui.painter().with_clip_rect(area).add(PaintCallback { rect: halo, callback: Arc::new(self.screen.glow(f.clone(), 0.34)) });
        }
        ui.painter().rect_filled(screen, 0.0, Color32::BLACK);
        let resp = ui.interact(screen, ui.scope_id().with("screen"), Sense::click_and_drag());
        // Колесо приближает картинку под курсором: удобно рассмотреть деталь на стоп-кадре.
        if let Some(p) = resp.hover_pos() {
            let d = ui.input(|i| i.smooth_scroll_delta().y);
            if d != 0.0 {
                let z = (self.look.0 * (d * 0.004).exp()).clamp(1.0, 16.0);
                let at = (p - screen.center()) / screen.size();
                self.look.1 += at * (1.0 / self.look.0 - 1.0 / z);
                self.look.0 = z;
            }
        }
        if resp.dragged() && self.look.0 > 1.0 {
            self.look.1 -= resp.drag_delta() / screen.size() / self.look.0;
        }
        if resp.double_clicked() {
            self.look = (1.0, Vec2::ZERO);
        } else if resp.clicked() {
            self.toggle_play();
        }
        let lim = 0.5 - 0.5 / self.look.0;
        self.look.1 = self.look.1.clamp(Vec2::splat(-lim), Vec2::splat(lim));
        if let Some(f) = f {
            let uv = self.framing(&f, self.look.1, 0.5 / self.look.0);
            ui.painter().add(PaintCallback { rect: screen, callback: Arc::new(self.screen.paint(f, uv)) });
        }
        if self.look.0 > 1.01 {
            let r = Rect::from_min_size(screen.left_top() + vec2(12.0, 12.0), vec2(64.0, 28.0));
            ui.painter().add(crate::glass::plate(r, 14.0, crate::glass::CLEAR, 1.0));
            ui.painter().text(r.center(), Align2::CENTER_CENTER, format!("{:.0}%", self.look.0 * 100.0), bold(12.5), TEXT);
        }
        self.scrubber(ui, Rect::from_min_max(pos2(area.left() + 16.0, area.bottom() - 78.0), pos2(area.right() - 16.0, area.bottom() - 62.0)));
        self.transport(ui, Rect::from_min_max(pos2(area.left() + 16.0, area.bottom() - 60.0), pos2(area.right() - 16.0, area.bottom() - 6.0)));
    }

    /// Видимая часть кадра. Кадр вписан в размер проекта: у клипов другой формы по краям чёрные поля.
    pub fn framing(&self, f: &engine::video::Frame, c: Vec2, z: f32) -> [f32; 4] {
        let t = self.player.time().min(self.tl.dur() - 1);
        let v = self.tl.at(Lane::V, t).and_then(|c| self.pool.get(&c.media)).and_then(|m| m.video.clone());
        let (w, h) = v.map_or((f.av.w(), f.av.h()), |v| (v.w, v.h));
        let s = (self.tl.w as f32 / w as f32).min(self.tl.h as f32 / h as f32);
        let part = vec2(w as f32 * s / self.tl.w as f32, h as f32 * s / self.tl.h as f32);
        let uv = |x: f32, p: f32| (x + 0.5 - (1.0 - p) / 2.0) / p;
        [uv(c.x - z, part.x), uv(c.y - z, part.y), uv(c.x + z, part.x), uv(c.y + z, part.y)]
    }

    /// Полоска перемотки под картинкой: весь ролик целиком, независимо от масштаба линейки.
    fn scrubber(&mut self, ui: &mut Ui, r: Rect) {
        let resp = ui.interact(r, ui.scope_id().with("scrub"), Sense::click_and_drag());
        let dur = self.tl.dur().max(1);
        let to_x = |t: T| r.left() + (t as f64 / dur as f64) as f32 * r.width();
        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on() || resp.dragged()) {
            self.player.pause();
            self.seek((((p.x - r.left()) / r.width()).clamp(0.0, 1.0) as f64 * dur as f64) as T);
            self.view.follow = true;
        }
        let k = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || resp.dragged(), 0.12);
        let (y, h) = (r.center().y, 1.5 + k);
        let p = ui.painter();
        p.rect_filled(Rect::from_x_y_ranges(r.x_range(), y - h..=y + h), h, Color32::from_white_alpha(34));
        if let Some((a, b)) = self.tl.range() {
            p.rect_filled(Rect::from_x_y_ranges(to_x(a)..=to_x(b), y - h - 1.0..=y + h + 1.0), h, Color32::from_white_alpha(95));
        }
        for m in &self.tl.markers {
            p.circle_filled(pos2(to_x(*m), y), 2.5, YELLOW);
        }
        let x = to_x(self.player.time().min(dur));
        p.circle_filled(pos2(x, y), 5.0 + 1.5 * k, ACCENT);
    }

    /// Таймкод, который можно ввести с клавиатуры. `which` различает поля в просмотре и на линейке.
    pub fn timecode_field(&mut self, ui: &mut Ui, r: Rect, which: u8, size: f32) {
        let fps = self.tl.fps;
        if let Some((_, mut s)) = self.goto.take_if(|g| g.0 == which) {
            let e = ui.put(Rect::from_center_size(r.center(), vec2(r.width(), 28.0)), TextEdit::singleline(&mut s).font(bold(size - 1.0)).align(Align2::LEFT_CENTER));
            e.request_focus();
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                match parse_timecode(&s, fps) {
                    Some(t) => {
                        self.seek(t);
                        self.view.follow = true;
                    }
                    None => self.say("Время пишется так: 1:02:03 или 45,5"),
                }
                e.surrender_focus();
            } else if ui.input(|i| i.key_pressed(Key::Escape) || (i.pointer.any_pressed() && !e.hovered())) {
                e.surrender_focus();
            } else {
                self.goto = Some((which, s));
            }
            return;
        }
        let resp = ui.interact(r, ui.scope_id().with(("tc", which)), Sense::click()).on_hover_cursor(CursorIcon::Text);
        let col = if resp.hovered() { mix(ACCENT, Color32::WHITE, 0.35) } else { ACCENT };
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, timecode(self.player.time(), fps), bold(size), col);
        if resp.tip("Щёлкни, чтобы ввести время").clicked() {
            self.player.pause();
            self.goto = Some((which, String::new()));
        }
    }

    fn transport(&mut self, ui: &mut Ui, bar: Rect) {
        let fps = self.tl.fps;
        let sp = self.player.speed();
        self.timecode_field(ui, Rect::from_min_size(bar.min, vec2(136.0, bar.height())), 0, 17.0);
        ui.painter().text(bar.right_center(), Align2::RIGHT_CENTER, timecode(self.tl.dur(), fps), font(15.0), MUTED);

        // Пульт на стекле. В узком окне остаётся только главное.
        let wide = bar.width() > 720.0;
        // Ширину ряда кнопок знаем с прошлой отрисовки: по ней и размер стекла, и центровка.
        let key = Id::unique("transport").with(wide);
        let w: f32 = ui.data(|d| d.get_temp(key)).unwrap_or(390.0);
        let pill = Rect::from_center_size(bar.center(), vec2(w + 20.0, 50.0));
        ui.painter().add(crate::glass::plate(pill, 25.0, crate::glass::CLEAR, 1.0));
        let row = Rect::from_min_size(pill.min + vec2(10.0, 0.0), vec2(600.0, pill.height()));
        let made = ui.scope_builder(UiBuilder::new().max_rect(row).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if wide {
                if bracket(ui, true, self.tl.mark_in.is_some()).tip("Начало отрезка здесь (I)").clicked() {
                    self.mark(true);
                }
                if bracket(ui, false, self.tl.mark_out.is_some()).tip("Конец отрезка здесь (O)").clicked() {
                    self.mark(false);
                }
                ui.add_space(14.0);
            }
            if icon_button(ui, icon::PREV, 15.0, false, true, "К предыдущей склейке (↑)").clicked() {
                self.jump(self.tl.edits(), false);
            }
            if icon_button(ui, icon::LEFT, 15.0, false, true, "Кадр назад (←), 10 кадров - Shift+←").clicked() {
                self.step(-1);
            }
            let (r, resp) = ui.allocate_exact_size(vec2(52.0, 40.0), Sense::click());
            let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
            let press = if resp.is_pointer_button_down_on() { 0.95 } else { 1.0 };
            ui.painter().circle_filled(r.center(), 19.0 * press, mix(TEXT, Color32::WHITE, h));
            ui.painter().text(r.center(), Align2::CENTER_CENTER, if sp != 0 { icon::PAUSE } else { icon::PLAY }, icons(16.0), BG);
            if resp.tip("Воспроизвести или остановить (пробел). J, K, L - назад, стоп, вперёд").clicked() {
                self.toggle_play();
            }
            if icon_button(ui, icon::RIGHT, 15.0, false, true, "Кадр вперёд (→), 10 кадров - Shift+→").clicked() {
                self.step(1);
            }
            if icon_button(ui, icon::NEXT, 15.0, false, true, "К следующей склейке (↓)").clicked() {
                self.jump(self.tl.edits(), true);
            }
            if wide {
                ui.add_space(14.0);
                if icon_button(ui, icon::FLAG, 15.0, false, true, "Поставить или убрать метку (M)").clicked() {
                    self.marker();
                }
                if icon_button(ui, icon::CUT, 15.0, false, true, "Разрезать под указателем (Ctrl+K)").clicked() {
                    self.split_here();
                }
            }
        });
        let real = made.response.rect.width();
        if (real - w).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(key, real));
            ui.ctx().request_repaint();
        }
        if sp != 0 && sp != 1 {
            ui.painter().text(pos2(pill.right() + 14.0, bar.center().y), Align2::LEFT_CENTER, format!("{sp}×"), bold(15.0), ACCENT);
        }
    }

    fn overlays(&mut self, ctx: &Context) {
        if let Some((s, at, bad)) = self.toast.clone() {
            let life = if bad { 7.0 } else { 3.0 };
            let left = life - at.elapsed().as_secs_f32();
            if left <= 0.0 {
                self.toast = None;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                Area::new(Id::unique("toast")).order(Order::Tooltip).anchor(Align2::CENTER_TOP, vec2(0.0, 58.0)).show(ctx, |ui| {
                    let hit = ui.scope(|ui| {
                        on_glass(ui, crate::glass::MENU, 18.0, 0.0, |ui| {
                            Frame::new().inner_margin(Margin::symmetric(18, 10)).show(ui, |ui| {
                                ui.set_max_width(620.0);
                                ui.horizontal(|ui| {
                                    if bad {
                                        let (r, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                                        ui.painter().circle_filled(r.center(), 4.0, RED);
                                    }
                                    ui.add(Label::new(RichText::new(s).color(TEXT)).wrap());
                                });
                            });
                        })
                    });
                    if hit.response.interact(Sense::click()).clicked() {
                        self.toast = None;
                    }
                });
            }
        }
        if self.busy > 0 && !self.tl.is_empty() {
            Area::new(Id::unique("busy")).order(Order::Tooltip).anchor(Align2::CENTER_TOP, vec2(0.0, 58.0)).show(ctx, |ui| {
                on_glass(ui, crate::glass::MENU, 18.0, 0.0, |ui| Frame::new().inner_margin(Margin::symmetric(18, 10)).show(ui, |ui| ui.label("Открываю файл...")));
            });
        }
        if ctx.input(|i| !i.raw.hovered_files.is_empty()) && !self.tl.is_empty() {
            let r = ctx.content_rect();
            let p = ctx.layer_painter(LayerId::new(Order::Foreground, Id::unique("drop_hint")));
            p.rect_filled(r, 0.0, Color32::from_black_alpha(150));
            p.text(r.center(), Align2::CENTER_CENTER, "Отпусти: видео встанет в конец, звук - к указателю", bold(20.0), TEXT);
        }
        if self.help {
            self.help_window(ctx);
        }
        if let Some(what) = self.ask.clone() {
            let m = Modal::new(Id::unique("ask")).frame(crate::theme::sheet()).backdrop_color(Color32::from_black_alpha(90)).show(ctx, |ui| on_glass(ui, crate::glass::SHEET, 24.0, 24.0, |ui| {
                ui.set_width(380.0);
                ui.label(RichText::new("Сохранить проект?").font(bold(18.0)));
                ui.label(RichText::new("В нём есть несохранённые изменения.").color(MUTED));
                ui.add_space(8.0);
                let mut act = None;
                ui.horizontal(|ui| {
                    if text_button(ui, "", "Сохранить", true, true).clicked() {
                        act = Some(0);
                    }
                    if text_button(ui, "", "Не сохранять", false, true).clicked() {
                        act = Some(1);
                    }
                    if text_button(ui, "", "Отмена", false, true).clicked() {
                        act = Some(2);
                    }
                });
                act
            }));
            match (m.inner, m.should_close()) {
                (Some(0), _) => {
                    self.ask = None;
                    // Новый проект начнём, только если сохранение удалось сразу; иначе пользователь выберет имя и повторит.
                    let known = self.path.is_some();
                    self.save(false);
                    if known && !self.dirty {
                        self.go(what);
                    }
                }
                (Some(1), _) => {
                    self.ask = None;
                    self.go(what);
                }
                (Some(_), _) | (_, true) => self.ask = None,
                _ => {}
            }
        }
    }

    fn help_window(&mut self, ctx: &Context) {
        const K: [(&str, &[(&str, &str)]); 4] = [
            ("Просмотр", &[("Пробел", "Воспроизвести, остановить"), ("← →", "Кадр назад, вперёд"), ("Shift + ← →", "10 кадров"), ("J K L", "Назад, стоп, вперёд (ещё раз - быстрее)"), ("↑ ↓", "К склейке"), ("Home End", "В начало, в конец")]),
            ("Нарезка", &[("Ctrl + K", "Разрезать под указателем"), ("C, V", "Лезвие, выделение"), ("Q, W", "Отрезать начало, конец клипа до указателя"), ("Delete", "Удалить, оставив пустоту"), ("Shift + Delete", "Удалить и сомкнуть"), ("Alt + щелчок", "Выбрать только звук или только видео")]),
            ("Отрезок", &[("I, O", "Начало и конец отрезка"), ("X", "Снять отрезок"), ("M", "Поставить или убрать метку"), ("Shift + M", "К следующей метке")]),
            ("Таймлайн", &[("Колесо", "Масштаб под курсором"), ("Shift + колесо", "Прокрутка"), ("\\", "Показать всё"), ("Alt + колесо", "Прокрутка дорожек"), ("S", "Прилипание"), ("Ctrl + Z", "Отменить"), ("Ctrl + E", "Экспорт")]),
        ];
        let m = Modal::new(Id::unique("help")).frame(crate::theme::sheet()).backdrop_color(Color32::from_black_alpha(90)).show(ctx, |ui| on_glass(ui, crate::glass::SHEET, 24.0, 24.0, |ui| {
            ui.set_width(760.0);
            ui.label(RichText::new("Горячие клавиши").font(bold(18.0)));
            ui.add_space(6.0);
            ui.columns(2, |cols| {
                for (i, (title, rows)) in K.iter().enumerate() {
                    let ui = &mut cols[i % 2];
                    ui.spacing_mut().interact_size.y = 20.0;
                    ui.label(RichText::new(*title).font(bold(14.0)).color(TEXT));
                    for (k, d) in *rows {
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(112.0, 18.0), Sense::hover());
                            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, *k, bold(13.0), TEXT);
                            ui.add(Label::new(RichText::new(*d).color(MUTED).size(13.0)).wrap());
                        });
                    }
                    ui.add_space(10.0);
                }
            });
        }));
        if m.should_close() {
            self.help = false;
        }
    }

    fn meters_tick(&mut self, dt: f32) {
        let p = self.player.peaks();
        self.meters.resize_with(self.tl.tracks.len() + 1, Meter::default);
        // Падение 30 дБ в секунду, пик держится полторы.
        let k = 10f32.powf(-30.0 * dt / 20.0);
        for (i, m) in self.meters.iter_mut().enumerate() {
            let v = p.get(i).copied().unwrap_or([0.0; 2]);
            for c in 0..2 {
                m.now[c] = v[c].max(m.now[c] * k);
                m.since[c] += dt;
                if v[c] >= m.hold[c] || m.since[c] > 1.5 {
                    m.hold[c] = m.now[c];
                    m.since[c] = 0.0;
                }
            }
            m.clip = if v[0].max(v[1]) >= 1.0 { 2.0 } else { (m.clip - dt).max(0.0) };
        }
        if self.meters.iter().any(|m| m.now[0].max(m.now[1]) > 0.0005 || m.clip > 0.0) {
            self.ctx.request_repaint();
        }
    }
}

pub fn trim_num(v: f64) -> String {
    let s = format!("{v:.2}").replace('.', ",");
    s.trim_end_matches('0').trim_end_matches(',').to_owned()
}

/// Скобка начала или конца отрезка.
fn bracket(ui: &mut Ui, start: bool, on: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let k = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    if k > 0.0 {
        ui.painter().rect_filled(r, 8.0, Color32::from_white_alpha((22.0 * k) as u8));
    }
    let (c, d) = (r.center(), if start { 1.0 } else { -1.0 });
    let col = if on { ACCENT } else { mix(Color32::from_gray(208), Color32::WHITE, k) };
    let p = |x: f32, y: f32| c + vec2(x * d, y);
    ui.painter().line(vec![p(1.0, -7.0), p(-3.0, -7.0), p(-3.0, 7.0), p(1.0, 7.0)], Stroke::new(1.6, col));
    ui.painter().add(Shape::convex_polygon(vec![p(1.0, -3.5), p(5.0, 0.0), p(1.0, 3.5)], col, Stroke::NONE));
    resp
}

impl eframe::App for App {
    #[cfg(feature = "robot")]
    fn raw_input_hook(&mut self, ctx: &Context, raw: &mut RawInput) {
        if let Some(mut r) = self.robot.take() {
            r.drive(ctx, raw, self);
            self.robot = Some(r);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.run_jobs();
        self.player.tick();
        if self.export.is_none() && self.ask.is_none() {
            self.keys(&ctx);
            let files: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).filter(|p| !p.as_os_str().is_empty()).collect());
            if !files.is_empty() {
                self.open_files(files, None);
            }
        }
        if self.player.speed() != 0 {
            ctx.request_repaint();
        }
        self.meters_tick(ctx.input(|i| i.stable_dt).min(0.1));

        Panel::top("top").exact_size(48.0).show_separator_line(false).frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(10, 0))).show(ui, |ui| self.top_bar(ui));
        Panel::bottom("timeline")
            .resizable(true)
            .show_separator_line(false)
            .default_size((ui.available_height() * 0.40).clamp(276.0, 420.0))
            .size_range(210.0..=ui.available_height() - 250.0)
            .frame(Frame::new().fill(BG))
            .show(ui, |ui| self.timeline(ui));
        if !self.tl.is_empty() {
            Panel::right("mixer").exact_size(self.mixer_width()).resizable(false).show_separator_line(false).frame(Frame::new().fill(BG)).show(ui, |ui| self.mixer(ui));
        }
        CentralPanel::default().frame(Frame::new().fill(BG)).show(ui, |ui| self.preview(ui));

        self.export_window(&ctx);
        self.overlays(&ctx);

        if !ctx.input(|i| i.pointer.any_down()) {
            self.settle();
        }
        self.autosave(false);
        if self.autosave_at.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        let title = if self.tl.is_empty() { "SimpleVideoCutter".into() } else { format!("{} - SimpleVideoCutter", self.default_name()) };
        if title != self.title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        if let Some(e) = &mut self.export {
            e.stop();
        }
        self.settle();
        self.autosave(true);
    }
}
pub use egui::Key;
