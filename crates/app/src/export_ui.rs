//! Окно экспорта: готовые варианты слева, подробности справа, затем ход работы и результат.
use crate::app::{App, Job, trim_num};
use crate::theme::*;
use crate::timeline::track_name;
use crate::win;
use eframe::egui::{self, *};
use engine::export::*;
use engine::model::Scene;
use engine::time::*;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct Preset {
    icon: &'static str,
    title: &'static str,
    note: &'static str,
}
const PRESETS: [Preset; 5] = [
    Preset { icon: icon::FILM, title: "Full HD, 60 кадров", note: "H.264, высокое качество" },
    Preset { icon: icon::EXPORT, title: "Discord, до 10 МБ", note: "Без подписки Nitro" },
    Preset { icon: icon::EXPORT, title: "Discord, до 50 МБ", note: "С Nitro Basic" },
    Preset { icon: icon::EXPORT, title: "Telegram", note: "Full HD, файл полегче" },
    Preset { icon: icon::MUSIC, title: "Только звук", note: "MP3, WAV, M4A, FLAC" },
];
const MB: u64 = 1 << 20;

#[derive(Clone, Copy, PartialEq)]
enum Quality {
    High,
    Medium,
    Small,
    Kbps(i64),
    Size(u64),
}

struct Running {
    pr: Arc<Progress>,
    res: Arc<Mutex<Option<engine::Result<Report>>>>,
    since: Instant,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub struct ExportDialog {
    preset: usize,
    video: bool,
    /// Меньшая сторона кадра, 0 - как в проекте.
    side: i32,
    /// `None` - как в проекте.
    fps: Option<Fps>,
    codec: VCodec,
    quality: Quality,
    gpu: bool,
    ext: &'static str,
    sound: bool,
    acodec: ACodec,
    akbps: i64,
    track: Option<usize>,
    part: bool,
    dir: PathBuf,
    name: String,
    run: Option<Running>,
    done: Option<Result<Report, String>>,
}

impl ExportDialog {
    pub fn new(a: &App) -> Self {
        let dir = a.prefs.export_dir.clone().filter(|d| d.is_dir()).or_else(|| a.source_dir()).unwrap_or_else(|| PathBuf::from("."));
        let mut d = ExportDialog {
            preset: 0,
            video: true,
            side: 1080,
            fps: Some(Fps::new(60, 1)),
            codec: VCodec::H264,
            quality: Quality::High,
            gpu: true,
            ext: "mp4",
            sound: true,
            acodec: ACodec::Aac,
            akbps: 192,
            track: None,
            part: a.tl.range().is_some(),
            dir,
            name: String::new(),
            run: None,
            done: None,
        };
        d.name = format!("{}_ролик", a.default_name());
        d.apply(a.prefs.preset.min(PRESETS.len() - 1));
        if a.tl.video.is_empty() {
            d.apply(4);
        }
        d.free_name();
        d
    }
    fn apply(&mut self, p: usize) {
        self.preset = p;
        (self.video, self.sound, self.codec, self.side, self.fps, self.gpu, self.ext, self.acodec, self.akbps, self.track) = (true, true, VCodec::H264, 1080, Some(Fps::new(60, 1)), true, "mp4", ACodec::Aac, 192, None);
        self.quality = match p {
            0 => Quality::High,
            1 => Quality::Size(10),
            2 => Quality::Size(50),
            3 => Quality::Medium,
            _ => {
                (self.video, self.ext, self.acodec, self.akbps) = (false, "mp3", ACodec::Mp3, 256);
                Quality::High
            }
        };
        if let Quality::Size(_) = self.quality {
            // Когда важен каждый мегабайт, процессор сжимает заметно аккуратнее видеокарты.
            (self.gpu, self.akbps) = (false, 128);
        }
    }
    pub fn set_path(&mut self, p: PathBuf) {
        if let Some(d) = p.parent() {
            self.dir = d.to_owned();
        }
        if let Some(s) = p.file_stem() {
            self.name = s.to_string_lossy().into_owned();
        }
    }
    fn path(&self) -> PathBuf {
        let bad = |c: char| r#"\/:*?"<>|"#.contains(c) || c.is_control();
        let n: String = self.name.trim().trim_end_matches('.').chars().map(|c| if bad(c) { '_' } else { c }).collect();
        self.dir.join(format!("{}.{}", if n.is_empty() { "ролик" } else { &n }, self.ext))
    }
    /// Подбирает имя, которого ещё нет: прошлые ролики не затираем молча.
    fn free_name(&mut self) {
        let base = self.name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches(' ').to_owned();
        let mut i = 2;
        while self.path().exists() && i < 1000 {
            self.name = format!("{base} {i}");
            i += 1;
        }
    }
    fn range(&self, s: &Scene) -> (T, T) {
        s.tl.range().filter(|_| self.part).map_or((0, s.tl.dur()), |(a, b)| (a, b.min(s.tl.dur())))
    }
    /// Настройки для движка или понятная причина, почему так нельзя.
    fn settings(&self, s: &Scene) -> Result<Settings, String> {
        let range = self.range(s);
        let dur = range.1 - range.0;
        if dur <= 0 {
            return Err("Отрезок пустой".into());
        }
        let audio = self.sound.then_some(AudioOut { codec: self.acodec, kbps: self.akbps, track: self.track });
        let akbps = if self.sound { self.akbps } else { 0 };
        let video = if self.video {
            let (pw, ph) = (s.tl.w, s.tl.h);
            let (w, h) = frame_size(pw, ph, self.side);
            let fps = self.fps.unwrap_or(s.tl.fps);
            let (w, h, fps, rate) = match self.quality {
                Quality::Size(mb) => {
                    // Разрешение подбирает сама программа, но не больше выбранного.
                    let (w, h, fps, _) = fit(dur, mb * MB, (w, h), fps, akbps).ok_or_else(|| format!("{} видео не поместится в {mb} МБ: укороти ролик или выбери размер больше", human(dur)))?;
                    (w, h, fps, Rate::MaxBytes(mb * MB))
                }
                q => {
                    let good = good_kbps(self.codec, w, h, fps);
                    let k = match q {
                        Quality::Medium => good * 6 / 10,
                        Quality::Small => good * 3 / 10,
                        Quality::Kbps(k) => k,
                        _ => good,
                    };
                    (w, h, fps, Rate::Kbps(k))
                }
            };
            Some(VideoOut { codec: self.codec, w, h, fps, rate, gpu: self.gpu })
        } else {
            None
        };
        if video.is_none() && audio.is_none() {
            return Err("Включи видео или звук".into());
        }
        Ok(Settings { path: self.path(), range, video, audio })
    }

