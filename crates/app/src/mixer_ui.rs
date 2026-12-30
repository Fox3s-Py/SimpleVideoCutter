//! Микшер: ползунок громкости и индикатор на каждую дорожку, ниже эффекты выбранной дорожки.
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
fn level_db(v: f32) -> f32 {
    20.0 * v.max(1e-6).log10()
}

impl App {
    pub fn mixer(&mut self, ui: &mut Ui) {
        let view = ui.available_rect_before_wrap();
        // В невысоком окне прокручивается весь микшер целиком, иначе до эффектов не добраться.
        self.mixer_scrolls = view.height() < 470.0;
        if self.mixer_scrolls {
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let r = Rect::from_min_size(ui.cursor().min, vec2(view.width() - 8.0, 690.0));
                ui.allocate_rect(r, Sense::hover());
                self.mixer_in(ui, r);
            });
        } else {
            self.mixer_in(ui, view);
        }
    }
    fn mixer_in(&mut self, ui: &mut Ui, all: Rect) {
        let n = self.tl.tracks.len();
        let strips_h = (all.height() * 0.5).clamp(230.0, 340.0);
        let title = Rect::from_min_size(all.min + vec2(16.0, 8.0), vec2(all.width() - 32.0, 24.0));
        ui.painter().text(title.left_center(), Align2::LEFT_CENTER, "Микшер", bold(14.0), TEXT);
        if !self.player.has_sound() {
            ui.painter().text(title.right_center(), Align2::RIGHT_CENTER, "нет звукового устройства", font(12.0), RED);
        }
        let strips = Rect::from_min_max(pos2(all.left() + 12.0, title.bottom() + 6.0), pos2(all.right() - 12.0, title.bottom() + strips_h));
        let w = (strips.width() / (n as f32 + 1.0)).min(120.0);
        let x0 = strips.left() + (strips.width() - w * (n as f32 + 1.0)) / 2.0;
        for i in 0..=n {
            let r = Rect::from_min_size(pos2(x0 + w * i as f32, strips.top()), vec2(w, strips.height())).shrink2(vec2(3.0, 0.0));
            self.strip(ui, i, r);
        }
        ui.painter().hline(all.x_range(), strips.bottom() + 10.0, Stroke::new(1.0, LINE));
        let fx = Rect::from_min_max(pos2(all.left() + 16.0, strips.bottom() + 18.0), pos2(all.right() - 10.0, all.bottom() - 6.0));
        ui.scope_builder(UiBuilder::new().max_rect(fx), |ui| {
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                ui.set_max_width(fx.width() - 12.0);
                self.effects(ui);
            });
        });
    }

    fn strip(&mut self, ui: &mut Ui, i: usize, r: Rect) {
        let n = self.tl.tracks.len();
        let master = i == n;
        let id = ui.scope_id().with(("strip", i));
        let back = ui.interact(r, id, Sense::click());
        let active = !master && self.track == i;
        ui.painter().rect_filled(r, 8.0, if active { RAISED } else { mix(PANEL, BG, 0.45) });
        let color = if master { TEXT } else { track(i) };
        let name = if master { "Общий".to_owned() } else { track_name(&self.tl.tracks[i], i) };
        ui.painter().with_clip_rect(r.shrink2(vec2(4.0, 0.0))).text(pos2(r.center().x, r.top() + 14.0), Align2::CENTER_CENTER, &name, font(12.5), if active { TEXT } else { MUTED });
        ui.painter().rect_filled(Rect::from_center_size(pos2(r.center().x, r.top() + 26.0), vec2(r.width() - 20.0, 2.5)), 1.0, color);
        if back.on_hover_text(&name).clicked() && !master {
            self.track = i;
        }

        // Баланс.
        let mut top = r.top() + 36.0;
        if !master {
            let b = Rect::from_center_size(pos2(r.center().x, top + 7.0), vec2(r.width() - 24.0, 14.0));
            let resp = ui.interact(b.expand(2.0), id.with("pan"), Sense::click_and_drag());
            let mut pan = self.tl.tracks[i].pan;
            if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged()) {
                pan = egui::remap_clamp(p.x, b.x_range(), -1.0..=1.0);
                pan = if pan.abs() < 0.08 { 0.0 } else { pan };
            }
            if resp.double_clicked() {
                pan = 0.0;
            }
            if pan != self.tl.tracks[i].pan {
                self.live(None, |l| l.tracks[i].pan = pan);
            }
            let p = ui.painter();
            let y = b.center().y;
            p.rect_filled(Rect::from_x_y_ranges(b.x_range(), y - 1.5..=y + 1.5), 1.5, HOVER);
            p.vline(b.center().x, y - 4.0..=y + 4.0, Stroke::new(1.0, FAINT));
            let x = egui::remap(pan, -1.0..=1.0, b.x_range());
            p.rect_filled(Rect::from_x_y_ranges(x.min(b.center().x)..=x.max(b.center().x), y - 1.5..=y + 1.5), 1.5, color);
            p.circle_filled(pos2(x, y), 4.5, Color32::WHITE);
            let side = if pan == 0.0 { "по центру".into() } else { format!("{} {:.0}%", if pan < 0.0 { "влево" } else { "вправо" }, pan.abs() * 100.0) };
            resp.on_hover_text(format!("Баланс: {side}. Двойной щелчок - по центру"));
            top += 20.0;
        } else {
            top += 20.0;
        }

        // Ползунок и индикатор.
        let bottom = r.bottom() - 64.0;
        let rail = Rect::from_min_max(pos2(r.center().x - 26.0, top + 8.0), pos2(r.center().x + 2.0, bottom - 8.0));
        let db = if master { self.tl.master } else { self.tl.tracks[i].gain };
        let resp = ui.interact(rail.expand2(vec2(4.0, 8.0)), id.with("fader"), Sense::click_and_drag());
        let mut new = db;
        let slot = rail.height();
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
        let x = rail.center().x - 4.0;
        p.rect_filled(Rect::from_x_y_ranges(x - 2.0..=x + 2.0, rail.y_range()), 2.0, BG);
        let y = |db: f32| rail.bottom() - to_pos(db) * slot;
        p.rect_filled(Rect::from_x_y_ranges(x - 2.0..=x + 2.0, y(db)..=rail.bottom()), 2.0, color.gamma_multiply(0.75));
        for m in [12.0, 6.0, 0.0, -6.0, -12.0, -24.0, -40.0] {
            p.hline(x - 9.0..=x - 5.0, y(m), Stroke::new(1.0, if m == 0.0 { TEXT } else { FAINT }));
        }
        let knob = Rect::from_center_size(pos2(x, y(db)), vec2(24.0, 13.0));
        p.rect_filled(knob, 3.5, if resp.hovered() || resp.dragged() { Color32::WHITE } else { mix(TEXT, PANEL, 0.12) });
        p.hline(knob.shrink(4.0).x_range(), knob.center().y, Stroke::new(1.5, BG));
        resp.on_hover_text("Громкость. Двойной щелчок - 0 дБ, с Shift - точнее, колесо - по 1 дБ");

        let m = Rect::from_min_max(pos2(r.center().x + 9.0, rail.top()), pos2(r.center().x + 25.0, rail.bottom()));
        if let Some(meter) = self.meters.get(i) {
            draw_meter(ui.painter(), m, meter);
        }

        // Точное значение можно ввести числом.
        let v = Rect::from_center_size(pos2(r.center().x, bottom + 14.0), vec2(r.width() - 10.0, 22.0));
        let mut val = db;
        ui.spacing_mut().interact_size.y = 22.0;
        ui.spacing_mut().button_padding.y = 1.0;
        let edit = ui.put(
            v,
            DragValue::new(&mut val).speed(0.1).range(MIN_DB..=MAX_DB).custom_formatter(|v, _| db_text(v as f32)).custom_parser(|s| {
                let s: String = s.replace(',', ".").replace('−', "-").chars().filter(|c| c.is_ascii_digit() || "+-.".contains(*c)).collect();
                s.parse().ok()
            }),
        );
        if edit.changed() {
            self.set_gain(i, val);
        }
        if !master {
            let t = &self.tl.tracks[i];
            let (mute, solo) = (t.mute, t.solo);
            let y = r.bottom() - 30.0;
            let c = r.center().x;
            if letter(ui, Rect::from_min_size(pos2(c - 29.0, y), vec2(27.0, 22.0)), id.with("m"), "M", mute, YELLOW, "Заглушить дорожку").clicked() {
                self.edit(|l| l.tracks[i].mute = !mute);
            }
            if letter(ui, Rect::from_min_size(pos2(c + 2.0, y), vec2(27.0, 22.0)), id.with("s"), "S", solo, GREEN, "Слушать только эту дорожку").clicked() {
                self.edit(|l| l.tracks[i].solo = !solo);
            }
        }
    }
    fn set_gain(&mut self, i: usize, db: f32) {
        self.live(None, |l| {
            if i == l.tracks.len() {
                l.master = db;
            } else {
                l.tracks[i].gain = db;
            }
        });
    }

    fn effects(&mut self, ui: &mut Ui) {
        let i = self.track;
        let t = &self.tl.tracks[i];
        let (mut fx, color, name) = (t.fx.clone(), track(i), track_name(t, i));
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 5.0, color);
            ui.label(RichText::new(format!("Очистка звука: {name}")).font(bold(14.0)));
        });
        toggle(ui, &mut fx.denoise, "Шумоподавление", "Убирает вентилятор, фон и стук клавиш", color);
        if fx.denoise {
            let v = format!("{:.0}%", fx.denoise_amount * 100.0);
            slider(ui, &mut fx.denoise_amount, 0.0..=1.0, "Сила", v, color);
        }
        toggle(ui, &mut fx.gate, "Тишина между фразами", "Глушит микрофон, пока никто не говорит", color);
        toggle(ui, &mut fx.lowcut, "Срез низких частот", "Гудение, удары по столу, ветер", color);
        toggle(ui, &mut fx.hum, "Убрать гул сети 50 Гц", "Ровное низкое жужжание", color);
        toggle(ui, &mut fx.level, "Выровнять громкость", "Тихую речь громче, крики тише", color);
        if fx.level {
            let v = format!("{:.0}%", fx.level_amount * 100.0);
            slider(ui, &mut fx.level_amount, 0.0..=1.0, "Сила", v, color);
        }
        if fx != self.tl.tracks[i].fx {
            self.live(None, |l| l.tracks[i].fx = fx);
        }
        ui.add_space(2.0);
        ui.label(RichText::new("Всё слышно сразу при воспроизведении. Настройки действуют на дорожку целиком, выбрать другую можно в микшере.").size(12.0).color(FAINT));
    }
}

fn draw_meter(p: &Painter, r: Rect, m: &Meter) {
    let y = |db: f32| egui::remap_clamp(db, -60.0..=0.0, r.bottom()..=r.top());
    for c in 0..2 {
        let b = Rect::from_min_size(pos2(r.left() + c as f32 * 8.5, r.top()), vec2(7.0, r.height()));
        p.rect_filled(b, 2.0, BG);
        let top = y(level_db(m.now[c]));
        for (lo, hi, col) in [(-60.0, -12.0, GREEN), (-12.0, -3.0, YELLOW), (-3.0, 0.0, RED)] {
            let (a, z) = (y(lo), y(hi).max(top));
            if z < a {
                p.rect_filled(Rect::from_x_y_ranges(b.x_range(), z..=a), 0.0, col);
            }
        }
        let h = level_db(m.hold[c]);
        if h > -59.0 {
            p.hline(b.x_range(), y(h), Stroke::new(1.5, if h > -3.0 { RED } else { TEXT }));
        }
    }
    if m.clip > 0.0 {
        p.rect_filled(Rect::from_min_size(r.min - vec2(0.0, 6.0), vec2(15.5, 4.0)), 1.0, RED);
    }
}
