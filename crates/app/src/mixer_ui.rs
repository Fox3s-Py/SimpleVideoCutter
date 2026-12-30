//! Микшер каналов, как в Premiere: в каждом канале сверху ячейки эффектов, ниже баланс, ползунок
//! и индикатор. Под каналами - точная настройка выбранной дорожки.
use crate::app::{App, Meter};
use crate::theme::*;
use crate::timeline::{db_text, track_name};
use eframe::egui::{self, *};
use engine::model::*;

/// Положение ползунка: 0 дБ примерно на трёх четвертях, как на настоящем пульте.
fn to_pos(db: f32) -> f32 {
    ((db - MIN_DB) / (MAX_DB - MIN_DB)).clamp(0.0, 1.0).powf(1.5)
}
fn from_pos(p: f32) -> f32 {
    p.clamp(0.0, 1.0).powf(1.0 / 1.5) * (MAX_DB - MIN_DB) + MIN_DB
}
pub fn level_db(v: f32) -> f32 {
    20.0 * v.max(1e-6).log10()
}

/// Ячейки эффектов: короткое имя в канале и полное объяснение в подсказке.
type Cell = (&'static str, &'static str, fn(&mut Fx) -> &mut bool);
const CELLS: [Cell; 5] = [
    ("Шум", "Шумоподавление: убирает вентилятор, фон и стук клавиш", |f| &mut f.denoise),
    ("Паузы", "Тишина между фразами: глушит микрофон, пока никто не говорит", |f| &mut f.gate),
    ("Низкие", "Срез низких частот: гудение, удары по столу, ветер", |f| &mut f.lowcut),
    ("Гул 50 Гц", "Убирает ровное низкое жужжание от сети", |f| &mut f.hum),
    ("Уровень", "Выравнивает громкость: тихую речь громче, крики тише", |f| &mut f.level),
];
const CELL_H: f32 = 22.0;