    fn start(&mut self, app: &App, s: Settings) {
        let (pr, res) = (Arc::new(Progress::default()), Arc::new(Mutex::new(None)));
        let (p, r, scene, ctx) = (pr.clone(), res.clone(), app.scene(), app.ctx.clone());
        let thread = std::thread::spawn(move || {
            let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&scene, &s, &p))).unwrap_or_else(|_| Err(engine::Error::msg("Внутренняя ошибка при экспорте")));
            *r.lock().unwrap() = Some(out);
            ctx.request_repaint();
        });
        self.run = Some(Running { pr, res, since: Instant::now(), thread: Some(thread) });
    }
    /// Программу закрывают: останавливаем экспорт, чтобы не оставить обрывок файла.
    pub fn stop(&mut self) {
        if let Some(r) = &mut self.run {
            r.pr.cancel.store(true, Relaxed);
            if let Some(t) = r.thread.take() {
                let _ = t.join();
            }
        }
    }
}

/// Размер кадра с нужной меньшей стороной и формой, как у проекта.
fn frame_size(w: i32, h: i32, side: i32) -> (i32, i32) {
    let even = |v: f64| ((v / 2.0).round() as i32 * 2).max(16);
    if side == 0 {
        return (even(w as f64), even(h as f64));
    }
    let k = side as f64 / w.min(h) as f64;
    (even(w as f64 * k), even(h as f64 * k))
}

/// Что получится: пары «название - значение».
fn facts(s: &Settings) -> Vec<(&'static str, String)> {
    let secs = to_secs(s.range.1 - s.range.0);
    let a = s.audio.as_ref().map_or(0.0, |a| match a.codec {
        ACodec::Wav => 1536.0,
        ACodec::Flac => 800.0,
        _ => a.kbps as f64,
    });
    let mut v = vec![("Длина", human(s.range.1 - s.range.0))];
    if let Some(x) = &s.video {
        v.push(("Кадр", format!("{}×{}", x.w, x.h)));
        v.push(("Частота", format!("{} к/с", trim_num(x.fps.hz()))));
    }
    v.push(match s.video.as_ref().map(|x| x.rate) {
        Some(Rate::MaxBytes(b)) => ("Размер", format!("до {}", size_text(b as f64))),
        Some(Rate::Kbps(k)) => ("Размер", format!("примерно {}", size_text((k as f64 + a) * secs * 125.0))),
        None => ("Размер", format!("примерно {}", size_text(a * secs * 125.0))),
    });
    v
}
fn summary(ui: &mut Ui, s: &Settings) {
    for (k, v) in facts(s) {
        let (r, _) = ui.allocate_exact_size(vec2(268.0, 20.0), Sense::hover());
        ui.painter().text(r.left_center(), Align2::LEFT_CENTER, k, font(13.5), MUTED);
        ui.painter().text(r.right_center(), Align2::RIGHT_CENTER, v, bold(13.5), TEXT);
    }
}

fn size_text(bytes: f64) -> String {
    if bytes > 1e9 { format!("{} ГБ", trim_num(bytes / 1073741824.0)) } else if bytes > 1e7 { format!("{:.0} МБ", bytes / 1048576.0) } else { format!("{} МБ", trim_num(bytes / 1048576.0)) }
}

impl App {
    pub fn export_window(&mut self, ctx: &Context) {
        let Some(mut d) = self.export.take() else { return };
        // Забираем результат, когда поток закончил.
        let finished = d.run.as_ref().and_then(|r| r.res.lock().unwrap().take());
        if let Some(r) = finished {
            let cancelled = d.run.as_ref().is_some_and(|r| r.pr.cancel.load(Relaxed));
            d.run = None;
            d.done = match r {
                Ok(r) => Some(Ok(r)),
                Err(_) if cancelled => None,
                Err(e) => Some(Err(format!("{e:#}"))),
            };
        }
        let mut close = false;
        let wide = ctx.content_rect().width() > 1180.0 && d.run.is_none() && d.done.is_none();
        let m = Modal::new(Id::unique("export")).frame(crate::theme::sheet()).backdrop_color(Color32::from_black_alpha(90)).show(ctx, |ui| on_glass(ui, crate::glass::SHEET, 24.0, 24.0, |ui| {
            ui.set_width(if wide { 1080.0 } else if d.run.is_some() || d.done.is_some() { 560.0 } else { 790.0 });
            if d.run.is_some() {
                self.export_progress(ui, &mut d);
            } else if d.done.is_some() {
                close = self.export_done(ui, &mut d);
            } else {
                close = self.export_form(ui, &mut d, wide);
            }
        }));
        if (m.should_close() && d.run.is_none()) || close {
            return;
        }
        self.export = Some(d);
    }