impl App {
    /// Нужная ширина панели: каналы не сжимаются, пока их немного.
    pub fn mixer_width(&self) -> f32 {
        ((self.tl.tracks.len() as f32 + 1.0) * 104.0 + 36.0).clamp(348.0, 640.0)
    }
    pub fn mixer(&mut self, ui: &mut Ui) {
        let all = ui.available_rect_before_wrap();
        let r = Rect::from_min_max(all.min + vec2(3.0, 0.0), all.max - vec2(6.0, 3.0));
        panel(ui, r);
        heading(ui, pos2(r.left() + 16.0, r.top() + 20.0), "Микшер", "");
        if !self.player.has_sound() {
            ui.painter().text(pos2(r.right() - 16.0, r.top() + 20.0), Align2::RIGHT_CENTER, "нет звукового устройства", font(12.0), RED);
        }
        let view = Rect::from_min_max(pos2(r.left() + 10.0, r.top() + 40.0), pos2(r.right() - 10.0, r.bottom() - 8.0));
        // В невысоком окне прокручивается весь микшер целиком, иначе до настроек не добраться.
        self.mixer_scrolls = view.height() < 440.0;
        ui.scope_builder(UiBuilder::new().max_rect(view), |ui| {
            if self.mixer_scrolls {
                ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    let r = Rect::from_min_size(ui.cursor().min, vec2(view.width() - 6.0, 520.0));
                    ui.allocate_rect(r, Sense::hover());
                    self.mixer_in(ui, r);
                });
            } else {
                self.mixer_in(ui, view);
            }
        });
    }
    fn mixer_in(&mut self, ui: &mut Ui, all: Rect) {
        let n = self.tl.tracks.len();
        let tune = 104.0;
        let strips = Rect::from_min_max(all.min, pos2(all.right(), all.bottom() - tune - 10.0));
        let w = (strips.width() / (n as f32 + 1.0)).min(132.0);
        let x0 = strips.left() + (strips.width() - w * (n as f32 + 1.0)) / 2.0;
        for i in 0..=n {
            self.strip(ui, i, Rect::from_min_size(pos2(x0 + w * i as f32, strips.top()), vec2(w, strips.height())).shrink2(vec2(2.5, 0.0)));
        }
        let t = Rect::from_min_max(pos2(all.left() + 2.0, strips.bottom() + 10.0), all.max);
        self.tuning(ui, t);
    }

    fn strip(&mut self, ui: &mut Ui, i: usize, r: Rect) {
        let n = self.tl.tracks.len();
        let master = i == n;
        let id = ui.scope_id().with(("strip", i));
        let back = ui.interact(r, id, Sense::click());
        let active = !master && self.track == i;
        ui.painter().rect_filled(r, 8.0, if active { RAISED } else { WELL });
        let color = if master { mix(TEXT, PANEL, 0.25) } else { track(i) };
        let name = if master { "Общий".to_owned() } else { track_name(&self.tl.tracks[i], i) };
        // Имя канала на цветной табличке, как подписи дорожек на линейке.
        let tag = Rect::from_min_size(r.min + vec2(5.0, 5.0), vec2(r.width() - 10.0, 22.0));
        ui.painter().rect_filled(tag, 5.0, mix(if active { RAISED } else { WELL }, color, if master { 0.14 } else { 0.30 }));
        ui.painter().text(tag.center(), Align2::CENTER_CENTER, fit_text(ui, &name, bold(12.0), tag.width() - 10.0), bold(12.0), mix(color, Color32::WHITE, 0.72));
        if back.tip(&name).clicked() && !master {
            self.track = i;
        }

        let mut top = tag.bottom() + 6.0;
        if !master {
            for (k, (short, long, get)) in CELLS.iter().enumerate() {
                let c = Rect::from_min_size(pos2(r.left() + 5.0, top + CELL_H * k as f32), vec2(r.width() - 10.0, CELL_H - 2.0));
                let mut fx = self.tl.tracks[i].fx.clone();
                let on = *get(&mut fx);
                let resp = ui.interact(c, id.with(("fx", k)), Sense::click());
                let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
                let lit = ui.ctx().animate_bool_with_time(resp.id.with("on"), on, 0.15);
                let base = mix(if active { PANEL } else { c_dark() }, HOVER, h * 0.8);
                ui.painter().rect_filled(c, 4.0, mix(base, color, lit * 0.55));
                ui.painter().with_clip_rect(c.shrink2(vec2(3.0, 0.0))).text(c.center(), Align2::CENTER_CENTER, *short, font(12.0), mix(mix(FAINT, TEXT, h * 0.6), Color32::WHITE, lit));
                if resp.tip(*long).clicked() {
                    *get(&mut fx) = !on;
                    self.track = i;
                    self.edit(|l| l.tracks[i].fx = fx);
                }
            }
        }
        top += CELL_H * CELLS.len() as f32 + 6.0;

        if !master {
            self.balance(ui, i, id, Rect::from_center_size(pos2(r.center().x, top + 8.0), vec2(r.width() - 30.0, 14.0)), color);
        }
        top += 22.0;
        let bottom = r.bottom() - 62.0;
        let rail = Rect::from_min_max(pos2(r.center().x - 12.0, top + 8.0), pos2(r.center().x + 6.0, bottom - 10.0));
        self.fader(ui, i, id, rail, color);
        if let Some(m) = self.meters.get(i) {
            draw_meter(ui.painter(), Rect::from_min_max(pos2(r.right() - 24.0, rail.top()), pos2(r.right() - 10.0, rail.bottom())), m, 6.0);
        }

        // Точное значение можно ввести числом.
        let db = self.gain_of(i);
        let v = Rect::from_center_size(pos2(r.center().x, bottom + 11.0), vec2(r.width() - 14.0, 22.0));
        let mut val = db;
        let edit = ui
            .scope(|ui| {
                ui.spacing_mut().interact_size.y = 22.0;
                ui.spacing_mut().button_padding.y = 1.0;
                ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::from_white_alpha(12);
                ui.visuals_mut().widgets.inactive.corner_radius = 5.into();
                ui.put(
                    v,
                    DragValue::new(&mut val).speed(0.1).range(MIN_DB..=MAX_DB).custom_formatter(|v, _| db_text(v as f32)).custom_parser(|s| {
                        let s: String = s.replace(',', ".").replace('−', "-").chars().filter(|c| c.is_ascii_digit() || "+-.".contains(*c)).collect();
                        s.parse().ok()
                    }),
                )
            })
            .inner;
        if edit.changed() {
            self.set_gain(i, val);
        }
        if !master {
            let t = &self.tl.tracks[i];
            let (mute, solo) = (t.mute, t.solo);
            let (y, c) = (r.bottom() - 32.0, r.center().x);
            if letter(ui, Rect::from_min_size(pos2(c - 31.0, y), vec2(29.0, 24.0)), id.with("m"), "M", mute, YELLOW, "Заглушить дорожку").clicked() {
                self.edit(|l| l.tracks[i].mute = !mute);
            }
            if letter(ui, Rect::from_min_size(pos2(c + 2.0, y), vec2(29.0, 24.0)), id.with("s"), "S", solo, GREEN, "Слушать только эту дорожку").clicked() {
                self.edit(|l| l.tracks[i].solo = !solo);
            }
        }
    }

    fn balance(&mut self, ui: &mut Ui, i: usize, id: Id, b: Rect, color: Color32) {
        let resp = ui.interact(b.expand(3.0), id.with("pan"), Sense::click_and_drag());
        let old = self.tl.tracks[i].pan;
        let mut pan = old;
        if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
            pan = egui::remap_clamp(p.x, b.x_range(), -1.0..=1.0);
            pan = if pan.abs() < 0.08 { 0.0 } else { pan };
        }
        if resp.double_clicked() {
            pan = 0.0;
        }
        if pan != old {
            self.live(None, |l| l.tracks[i].pan = pan);
        }
        let p = ui.painter();
        let y = b.center().y;
        let x = egui::remap(pan, -1.0..=1.0, b.x_range());
        for (s, x, a) in [("Л", b.left() - 9.0, Align2::CENTER_CENTER), ("П", b.right() + 9.0, Align2::CENTER_CENTER)] {
            p.text(pos2(x, y), a, s, font(10.0), FAINT);
        }
        p.rect_filled(Rect::from_x_y_ranges(b.x_range(), y - 1.5..=y + 1.5), 1.5, HOVER);
        p.rect_filled(Rect::from_x_y_ranges(x.min(b.center().x)..=x.max(b.center().x), y - 1.5..=y + 1.5), 1.5, color);
        p.vline(b.center().x, y - 4.0..=y + 4.0, Stroke::new(1.0, FAINT));
        p.circle_filled(pos2(x, y), if resp.hovered() || resp.dragged() { 5.5 } else { 4.5 }, TEXT);
        let side = if pan == 0.0 { "по центру".into() } else { format!("{} {:.0}%", if pan < 0.0 { "влево" } else { "вправо" }, pan.abs() * 100.0) };
        resp.tip(format!("Баланс: {side}. Двойной щелчок - по центру"));
    }

    fn fader(&mut self, ui: &mut Ui, i: usize, id: Id, rail: Rect, color: Color32) {
        let db = self.gain_of(i);
        let resp = ui.interact(rail.expand2(vec2(8.0, 8.0)), id.with("fader"), Sense::click_and_drag());
        let (mut new, slot) = (db, rail.height());
        if resp.dragged() {
            // Shift - точная настройка.
            let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
            let start = ui.data_mut(|d| *d.get_temp_mut_or(id, to_pos(db)));
            let p = (start - resp.drag_delta().y / slot * fine).clamp(0.0, 1.0);
            ui.data_mut(|d| d.insert_temp(id, p));
            new = from_pos(p);
        } else {
            ui.data_mut(|d| d.remove_temp::<f32>(id));
        }
        // Когда колесо прокручивает сам микшер, громкость оно менять не должно.
        if resp.hovered() && !self.mixer_scrolls {
            let d: f32 = ui.input(|i| i.events.iter().map(|e| if let Event::MouseWheel { delta, .. } = e { delta.y } else { 0.0 }).sum());
            if d != 0.0 {
                new = (db + d.signum()).clamp(MIN_DB, MAX_DB);
            }
        }
        if resp.double_clicked() {
            new = 0.0;
        }
        new = (new * 10.0).round() / 10.0;
        if new != db {
            self.set_gain(i, new);
        }
        let p = ui.painter();
        let x = rail.center().x;
        let y = |db: f32| rail.bottom() - to_pos(db) * slot;
        // Шкала в децибелах слева от хода ползунка; в низком окне подписи прореживаем.
        let mut last = f32::INFINITY;
        for m in [-40.0f32, -24.0, -12.0, -6.0, 0.0, 6.0, 15.0] {
            p.hline(x - 13.0..=x - 8.0, y(m), Stroke::new(1.0, if m == 0.0 { TEXT } else { mix(PANEL, FAINT, 0.7) }));
            if last - y(m) >= 13.0 {
                last = y(m);
                p.text(pos2(x - 16.0, y(m)), Align2::RIGHT_CENTER, format!("{}", m.abs() as i32), font(10.0), if m == 0.0 { TEXT } else { FAINT });
            }
        }
        p.rect_filled(Rect::from_x_y_ranges(x - 2.0..=x + 2.0, rail.y_range()), 2.0, BG);
        p.rect_filled(Rect::from_x_y_ranges(x - 2.0..=x + 2.0, y(db)..=rail.bottom()), 2.0, color.gamma_multiply(0.8));
        let hot = resp.hovered() || resp.dragged();
        let knob = Rect::from_center_size(pos2(x, y(db)), vec2(18.0, 28.0));
        p.rect_filled(knob.translate(vec2(0.0, 2.0)), 5.0, Color32::from_black_alpha(90));
        p.rect_filled(knob, 5.0, if hot { Color32::WHITE } else { c_knob() });
        p.hline(knob.shrink(4.0).x_range(), knob.center().y, Stroke::new(2.0, BG));
        for d in [-6.0, 6.0] {
            p.hline(knob.shrink(5.0).x_range(), knob.center().y + d, Stroke::new(1.0, Color32::from_black_alpha(70)));
        }
        resp.tip("Громкость. Двойной щелчок - 0 дБ, с Shift - точнее, колесо - по 1 дБ");
    }

    fn gain_of(&self, i: usize) -> f32 {
        self.tl.tracks.get(i).map_or(self.tl.master, |t| t.gain)
    }
    fn set_gain(&mut self, i: usize, db: f32) {
        self.live(None, |l| match l.tracks.get_mut(i) {
            Some(t) => t.gain = db,
            None => l.master = db,
        });
    }

    /// Сила эффектов выбранной дорожки.
    fn tuning(&mut self, ui: &mut Ui, r: Rect) {
        let i = self.track;
        let t = &self.tl.tracks[i];
        let (mut fx, color) = (t.fx.clone(), track(i));
        let any = fx.denoise || fx.level;
        ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, LINE));
        heading(ui, pos2(r.left() + 4.0, r.top() + 18.0), &format!("Сила эффектов: {}", track_name(t, i)), "");
        let body = Rect::from_min_max(pos2(r.left() + 4.0, r.top() + 34.0), pos2(r.right() - 4.0, r.bottom()));
        if !any {
            let g = ui.painter().layout("Включи «Шум» или «Уровень» в канале, и здесь появится настройка силы. Всё слышно сразу при воспроизведении.".into(), font(12.5), FAINT, body.width());
            ui.painter().galley(body.min + vec2(0.0, 4.0), g, FAINT);
            return;
        }
        ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
            ui.spacing_mut().item_spacing = vec2(18.0, 0.0);
            let w = (body.width() - 18.0) / 2.0;
            ui.horizontal(|ui| {
                for (on, v, name) in [(fx.denoise, &mut fx.denoise_amount, "Шумоподавление"), (fx.level, &mut fx.level_amount, "Выравнивание")] {
                    if on {
                        ui.allocate_ui(vec2(w, 40.0), |ui| {
                            let s = format!("{:.0}%", *v * 100.0);
                            slider(ui, v, 0.0..=1.0, name, s, color);
                        });
                    }
                }
            });
        });
        if fx != self.tl.tracks[i].fx {
            self.live(None, |l| l.tracks[i].fx = fx);
        }
    }
}
fn c_dark() -> Color32 {
    mix(WELL, BG, 0.5)
}
fn c_knob() -> Color32 {
    mix(TEXT, PANEL, 0.14)
}