    fn export_form(&mut self, ui: &mut Ui, d: &mut ExportDialog, wide: bool) -> bool {
        let scene = self.scene();
        ui.label(RichText::new("Экспорт").font(bold(20.0)));
        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(238.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                for (i, p) in PRESETS.iter().enumerate() {
                    if i < 4 && scene.tl.video.is_empty() {
                        continue;
                    }
                    let (r, resp) = ui.allocate_exact_size(vec2(238.0, 54.0), Sense::click());
                    let on = d.preset == i;
                    let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
                    ui.painter().rect_filled(r, 10.0, Color32::from_white_alpha(if on { 40 } else { (10.0 + 14.0 * h) as u8 }));
                    if on {
                        ui.painter().rect_stroke(r, 10.0, Stroke::new(1.5, Color32::from_white_alpha(200)), StrokeKind::Inside);
                    }
                    ui.painter().text(pos2(r.left() + 26.0, r.center().y), Align2::CENTER_CENTER, p.icon, icons(18.0), if on { Color32::WHITE } else { MUTED });
                    ui.painter().text(pos2(r.left() + 50.0, r.top() + 18.0), Align2::LEFT_CENTER, p.title, bold(14.0), TEXT);
                    ui.painter().text(pos2(r.left() + 50.0, r.top() + 37.0), Align2::LEFT_CENTER, p.note, font(12.5), MUTED);
                    if resp.clicked() {
                        d.apply(i);
                        d.free_name();
                    }
                }
            });
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.set_width(520.0);
                Grid::new("export_grid").num_columns(2).spacing(vec2(16.0, 9.0)).min_col_width(110.0).show(ui, |ui| self.export_rows(ui, d, &scene));
            });
            if wide {
                ui.vertical(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(268.0, 268.0 * (self.tl.h as f32 / self.tl.w as f32).min(1.2)), Sense::hover());
                    let k = (r.width() / self.tl.w as f32).min(r.height() / self.tl.h as f32);
                    let v = Rect::from_center_size(r.center(), vec2(self.tl.w as f32, self.tl.h as f32) * k);
                    ui.painter().rect_filled(v, 0.0, Color32::BLACK);
                    if let Some(f) = self.player.frame().0.filter(|_| d.video) {
                        let uv = self.framing(&f, Vec2::ZERO, 0.5);
                        ui.painter().add(PaintCallback { rect: v, callback: Arc::new(self.screen.paint(f, uv)) });
                    } else {
                        ui.painter().text(v.center(), Align2::CENTER_CENTER, icon::MUSIC, icons(34.0), FAINT);
                    }
                    if let Ok(s) = d.settings(&scene) {
                        ui.add_space(4.0);
                        summary(ui, &s);
                    }
                });
            }
        });
        ui.add_space(6.0);
        ui.separator();
        let set = d.settings(&scene);
        match &set {
            Err(e) => {
                ui.label(RichText::new(e).color(YELLOW));
            }
            Ok(s) if !wide => {
                ui.horizontal(|ui| {
                    for (k, v) in facts(s) {
                        ui.label(RichText::new(format!("{k}: {v}")).size(13.0).color(MUTED));
                        ui.add_space(6.0);
                    }
                });
            }
            _ => {}
        }
        let mut close = false;
        ui.horizontal(|ui| {
            let exists = d.path().exists();
            if exists {
                ui.label(RichText::new("Файл с таким именем уже есть, он будет заменён").color(YELLOW).size(13.0));
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if text_button(ui, icon::EXPORT, "Сохранить", true, set.is_ok()).clicked() {
                    if let Ok(s) = set {
                        self.prefs.preset = d.preset;
                        self.prefs.export_dir = Some(d.dir.clone());
                        self.save_prefs();
                        d.start(self, s);
                    }
                }
                if text_button(ui, "", "Отмена", false, true).clicked() {
                    close = true;
                }
            });
        });
        close
    }

    fn export_rows(&mut self, ui: &mut Ui, d: &mut ExportDialog, scene: &Scene) {
        let label = |ui: &mut Ui, s: &str| {
            ui.label(RichText::new(s).color(MUTED));
        };
        fn combo<V: PartialEq + Clone>(ui: &mut Ui, id: &str, w: f32, v: &mut V, items: &[(V, String)]) -> bool {
            let cur = items.iter().find(|i| i.0 == *v).map_or("Своё".to_owned(), |i| i.1.clone());
            let before = v.clone();
            ComboBox::from_id_salt(id).width(w).selected_text(cur).show_ui(ui, |ui| {
                menu(ui, |ui| {
                    for (x, s) in items {
                        ui.selectable_value(v, x.clone(), s);
                    }
                })
            });
            before != *v
        }
        label(ui, "Имя файла");
        ui.horizontal(|ui| {
            ui.add(TextEdit::singleline(&mut d.name).desired_width(290.0).margin(vec2(8.0, 6.0)));
            ui.label(RichText::new(format!(".{}", d.ext)).color(MUTED));
        });
        ui.end_row();
        label(ui, "Папка");
        ui.horizontal(|ui| {
            let s = d.dir.display().to_string();
            let s = s.trim_start_matches(r"\\?\");
            let n = s.chars().count();
            let short = if n > 38 { format!("...{}", s.chars().skip(n - 36).collect::<String>()) } else { s.to_owned() };
            ui.label(short).tip(s);
            if text_button(ui, "", "Изменить", false, true).clicked() {
                let p = d.path();
                self.job(move || rfd::FileDialog::new().set_title("Куда сохранить").set_directory(p.parent()?).set_file_name(p.file_name()?.to_string_lossy()).save_file().map(Job::ExportTo));
            }
        });
        ui.end_row();
        if let Some((a, b)) = scene.tl.range() {
            label(ui, "Что сохранить");
            combo(ui, "part", 290.0, &mut d.part, &[(true, format!("Отрезок I-O, {}", human(b - a))), (false, format!("Весь ролик, {}", human(scene.tl.dur())))]);
            ui.end_row();
        }
        if d.video {
            let sized = matches!(d.quality, Quality::Size(_));
            label(ui, "Качество");
            ui.horizontal(|ui| {
                let k = match d.quality {
                    Quality::High => 0,
                    Quality::Medium => 1,
                    Quality::Small => 2,
                    Quality::Kbps(_) => 3,
                    Quality::Size(_) => 4,
                };
                let mut n = k;
                combo(ui, "quality", 190.0, &mut n, &[(0, "Высокое".into()), (1, "Среднее".into()), (2, "Маленький файл".into()), (3, "Свой битрейт".into()), (4, "Точный размер".into())]);
                if n != k {
                    d.quality = [Quality::High, Quality::Medium, Quality::Small, Quality::Kbps(12000), Quality::Size(25)][n];
                }
                match &mut d.quality {
                    Quality::Kbps(k) => {
                        ui.add(DragValue::new(k).range(200..=200_000).speed(100).suffix(" кбит/с"));
                    }
                    Quality::Size(m) => {
                        ui.add(DragValue::new(m).range(1..=4000).speed(0.5).suffix(" МБ"));
                    }
                    _ => {}
                }
            });
            ui.end_row();
            label(ui, if sized { "Кадр, не больше" } else { "Кадр" });
            let name = |s: i32| {
                let (w, h) = frame_size(scene.tl.w, scene.tl.h, s);
                format!("{w}×{h}")
            };
            combo(ui, "side", 190.0, &mut d.side, &[(0, format!("Как в проекте, {}", name(0))), (2160, name(2160)), (1440, name(1440)), (1080, name(1080)), (720, name(720)), (480, name(480))]);
            ui.end_row();
            label(ui, "Кадров в секунду");
            combo(ui, "fps", 190.0, &mut d.fps, &[(None, format!("Как в проекте, {}", trim_num(scene.tl.fps.hz()))), (Some(Fps::new(60, 1)), "60".into()), (Some(Fps::new(30, 1)), "30".into()), (Some(Fps::new(120, 1)), "120".into()), (Some(Fps::new(50, 1)), "50".into()), (Some(Fps::new(25, 1)), "25".into()), (Some(Fps::new(24, 1)), "24".into())]);
            ui.end_row();
            label(ui, "Формат");
            ui.horizontal(|ui| {
                combo(ui, "codec", 190.0, &mut d.codec, &[(VCodec::H264, "H.264, открывается везде".into()), (VCodec::H265, "H.265, файл меньше".into()), (VCodec::Av1, "AV1, ещё меньше, долго".into())]);
                let mut kinds = vec![("mp4", "MP4".to_owned()), ("mkv", "MKV".into())];
                // AV1 в MOV не записать.
                if d.codec == VCodec::Av1 {
                    d.ext = if d.ext == "mov" { "mp4" } else { d.ext };
                } else {
                    kinds.insert(1, ("mov", "MOV".into()));
                }
                combo(ui, "ext", 74.0, &mut d.ext, &kinds);
            });
            ui.end_row();
            label(ui, "Кодировать");
            combo(ui, "gpu", 190.0, &mut d.gpu, &[(true, "Видеокартой, быстрее".into()), (false, "Процессором, аккуратнее".into())]);
            ui.end_row();
        }
        label(ui, "Звук");
        ui.horizontal(|ui| {
            // Без видео звук выключить нельзя: сохранять было бы нечего.
            let mut pick = if d.sound { Some(d.track) } else { None };
            let mut items: Vec<(Option<Option<usize>>, String)> = vec![(Some(None), "Всё вместе".into())];
            items.extend(scene.tl.tracks.iter().enumerate().filter(|(_, t)| !t.clips.is_empty()).map(|(i, t)| (Some(Some(i)), format!("Только «{}»", track_name(t, i)))));
            if d.video {
                items.push((None, "Без звука".into()));
            }
            combo(ui, "track", 190.0, &mut pick, &items);
            d.sound = pick.is_some();
            d.track = pick.flatten();
            if !d.video && combo(ui, "acodec", 74.0, &mut d.acodec, &[(ACodec::Mp3, "MP3".into()), (ACodec::Wav, "WAV".into()), (ACodec::Aac, "M4A".into()), (ACodec::Flac, "FLAC".into()), (ACodec::Opus, "OPUS".into())]) {
                d.ext = match d.acodec {
                    ACodec::Mp3 => "mp3",
                    ACodec::Wav => "wav",
                    ACodec::Aac => "m4a",
                    ACodec::Flac => "flac",
                    ACodec::Opus => "opus",
                };
                d.free_name();
            }
            if d.sound && !matches!(d.acodec, ACodec::Wav | ACodec::Flac) {
                combo(ui, "akbps", 104.0, &mut d.akbps, &[96, 128, 192, 256, 320].map(|k| (k, format!("{k} кбит/с"))));
            }
        });
        ui.end_row();
    }

    fn export_progress(&mut self, ui: &mut Ui, d: &mut ExportDialog) {
        let scene = self.scene();
        let (a, b) = d.range(&scene);
        let r = d.run.as_ref().unwrap();
        let k = (r.pr.done.load(Relaxed) as f64 / (b - a).max(1) as f64).clamp(0.0, 1.0);
        let el = r.since.elapsed().as_secs_f64();
        ui.label(RichText::new("Сохраняю ролик").font(bold(20.0)));
        ui.add_space(10.0);
        let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 10.0), Sense::hover());
        ui.painter().rect_filled(bar, 5.0, Color32::from_white_alpha(30));
        ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2((bar.width() * k as f32).max(10.0), 10.0)), 5.0, Color32::WHITE);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{:.0}%", k * 100.0)).font(bold(16.0)));
            let pass = r.pr.pass.load(Relaxed);
            let mut t = if pass > 0 { format!("Подгоняю под размер, попытка {}", pass + 1) } else { String::new() };
            if k > 0.02 && el > 1.0 && pass == 0 {
                t = format!("осталось примерно {}  ·  скорость {}×", human(secs(el / k - el)), trim_num((to_secs(b - a) * k / el * 10.0).round() / 10.0));
            }
            ui.label(RichText::new(t).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                let stopping = r.pr.cancel.load(Relaxed);
                if text_button(ui, "", if stopping { "Останавливаю..." } else { "Отменить" }, false, !stopping).clicked() {
                    r.pr.cancel.store(true, Relaxed);
                }
            });
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(80));
    }

    fn export_done(&mut self, ui: &mut Ui, d: &mut ExportDialog) -> bool {
        let mut close = false;
        match d.done.clone().unwrap() {
            Ok(r) => {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::CHECK).font(icons(20.0)).color(GREEN));
                    ui.label(RichText::new("Готово").font(bold(20.0)));
                });
                ui.add_space(4.0);
                ui.label(RichText::new(r.path.file_name().unwrap_or_default().to_string_lossy()).size(15.0));
                let who = if r.encoder.is_empty() { String::new() } else if r.encoder.starts_with("lib") { ", кодировал процессор".into() } else { ", кодировала видеокарта".into() };
                ui.label(RichText::new(format!("{}, за {}{who}", size_text(r.bytes as f64), if r.secs < 60.0 { format!("{} с", trim_num((r.secs * 10.0).round() / 10.0)) } else { human(secs(r.secs)) })).color(MUTED));
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if text_button(ui, icon::COPY, "Скопировать файл", true, true).tip("Потом открой чат в Discord или Telegram и нажми Ctrl+V").clicked() {
                        if win::copy_file(&r.path) {
                            self.say("Файл в буфере: открой чат и нажми Ctrl+V");
                        } else {
                            self.fail("Буфер обмена занят другой программой, попробуй ещё раз");
                        }
                    }
                    if text_button(ui, icon::OPEN, "Показать в папке", false, true).clicked() {
                        win::reveal(&r.path);
                    }
                    if text_button(ui, "", "Закрыть", false, true).clicked() {
                        close = true;
                    }
                });
            }
            Err(e) => {
                ui.label(RichText::new("Не получилось сохранить").font(bold(20.0)).color(RED));
                ui.add_space(4.0);
                ui.add(Label::new(e).wrap());
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if text_button(ui, "", "Изменить настройки", true, true).clicked() {
                        d.done = None;
                    }
                    if text_button(ui, "", "Закрыть", false, true).clicked() {
                        close = true;
                    }
                });
            }
        }
        close
    }
}