/// Два столбика уровня с удержанием пика. `w` - ширина одного.
pub fn draw_meter(p: &Painter, r: Rect, m: &Meter, w: f32) {
    let y = |db: f32| egui::remap_clamp(db, -60.0..=0.0, r.bottom()..=r.top());
    for c in 0..2 {
        let b = Rect::from_min_size(pos2(r.left() + c as f32 * (w + 2.0), r.top()), vec2(w, r.height()));
        p.rect_filled(b, 2.0, BG);
        let top = y(level_db(m.now[c]));
        for (lo, hi, col) in [(-60.0, -12.0, GREEN), (-12.0, -4.0, YELLOW), (-4.0, 0.0, RED)] {
            let (a, z) = (y(lo), y(hi).max(top));
            if z < a {
                p.rect_filled(Rect::from_x_y_ranges(b.x_range(), z..=a), 0.0, col);
            }
        }
        let h = level_db(m.hold[c]);
        if h > -59.0 {
            p.hline(b.x_range(), y(h), Stroke::new(1.5, if h > -4.0 { RED } else { TEXT }));
        }
    }
    if m.clip > 0.0 {
        p.rect_filled(Rect::from_min_size(r.min - vec2(0.0, 7.0), vec2(w * 2.0 + 2.0, 4.0)), 2.0, RED);
    }
}
