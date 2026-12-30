//! Линейка: рисование и работа мышью.
use crate::app::App;
use crate::theme::*;
use eframe::egui::{self, *};
use engine::model::*;
use engine::thumbs;
use engine::time::*;
use engine::wave::Wave;
use std::sync::Arc;

/// Ширина названий дорожек, полосы инструментов и индикаторов.
const HEAD: f32 = 186.0;
const TOOLS: f32 = 44.0;
const LEVELS: f32 = 66.0;
const RULER: f32 = 34.0;
const VIDEO_H: f32 = 70.0;
const NAME: f32 = 17.0;
const GAP: f32 = 2.0;
const MAP: f32 = 16.0;
/// Размах линии громкости на клипе: от -24 до +24 дБ.
const SWING: f32 = 24.0;

enum Drag {
    Scrub,
    Move { ids: Ids, from: Arc<Timeline>, grab: T, lane: Lane, moved: bool },
    Trim { ids: Ids, from: Arc<Timeline>, edge: Edge, grab: T },
    Band(Pos2, Ids),
    Pan,
    Map(f64),
    /// Ручка на конце полосы масштаба; второе число - время неподвижного края.
    MapEnd(bool, f64),
    Gain { id: u32, from: f32, y: f32 },
}

pub struct View {
    /// Точек экрана в секунде.
    pub zoom: f64,
    /// Время у левого края, в секундах.
    pub scroll: f64,
    pub fit: bool,
    /// Сейчас показана вся линейка: при добавлении файлов сохраняем это.
    pub fitted: bool,
    pub follow: bool,
    pub snap: bool,
    pub razor: bool,
    width: f64,
    vscroll: f32,
    drag: Option<Drag>,
    snap_line: Option<T>,
    /// Клип, у которого подсвечена линия громкости.
    hot_gain: Option<u32>,
    menu: Option<(Lane, Option<u32>, T)>,
    pub rename: Option<(usize, String)>,
}
impl Default for View {
    fn default() -> Self {
        View { zoom: 50.0, scroll: 0.0, fit: true, fitted: true, follow: false, snap: true, razor: false, width: 1000.0, vscroll: 0.0, drag: None, snap_line: None, hot_gain: None, menu: None, rename: None }
    }
}
impl View {
    pub fn zoom_by(&mut self, k: f64, at: Option<f64>) {
        let at = at.unwrap_or(self.scroll + self.width / self.zoom / 2.0);
        let z = (self.zoom * k).clamp(0.002, 6000.0);
        self.scroll = (at - (at - self.scroll) * self.zoom / z).max(0.0);
        self.zoom = z;
        self.fitted = false;
    }
    fn x(&self, body: Rect, t: T) -> f32 {
        // Далёкие значения обрезаем: на суточной записи координаты иначе теряют точность.
        body.left() + ((to_secs(t) - self.scroll) * self.zoom).clamp(-20_000.0, 40_000.0) as f32
    }
    fn t(&self, body: Rect, x: f32) -> T {
        secs((self.scroll + (x - body.left()) as f64 / self.zoom).max(0.0))
    }
}

struct Layout {
    lanes: Vec<(Lane, Rect)>,
}
impl Layout {
    fn at(&self, y: f32) -> Option<Lane> {
        self.lanes.iter().find(|(_, r)| r.y_range().contains(y)).map(|l| l.0)
    }
}

impl App {
    pub fn timeline(&mut self, ui: &mut Ui) {
        let all = ui.available_rect_before_wrap();
        // Панель занимает заданную высоту, даже когда рисуем мимо раскладки.
        ui.expand_to_include_rect(all);
        let r = Rect::from_min_max(all.min + vec2(6.0, 3.0), all.max - vec2(6.0, 6.0));
        let tools = Rect::from_min_size(r.min, vec2(TOOLS, r.height()));
        let levels = Rect::from_min_max(pos2(r.right() - LEVELS, r.top()), r.max);
        let mid = Rect::from_min_max(pos2(tools.right() + 6.0, r.top()), pos2(levels.left() - 6.0, r.bottom()));
        panel(ui, tools);
        panel(ui, mid);
        panel(ui, levels);
        self.toolbox(ui, tools);
        self.levels(ui, levels);

        let bar = Rect::from_min_max(mid.min + vec2(16.0, 3.0), pos2(mid.right() - 10.0, mid.top() + 41.0));
        ui.scope_builder(UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(Align::Center)), |ui| self.tools(ui));
        let area = Rect::from_min_max(pos2(mid.left() + 6.0, mid.top() + 44.0), mid.max - vec2(8.0, 8.0));
        let body = Rect::from_min_max(pos2(area.left() + HEAD, area.top()), pos2(area.right() - 8.0, area.bottom() - MAP - 6.0));
        if self.tl.is_empty() {
            ui.painter().rect_filled(Rect::from_min_max(area.min + vec2(4.0, 0.0), area.max), 8.0, WELL);
            ui.painter().text(area.center(), Align2::CENTER_CENTER, "Здесь появятся видео и звуковые дорожки", font(14.0), FAINT);
            return;
        }

        self.view.width = body.width() as f64;
        let total = to_secs(self.tl.dur());
        if self.view.fit {
            self.view.fit = false;
            self.view.fitted = true;
            self.view.scroll = 0.0;
            self.view.zoom = (self.view.width / (total * 1.02).max(0.05)).clamp(0.002, 6000.0);
        }
        self.scroll_input(ui, body);
        self.follow();

        // Высота звуковых дорожек подстраивается, но не меньше удобной для мыши.
        let n = self.tl.tracks.len() as f32;
        let lanes_area = Rect::from_min_max(pos2(area.left(), body.top() + RULER), body.max);
        // Снизу остаётся место под кнопку новой дорожки.
        let rest = VIDEO_H + GAP * (n + 2.0) + 32.0;
        let free = lanes_area.height() - rest;
        let ah = (free / n).clamp(50.0, 120.0);
        let need = rest + ah * n;
        self.view.vscroll = self.view.vscroll.clamp(0.0, (need - lanes_area.height()).max(0.0));
        let mut y = lanes_area.top() + GAP - self.view.vscroll;
        let mut lay = Layout { lanes: vec![] };
        for l in self.tl.lanes() {
            let h = if l == Lane::V { VIDEO_H } else { ah };
            lay.lanes.push((l, Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), h))));
            y += h + GAP;
        }

        self.mouse(ui, body, &lay);
        let p = ui.painter().with_clip_rect(body);
        p.rect_filled(body, 0.0, PANEL);
        let lp = ui.painter().with_clip_rect(Rect::from_min_max(pos2(body.left(), lanes_area.top()), body.max));
        for (l, r) in &lay.lanes {
            lp.rect_filled(*r, 0.0, WELL);
            self.draw_lane(ui, &lp, *l, *r, body);
        }
        self.draw_marks(&p, body);
        self.heads(ui, &lay, lanes_area);
        self.timecode_field(ui, Rect::from_min_size(area.min + vec2(10.0, 0.0), vec2(HEAD - 40.0, RULER - 2.0)), 1, 18.0);
        // Дорожки не поместились: показываем, что ниже есть ещё.
        if need > lanes_area.height() + 1.0 {
            let k = lanes_area.height() / need;
            let top = lanes_area.top() + self.view.vscroll * k;
            ui.painter().rect_filled(Rect::from_min_size(pos2(body.right() + 2.0, top), vec2(4.0, lanes_area.height() * k)), 2.0, FAINT);
        }
        self.minimap(ui, Rect::from_min_max(pos2(body.left(), area.bottom() - MAP + 1.0), pos2(body.right(), area.bottom() - 1.0)));
        self.want_thumbs(&lay, body);
    }

    /// Инструменты столбиком, как в Premiere.
    fn toolbox(&mut self, ui: &mut Ui, r: Rect) {
        ui.scope_builder(UiBuilder::new().max_rect(r.shrink2(vec2(6.0, 9.0))).layout(egui::Layout::top_down(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            if icon_button(ui, icon::POINTER, 15.0, !self.view.razor, true, "Выделение (V)").clicked() {
                self.view.razor = false;
            }
            if icon_button(ui, icon::CUT, 15.0, self.view.razor, true, "Лезвие (C): щёлкни по клипу, чтобы разрезать").clicked() {
                self.view.razor = true;
            }
            let (l, _) = ui.allocate_exact_size(vec2(18.0, 7.0), Sense::hover());
            ui.painter().hline(l.x_range(), l.center().y, Stroke::new(1.0, LINE));
            if magnet(ui, self.view.snap).tip("Прилипание (S): клипы и края притягиваются к склейкам, меткам и указателю").clicked() {
                self.view.snap = !self.view.snap;
            }
            if icon_button(ui, icon::FLAG, 15.0, false, !self.tl.is_empty(), "Поставить или убрать метку (M)").clicked() {
                self.marker();
            }
            if icon_button(ui, icon::FIT, 15.0, false, !self.tl.is_empty(), "Показать весь ролик (\\)").clicked() {
                self.view.fit = true;
            }
        });
    }

    /// Общий уровень звука справа от линейки: виден всегда, даже когда микшер прокручен.
    fn levels(&mut self, ui: &mut Ui, r: Rect) {
        let p = ui.painter();
        let m = Rect::from_min_max(pos2(r.left() + 12.0, r.top() + 20.0), pos2(r.left() + 36.0, r.bottom() - 14.0));
        let none = crate::app::Meter::default();
        crate::mixer_ui::draw_meter(p, m, self.meters.last().unwrap_or(&none), 11.0);
        let step = if m.height() > 260.0 { 6 } else { 12 };
        for db in (0..=60).step_by(step) {
            let y = m.top() + m.height() * db as f32 / 60.0;
            p.hline(m.right() + 3.0..=m.right() + 6.0, y, Stroke::new(1.0, mix(PANEL, FAINT, 0.7)));
            p.text(pos2(m.right() + 9.0, y), Align2::LEFT_CENTER, format!("{db}"), font(10.5), FAINT);
        }
    }

    fn tools(&mut self, ui: &mut Ui) {
        let some = !self.tl.is_empty();
        let width = ui.available_width();
        ui.spacing_mut().item_spacing.x = 6.0;
        let end = heading(ui, pos2(ui.max_rect().left(), ui.max_rect().center().y), "Таймлайн", "");
        ui.add_space(end - ui.max_rect().left() + 14.0);
        if !some {
            return;
        }
        if text_button(ui, "", "Разрезать", false, true).tip("Разрезать под указателем все дорожки, а если что-то выделено, то только выделенное (Ctrl+K)").clicked() {
            self.split_here();
        }
        if text_button(ui, "", "Удалить", false, !self.sel.is_empty()).tip("Удалить выделенное и сомкнуть края (Shift+Delete). Просто Delete оставит пустоту").clicked() {
            self.delete(true);
        }
        if let Some((a, b)) = self.tl.range() {
            ui.add_space(12.0);
            ui.label(RichText::new(format!("Отрезок {} с", crate::app::trim_num(to_secs(b - a)))).color(MUTED));
            if text_button(ui, "", "Оставить только его", false, true).tip("Удалить всё, что снаружи отрезка").clicked() {
                self.keep_range();
            }
            if text_button(ui, "", "Вырезать", false, true).tip("Удалить отрезок со всех дорожек и сомкнуть края").clicked() {
                self.cut_range(true);
            }
            if icon_button(ui, icon::CLOSE, 11.0, false, true, "Снять отрезок (X)").clicked() {
                self.clear_marks();
            }
        } else if width > 760.0 {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new("I и O отмечают нужный отрезок, колесо меняет масштаб").size(12.5).color(FAINT));
            });
        }
    }

    fn scroll_input(&mut self, ui: &Ui, body: Rect) {
        let head = Rect::from_min_max(pos2(body.left() - HEAD, body.top()), body.max);
        let Some(p) = ui.input(|i| i.pointer.hover_pos()).filter(|p| head.contains(*p)) else { return };
        if ui.ctx().layer_id_at(p).is_some_and(|l| l.order != Order::Background) {
            return;
        }
        let (d, m) = ui.input(|i| (i.smooth_scroll_delta(), i.modifiers));
        let zoom_gesture = ui.input(|i| i.zoom_delta());
        if d == Vec2::ZERO && zoom_gesture == 1.0 {
            return;
        }
        let at = self.view.scroll + ((p.x - body.left()).max(0.0)) as f64 / self.view.zoom;
        if zoom_gesture != 1.0 {
            self.view.zoom_by(zoom_gesture as f64, Some(at));
        } else if m.alt || p.x < body.left() {
            self.view.vscroll -= d.y;
        } else if m.shift || d.x != 0.0 {
            // С Shift Windows сама превращает вертикальную прокрутку в горизонтальную.
            let v = if d.x != 0.0 { d.x } else { d.y };
            self.view.scroll = (self.view.scroll - v as f64 * 1.5 / self.view.zoom).max(0.0);
            self.view.fitted = false;
        } else {
            self.view.zoom_by((d.y as f64 * 0.006).exp(), Some(at));
        }
        let max = (to_secs(self.tl.dur()) * 1.02).max(1.0);
        self.view.scroll = self.view.scroll.min((max - self.view.width / self.view.zoom * 0.2).max(0.0));
    }

    /// Держит указатель на экране при воспроизведении и шагах.
    fn follow(&mut self) {
        let playing = self.player.speed() != 0;
        if !self.view.follow || self.view.drag.is_some() {
            return;
        }
        let (t, w) = (to_secs(self.player.time()), self.view.width / self.view.zoom);
        let (a, b) = (self.view.scroll, self.view.scroll + w);
        if t < a || t > b {
            self.view.scroll = (t - w * if playing { 0.05 } else { 0.5 }).max(0.0);
        }
        self.view.follow = playing;
    }

    fn snap_to(&self, body: Rect, points: &[T], skip: &Ids, playhead: bool) -> Option<(T, T)> {
        if !self.view.snap {
            return None;
        }
        let reach = secs(8.0 / self.view.zoom);
        let _ = body;
        let mut near = self.tl.markers.clone();
        near.extend(self.tl.clips().filter(|(_, c)| !skip.contains(&c.id)).flat_map(|(_, c)| [c.start, c.end()]));
        near.extend([0]);
        near.extend(self.tl.mark_in);
        near.extend(self.tl.mark_out);
        if playhead {
            near.push(self.player.time());
        }
        points.iter().flat_map(|p| near.iter().map(move |n| (n - p, *n))).filter(|(d, _)| d.abs() <= reach).min_by_key(|(d, _)| d.abs())
    }

    fn mouse(&mut self, ui: &mut Ui, body: Rect, lay: &Layout) {
        let resp = ui.interact(body, ui.scope_id().with("body"), Sense::click_and_drag());
        let fps = self.tl.fps;
        self.view.snap_line = None;
        self.view.hot_gain = None;
        let (pos, down, mods) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.press_origin(), i.modifiers));
        let Some(pos) = pos else { return };
        let ruler = |p: Pos2| p.y < body.top() + RULER;
        let hit = |a: &App, p: Pos2| lay.at(p.y).and_then(|l| a.tl.at(l, a.view.t(body, p.x)).map(|c| (l, c.clone())));
        // Край клипа под мышью. У узких клипов края не выделяем, иначе их не подвинуть.
        let edge = |a: &App, p: Pos2| -> Option<(Clip, Edge)> {
            let l = lay.at(p.y)?;
            for x in [p.x, p.x - 5.0, p.x + 5.0] {
                if let Some(c) = a.tl.at(l, a.view.t(body, x)) {
                    let (s, e) = (a.view.x(body, c.start), a.view.x(body, c.end()));
                    let r = 6f32.min((e - s) / 4.0);
                    if (p.x - s).abs() <= r {
                        return Some((c.clone(), Edge::Start));
                    }
                    if (p.x - e).abs() <= r {
                        return Some((c.clone(), Edge::End));
                    }
                }
            }
            None
        };
        // Линия громкости на звуковом клипе.
        let level = |a: &App, p: Pos2| -> Option<Clip> {
            let l = lay.at(p.y).filter(|l| *l != Lane::V)?;
            let r = lay.lanes.iter().find(|x| x.0 == l)?.1;
            let c = a.tl.at(l, a.view.t(body, p.x))?;
            let wide = a.view.x(body, c.end()) - a.view.x(body, c.start) > 44.0;
            (wide && (p.y - gain_y(wave_rect(r), c.gain)).abs() <= 4.0).then(|| c.clone())
        };
        let group = |a: &App, id: u32| if mods.alt { Ids::from([id]) } else { a.tl.linked(&Ids::from([id])) };

        if resp.hovered() && self.view.drag.is_none() && !ruler(pos) {
            if self.view.razor {
                if let Some((_, c)) = hit(self, pos) {
                    let t = fps.snap(self.view.t(body, pos.x));
                    if c.start < t && t < c.end() {
                        self.view.snap_line = Some(t);
                    }
                }
                ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            } else if edge(self, pos).is_some() {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            } else if let Some(c) = level(self, pos) {
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                self.view.hot_gain = Some(c.id);
            }
        }

        if resp.drag_started() {
            let o = down.unwrap_or(pos);
            let t = self.view.t(body, o.x);
            self.view.drag = if ui.input(|i| i.pointer.middle_down()) {
                Some(Drag::Pan)
            } else if ui.input(|i| !i.pointer.primary_down()) {
                None
            } else if ruler(o) {
                self.player.pause();
                Some(Drag::Scrub)
            } else if self.view.razor {
                None
            } else if let Some((c, e)) = edge(self, o) {
                let ids = group(self, c.id);
                self.sel = ids.clone();
                Some(Drag::Trim { ids, from: self.tl.clone(), edge: e, grab: t })
            } else if let Some(c) = level(self, o) {
                self.sel = group(self, c.id);
                Some(Drag::Gain { id: c.id, from: c.gain, y: o.y })
            } else if let Some((l, c)) = hit(self, o) {
                if !self.sel.contains(&c.id) {
                    self.sel = group(self, c.id);
                }
                Some(Drag::Move { ids: self.sel.clone(), from: self.tl.clone(), grab: t, lane: l, moved: false })
            } else {
                Some(Drag::Band(o, if mods.shift || mods.command { self.sel.clone() } else { Ids::new() }))
            };
        }
        // Перемотка должна отзываться на само нажатие, не дожидаясь движения.
        if resp.is_pointer_button_down_on() && self.view.drag.is_none() && ui.input(|i| i.pointer.primary_pressed()) && ruler(pos) {
            self.player.pause();
            self.view.drag = Some(Drag::Scrub);
        }

        let mut drag = self.view.drag.take();
        match &mut drag {
            Some(Drag::Scrub) => {
                let mut t = self.view.t(body, pos.x);
                if mods.shift {
                    if let Some((_, n)) = self.snap_to(body, &[t], &Ids::new(), false) {
                        t = n;
                    }
                }
                self.seek(t);
            }
            Some(Drag::Move { ids, from, grab, lane, moved }) => {
                let raw = self.view.t(body, pos.x) - *grab;
                if *moved || (raw as f64 / SEC as f64 * self.view.zoom).abs() > 4.0 || lay.at(pos.y).is_some_and(|l| l != *lane) {
                    *moved = true;
                    let f = from.clone();
                    let mut dt = fps.snap(raw);
                    let pts: Vec<T> = f.clips().filter(|(_, c)| ids.contains(&c.id)).flat_map(|(_, c)| [c.start + raw, c.end() + raw]).collect();
                    // Липнем к тому, что было до начала движения, а не к уже сдвинутому.
                    let now = std::mem::replace(&mut self.tl, f.clone());
                    if let Some((d, n)) = self.snap_to(body, &pts, ids, true) {
                        dt = raw + d;
                        self.view.snap_line = Some(n);
                    }
                    self.tl = now;
                    let dl = match (*lane, lay.at(pos.y)) {
                        (Lane::A(a), Some(Lane::A(b))) => b as i32 - a as i32,
                        _ => 0,
                    };
                    let ids = ids.clone();
                    self.live(Some(&f), |l| l.shift(&ids, dt, dl));
                }
            }
            Some(Drag::Trim { ids, from, edge, grab }) => {
                let raw = self.view.t(body, pos.x) - *grab;
                let f = from.clone();
                let first = f.clips().find(|(_, c)| ids.contains(&c.id)).map(|(_, c)| if *edge == Edge::Start { c.start } else { c.end() });
                let mut dt = fps.snap(raw);
                if let Some(e) = first {
                    if let Some((d, n)) = self.snap_to(body, &[e + raw], ids, true) {
                        dt = raw + d;
                        self.view.snap_line = Some(n);
                    }
                }
                let (ids, e, pool) = (ids.clone(), *edge, self.pool.clone());
                let mut done = 0;
                self.live(Some(&f), |l| done = l.trim(&ids, e, dt, &|m| pool.get(&m).map_or(0, |m| m.dur)));
                // Показываем кадр, на котором окажется край: так видно, где режем.
                if let Some(x) = first {
                    self.player.seek(if e == Edge::Start { x + done } else { (x + done - fps.frame()).max(0) });
                }
                ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            }
            Some(Drag::Band(o, base)) => {
                let r = Rect::from_two_pos(*o, pos);
                let (a, b) = (self.view.t(body, r.left()), self.view.t(body, r.right()));
                let hit: Ids = self.tl.clips().filter(|(l, c)| c.start < b && c.end() > a && lay.lanes.iter().any(|(k, lr)| k == l && lr.y_range().intersects(r.y_range()))).map(|(_, c)| c.id).collect();
                let hit = if mods.alt { hit } else { self.tl.linked(&hit) };
                self.sel = base.union(&hit).copied().collect();
            }
            Some(Drag::Pan) => {
                self.view.scroll = (self.view.scroll - ui.input(|i| i.pointer.delta().x) as f64 / self.view.zoom).max(0.0);
                self.view.fitted = false;
            }
            Some(Drag::Gain { id, from, y }) => {
                let h = lay.lanes.iter().find(|l| l.0 != Lane::V).map_or(50.0, |l| wave_rect(l.1).height());
                let g = (*from - (pos.y - *y) / h * SWING * 2.0).clamp(-SWING, SWING);
                let g = if g.abs() < 0.8 { 0.0 } else { (g * 2.0).round() / 2.0 };
                let id = *id;
                self.live(None, |l| {
                    if let Some(c) = l.clip_mut(id) {
                        c.gain = g;
                    }
                });
                self.view.hot_gain = Some(id);
                ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
            }
            Some(Drag::Map(_) | Drag::MapEnd(..)) | None => {}
        }
        // У краёв линейка едет сама.
        if matches!(drag, Some(Drag::Scrub | Drag::Move { .. } | Drag::Trim { .. })) {
            let over = if pos.x > body.right() - 16.0 { pos.x - body.right() + 16.0 } else if pos.x < body.left() + 4.0 { pos.x - body.left() - 4.0 } else { 0.0 };
            if over != 0.0 {
                let max = to_secs(self.tl.dur());
                self.view.scroll = (self.view.scroll + (over.clamp(-60.0, 60.0) * 0.25) as f64 / self.view.zoom).clamp(0.0, max);
                self.view.fitted = false;
                ui.ctx().request_repaint();
            }
        }
        if !ui.input(|i| i.pointer.any_down()) && !matches!(drag, Some(Drag::Map(_) | Drag::MapEnd(..))) {
            drag = None;
        }
        self.view.drag = drag;

        if resp.clicked() && !ruler(pos) {
            let t = self.view.t(body, pos.x);
            if self.view.razor {
                if let Some((_, c)) = hit(self, pos) {
                    let ids = group(self, c.id);
                    self.edit(|l| {
                        l.split(fps.snap(t), Some(&ids));
                    });
                }
            } else if let Some((_, c)) = hit(self, pos) {
                let g = group(self, c.id);
                if mods.command || mods.shift {
                    if self.sel.contains(&c.id) { self.sel.retain(|i| !g.contains(i)) } else { self.sel.extend(g) }
                } else {
                    self.sel = g;
                }
                if let Some(Lane::A(i)) = lay.at(pos.y) {
                    self.track = i;
                }
            } else {
                self.sel.clear();
                self.player.pause();
                self.seek(t);
            }
        }
        if resp.secondary_clicked() {
            let t = self.view.t(body, pos.x);
            let c = hit(self, pos).map(|(_, c)| c.id);
            if let Some(id) = c.filter(|id| !self.sel.contains(id)) {
                self.sel = group(self, id);
            }
            self.view.menu = lay.at(pos.y).map(|l| (l, c, t));
        }
        if self.view.menu.is_some() {
            resp.context_menu(|ui| menu(ui, |ui| self.clip_menu(ui)));
        }
    }

    fn clip_menu(&mut self, ui: &mut Ui) {
        ui.set_width(250.0);
        let Some((lane, clip, t)) = self.view.menu else { return };
        let fps = self.tl.fps;
        let item = |ui: &mut Ui, on: bool, s: &str, k: &str| ui.add_enabled(on, Button::new(s).shortcut_text(k).min_size(vec2(250.0, 28.0))).clicked();
        let Some(id) = clip else {
            let gap = self.tl.gap_at(lane, t).is_some();
            if item(ui, gap, "Сомкнуть пустоту", "") {
                self.edit(|l| l.close_gap(lane, t));
                ui.close();
            }
            return;
        };
        let Some((_, c)) = self.tl.find(id) else { return ui.close() };
        let (c, sel) = (c.clone(), self.sel.clone());
        if !self.pool.contains_key(&c.media) {
            if item(ui, true, "Указать, где файл...", "") {
                self.find_lost(c.media);
                ui.close();
            }
            ui.separator();
        }
        if item(ui, true, "Разрезать здесь", "") {
            let g = self.tl.linked(&Ids::from([id]));
            self.edit(|l| {
                l.split(fps.snap(t), Some(&g));
            });
            ui.close();
        }
        if item(ui, true, "Удалить и сомкнуть", "Shift+Del") {
            self.delete(true);
            ui.close();
        }
        if item(ui, true, "Удалить, оставив пустоту", "Del") {
            self.delete(false);
            ui.close();
        }
        ui.separator();
        let tied = self.tl.clips().filter(|(_, o)| o.link == c.link).count() > 1;
        if tied && item(ui, true, "Отвязать звук от видео", "") {
            let g = self.tl.linked(&sel);
            self.edit(|l| l.set_linked(&g, false));
            self.sel = Ids::from([id]);
            ui.close();
        }
        if !tied && item(ui, sel.len() > 1, "Связать выделенное", "") {
            self.edit(|l| l.set_linked(&sel, true));
            ui.close();
        }
        if matches!(lane, Lane::A(_)) {
            ui.separator();
            let mut g = c.gain;
            let text = db_text(g);
            if slider(ui, &mut g, -24.0..=24.0, "Громкость клипа", text, ACCENT).changed() {
                let g = if g.abs() < 0.8 { 0.0 } else { (g * 2.0).round() / 2.0 };
                self.live(None, |l| {
                    if let Some(c) = l.clip_mut(id) {
                        c.gain = g;
                    }
                });
            }
        }
        if let Some(m) = self.pool.get(&c.media) {
            ui.separator();
            let a = m.audio.iter().find(|a| a.stream == c.stream);
            let what = match (a, &m.video) {
                (Some(a), _) => format!("{}, {} Гц, каналов: {}", a.codec.to_uppercase(), a.rate, a.channels),
                (None, Some(v)) => format!("{}, {}×{}", v.codec.to_uppercase(), v.w, v.h),
                _ => String::new(),
            };
            ui.label(RichText::new(&m.name).size(12.0).color(MUTED));
            ui.label(RichText::new(what).size(12.0).color(FAINT));
        }
    }

    fn draw_lane(&mut self, ui: &Ui, p: &Painter, l: Lane, r: Rect, body: Rect) {
        let tl = self.tl.clone();
        let (t0, t1) = (self.view.t(body, body.left()), self.view.t(body, body.right()));
        let v = tl.lane(l);
        let from = v.partition_point(|c| c.end() <= t0);
        let (color, off) = match l {
            Lane::V => (VIDEO, false),
            Lane::A(i) => (track(i), tl.tracks[i].mute || (tl.tracks.iter().any(|t| t.solo) && !tl.tracks[i].solo)),
        };
        let mut cols = vec![];
        for c in v[from..].iter().take_while(|c| c.start < t1) {
            let (x0, x1) = (self.view.x(body, c.start), self.view.x(body, c.end()));
            // Щель в пиксель между клипами делает склейку видимой.
            let cr = Rect::from_min_max(pos2(x0, r.top()), pos2((x1 - 1.0).max(x0 + 1.0), r.bottom()));
            let vis = cr.intersect(body);
            let sel = self.sel.contains(&c.id);
            let color = if off { mix(PANEL, FAINT, 0.55) } else { color };
            let named = vis.width() > 46.0;
            let media = self.pool.get(&c.media).cloned();
            let base = mix(WELL, color, if sel { 0.42 } else { 0.27 });
            p.rect_filled(cr, 3.0, base);
            match (&media, l) {
                (None, _) => {
                    p.text(vis.center(), Align2::CENTER_CENTER, "Файл не найден", font(13.0), RED);
                }
                (Some(m), Lane::V) => {
                    self.draw_thumbs(ui, p, m.id, c, Rect::from_min_max(pos2(cr.left(), cr.top() + NAME), cr.max), body);
                    if sel {
                        p.rect_filled(Rect::from_min_max(pos2(cr.left(), cr.top() + NAME), cr.max), 0.0, Color32::from_white_alpha(26));
                    }
                }
                (Some(m), Lane::A(_)) => {
                    let ctx = self.ctx.clone();
                    let w = self.waves.entry((m.id, c.stream)).or_insert_with(|| Wave::new(m, c.stream, move || ctx.request_repaint()));
                    let lane = wave_rect(r);
                    let wr = Rect::from_x_y_ranges(vis.x_range(), lane.y_range());
                    let n = wr.width().ceil().max(0.0) as usize;
                    let view = &self.view;
                    let at = |k: usize| c.src + secs(view.scroll + (wr.left() - body.left() + k as f32) as f64 / view.zoom) - c.start;
                    w.sample(n, at, &mut cols);
                    let g = db_gain(c.gain);
                    let mut mesh = Mesh::default();
                    let wave = mix(color, Color32::WHITE, if sel { 0.30 } else { 0.10 });
                    for (k, v) in cols.iter().enumerate() {
                        let x = wr.left() + k as f32;
                        // Волна растёт от нижнего края: так её размах вдвое крупнее. Тихое приподнимаем,
                        // иначе речь выглядит прямой линией.
                        let (h, col) = match v {
                            Some((v, exact)) => (((v * g).min(1.0).powf(0.62) * wr.height()).max(1.0), if v * g > 1.0 { RED } else if *exact { wave } else { mix(base, wave, 0.4) }),
                            None => (1.0, mix(base, FAINT, 0.5)),
                        };
                        mesh.add_colored_rect(Rect::from_min_max(pos2(x, wr.bottom() - h), pos2((x + 1.0).min(wr.right()), wr.bottom())), col);
                    }
                    p.add(mesh);
                    if x1 - x0 > 44.0 {
                        let hot = self.view.hot_gain == Some(c.id);
                        let y = gain_y(lane, c.gain);
                        p.hline(vis.x_range(), y, Stroke::new(if hot { 2.0 } else { 1.0 }, Color32::from_white_alpha(if hot { 235 } else if c.gain != 0.0 { 130 } else { 48 })));
                        if hot {
                            let at = ui.input(|i| i.pointer.latest_pos()).map_or(vis.center().x, |p| p.x).clamp(vis.left() + 34.0, (vis.right() - 34.0).max(vis.left() + 34.0));
                            let t = Rect::from_center_size(pos2(at, if y > r.center().y { y - 16.0 } else { y + 16.0 }), vec2(64.0, 20.0));
                            p.rect_filled(t, 6.0, Color32::from_black_alpha(215));
                            p.text(t.center(), Align2::CENTER_CENTER, db_text(c.gain), bold(12.0), TEXT);
                        }
                    }
                }
            }
            // Полоска имени в цвете дорожки.
            let strip = Rect::from_min_size(cr.min, vec2(cr.width(), NAME));
            p.rect_filled(strip, CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, mix(WELL, color, if sel { 0.95 } else { 0.62 }));
            if named {
                let name = media.map_or(String::new(), |m| m.name.clone());
                let gain = if c.gain != 0.0 { format!("   {}", db_text(c.gain)) } else { String::new() };
                let cp = p.with_clip_rect(vis.shrink2(vec2(5.0, 0.0)).intersect(p.clip_rect()));
                cp.text(pos2(vis.left() + 7.0, strip.center().y - 0.5), Align2::LEFT_CENTER, name + &gain, bold(11.5), if sel { BG } else { Color32::from_white_alpha(if off { 130 } else { 225 }) });
            }
            if sel {
                p.rect_stroke(cr, 3.0, Stroke::new(1.5, Color32::from_gray(245)), StrokeKind::Inside);
            }
        }
    }

    /// Шаг миниатюр: степень двойки секунд, чтобы при прокрутке и масштабе брать уже готовые.
    fn thumb_step(&self, m: u32) -> (T, f32) {
        let ratio = self.pool.get(&m).and_then(|m| m.video.as_ref()).map_or(1.78, |v| (v.w as f32 / v.h as f32).clamp(0.4, 3.0));
        let w = (VIDEO_H - NAME) * ratio;
        let need = w as f64 / self.view.zoom;
        (secs(2f64.powf((need * 4.0).log2().floor().max(0.0)) / 4.0), w)
    }
    fn draw_thumbs(&mut self, ui: &Ui, p: &Painter, m: u32, c: &Clip, cr: Rect, body: Rect) {
        let (step, w) = self.thumb_step(m);
        let vis = cr.intersect(body);
        let now = ui.input(|i| i.time);
        let to_x = |t: T| self.view.x(body, t - c.src + c.start);
        let first = (c.src + self.view.t(body, vis.left()) - c.start).div_euclid(step) * step;
        let pc = p.with_clip_rect(vis.intersect(p.clip_rect()));
        let mut t = first;
        while to_x(t) < vis.right() {
            // Нет нужной миниатюры - показываем ближайшую готовую, а не дыру.
            let near = [self.thumb_tex.range((m, T::MIN)..=(m, t)).next_back(), self.thumb_tex.range((m, t)..=(m, T::MAX)).next()].into_iter().flatten().min_by_key(|(k, _)| (k.1 - t).abs()).map(|(k, _)| *k);
            if let Some(e) = near.and_then(|k| self.thumb_tex.get_mut(&k)) {
                e.1 = now;
                let r = Rect::from_min_size(pos2(to_x(t), cr.top()), vec2(w, cr.height()));
                pc.image(e.0.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::from_gray(225));
            }
            t += step;
        }
    }
    fn want_thumbs(&mut self, lay: &Layout, body: Rect) {
        for (k, t) in self.thumbs.take() {
            let img = ColorImage::from_rgba_unmultiplied([t.w, t.h], &t.rgba);
            let tex = self.ctx.load_texture("thumb", img, TextureOptions::LINEAR);
            self.thumb_tex.insert(k, (tex, self.ctx.input(|i| i.time)));
        }
        if self.thumb_tex.len() > 500 {
            let mut v: Vec<_> = self.thumb_tex.iter().map(|(k, x)| (x.1, *k)).collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (_, k) in v.into_iter().take(150) {
                self.thumb_tex.remove(&k);
            }
        }
        let Some((_, r)) = lay.lanes.first().filter(|(_, r)| r.bottom() > body.top()) else { return };
        let _ = r;
        let (t0, t1) = (self.view.t(body, body.left()), self.view.t(body, body.right()));
        let mut want: Vec<(thumbs::Key, _)> = vec![];
        for c in self.tl.video.iter().filter(|c| c.end() > t0 && c.start < t1) {
            let Some(m) = self.pool.get(&c.media) else { continue };
            let (step, _) = self.thumb_step(m.id);
            let mut t = (c.src + (t0.max(c.start) - c.start)).div_euclid(step) * step;
            let end = c.src + (t1.min(c.end()) - c.start);
            while t < end && want.len() < 120 {
                if !self.thumb_tex.contains_key(&(m.id, t)) && !want.iter().any(|w| w.0 == (m.id, t)) {
                    want.push(((m.id, t), m.clone()));
                }
                t += step;
            }
        }
        // Во время быстрой перемотки диск и процессор нужнее самому видео.
        if !matches!(self.view.drag, Some(Drag::Scrub)) || want.len() < 4 {
            self.thumbs.request(want);
        }
    }

    fn draw_marks(&self, p: &Painter, body: Rect) {
        let ruler = Rect::from_min_size(body.min, vec2(body.width(), RULER));
        p.rect_filled(ruler, 0.0, PANEL);
        let fps = self.tl.fps;
        if let Some((a, b)) = self.tl.range() {
            let r = Rect::from_x_y_ranges(self.view.x(body, a)..=self.view.x(body, b), body.y_range());
            p.rect_filled(r, 0.0, Color32::from_white_alpha(14));
            p.rect_filled(Rect::from_min_max(r.min, pos2(r.right(), ruler.bottom())), 0.0, Color32::from_white_alpha(34));
            for x in [r.left(), r.right()] {
                p.vline(x, body.y_range(), Stroke::new(1.0, Color32::from_white_alpha(150)));
            }
        }
        // Подписи не чаще, чем через 90 точек.
        let f = fps.frame();
        let hz = fps.hz().round() as i64;
        let mut steps: Vec<T> = [1, 2, 5, 10, 15, 30].iter().filter(|n| **n < hz).map(|n| n * f).collect();
        steps.extend([1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 14400, 28800].map(|s| s * SEC));
        let step = steps.into_iter().find(|s| to_secs(*s) * self.view.zoom >= 96.0).unwrap_or(86400 * SEC);
        let sub = [10, 5, 4, 2].into_iter().find(|k| step % k == 0 && step / k >= f && to_secs(step) * self.view.zoom / *k as f64 >= 9.0).unwrap_or(1);
        let mut t = self.view.t(body, body.left()).div_euclid(step) * step;
        while self.view.x(body, t) < body.right() {
            for k in 0..sub {
                let x = self.view.x(body, t + step / sub * k);
                p.vline(x, ruler.bottom() - if k == 0 { 11.0 } else { 5.0 }..=ruler.bottom() - 1.0, Stroke::new(1.0, mix(PANEL, FAINT, if k == 0 { 0.95 } else { 0.5 })));
            }
            let s = if step >= SEC { let s = t / SEC; format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { timecode(t, fps) };
            p.text(pos2(self.view.x(body, t) + 5.0, ruler.top() + 13.0), Align2::LEFT_CENTER, s, font(11.5), MUTED);
            t += step;
        }
        for m in &self.tl.markers {
            let x = self.view.x(body, *m);
            p.vline(x, ruler.bottom()..=body.bottom(), Stroke::new(1.0, YELLOW.gamma_multiply(0.5)));
            p.add(Shape::convex_polygon(vec![pos2(x - 5.0, ruler.bottom() - 13.0), pos2(x + 5.0, ruler.bottom() - 13.0), pos2(x + 5.0, ruler.bottom() - 6.0), pos2(x, ruler.bottom()), pos2(x - 5.0, ruler.bottom() - 6.0)], YELLOW, Stroke::NONE));
        }
        if let Some(t) = self.view.snap_line {
            p.vline(self.view.x(body, t), ruler.bottom()..=body.bottom(), Stroke::new(1.5, Color32::WHITE));
        }
        if let Some(Drag::Band(o, _)) = &self.view.drag {
            if let Some(q) = self.ctx.input(|i| i.pointer.latest_pos()) {
                p.rect(Rect::from_two_pos(*o, q), 2.0, Color32::from_white_alpha(18), Stroke::new(1.0, Color32::from_white_alpha(140)), StrokeKind::Inside);
            }
        }
        // На крупном масштабе показываем ширину текущего кадра.
        let t = self.player.time();
        let x = self.view.x(body, t);
        let w = (to_secs(f) * self.view.zoom) as f32;
        if w > 6.0 && self.player.speed() == 0 {
            p.rect_filled(Rect::from_x_y_ranges(x..=x + w, ruler.bottom()..=body.bottom()), 0.0, ACCENT.gamma_multiply(0.13));
        }
        p.vline(x, ruler.bottom() - 8.0..=body.bottom(), Stroke::new(1.5, ACCENT));
        p.add(Shape::convex_polygon(vec![pos2(x - 6.5, ruler.bottom() - 17.0), pos2(x + 6.5, ruler.bottom() - 17.0), pos2(x + 6.5, ruler.bottom() - 8.0), pos2(x, ruler.bottom() - 1.0), pos2(x - 6.5, ruler.bottom() - 8.0)], ACCENT, Stroke::NONE));
    }

    fn heads(&mut self, ui: &mut Ui, lay: &Layout, area: Rect) {
        let clip = Rect::from_min_max(area.min, pos2(area.left() + HEAD, area.bottom()));
        ui.scope(|ui| {
            ui.set_clip_rect(clip);
            for (l, r) in &lay.lanes {
                let h = Rect::from_min_max(pos2(area.left() + 4.0, r.top()), pos2(area.left() + HEAD - 2.0, r.bottom()));
                match l {
                    Lane::V => {
                        ui.painter().rect_filled(h, 5.0, RAISED);
                        chip(ui.painter(), pos2(h.left() + 9.0, h.center().y - 10.0), "V", VIDEO);
                        ui.painter().text(h.left_center() + vec2(46.0, 0.0), Align2::LEFT_CENTER, "Видео", font(13.5), TEXT);
                    }
                    Lane::A(i) => self.audio_head(ui, *i, h),
                }
            }
            if let Some((_, last)) = lay.lanes.last().filter(|_| self.tl.tracks.len() < MAX_TRACKS) {
                let r = Rect::from_min_size(pos2(area.left() + 4.0, last.bottom() + 5.0), vec2(HEAD - 6.0, 24.0));
                let resp = ui.interact(r, ui.scope_id().with("add_track"), Sense::click());
                let k = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
                ui.painter().rect_filled(r, 5.0, mix(PANEL, RAISED, k));
                ui.painter().text(r.center(), Align2::CENTER_CENTER, "Добавить дорожку", font(12.5), mix(FAINT, TEXT, k));
                if resp.clicked() {
                    self.edit(|l| l.tracks.push(Track::default()));
                }
            }
        });
    }
    fn audio_head(&mut self, ui: &mut Ui, i: usize, h: Rect) {
        let t = self.tl.tracks[i].clone();
        let resp = ui.interact(h, ui.scope_id().with(("head", i)), Sense::click());
        let k = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
        ui.painter().rect_filled(h, 5.0, if self.track == i { mix(RAISED, HOVER, 0.75) } else { mix(RAISED, HOVER, k * 0.4) });
        let top = h.center().y - 11.0;
        chip(ui.painter(), pos2(h.left() + 9.0, h.center().y - 10.0), &format!("A{}", i + 1), track(i));
        let x = h.left() + 46.0;
        if let Some((_, mut s)) = self.view.rename.take_if(|(k, _)| *k == i) {
            let r = ui.put(Rect::from_min_max(pos2(x - 4.0, top - 11.0), pos2(h.right() - 6.0, top + 11.0)), TextEdit::singleline(&mut s).hint_text(format!("Дорожка {}", i + 1)).font(font(13.0)));
            if !r.has_focus() && !r.lost_focus() {
                r.request_focus();
            }
            if r.lost_focus() {
                self.edit(|l| l.tracks[i].name = s.trim().chars().take(40).collect());
            } else {
                self.view.rename = Some((i, s));
            }
        } else {
            let p = ui.painter().with_clip_rect(Rect::from_min_max(pos2(x, h.top()), pos2(h.right() - 6.0, h.bottom())).intersect(ui.clip_rect()));
            p.text(pos2(x, top), Align2::LEFT_CENTER, fit_text(ui, &track_name(&t, i), font(13.5), h.right() - 8.0 - x), font(13.5), if t.mute { FAINT } else { TEXT });
        }
        let b = |k: f32| Rect::from_min_size(pos2(x + k * 27.0, top + 11.0), vec2(24.0, 19.0));
        if letter(ui, b(0.0), ui.scope_id().with(("m", i)), "M", t.mute, YELLOW, "Заглушить дорожку").clicked() {
            self.edit(|l| l.tracks[i].mute = !t.mute);
        }
        if letter(ui, b(1.0), ui.scope_id().with(("s", i)), "S", t.solo, GREEN, "Слушать только эту дорожку").clicked() {
            self.edit(|l| l.tracks[i].solo = !t.solo);
        }
        ui.painter().text(pos2(h.right() - 9.0, top + 20.5), Align2::RIGHT_CENTER, db_text(t.gain), font(11.5), MUTED);
        if resp.clicked() {
            self.track = i;
        }
        if resp.double_clicked() {
            self.view.rename = Some((i, t.name.clone()));
        }
        resp.context_menu(|ui| {
            menu(ui, |ui| {
                ui.set_width(200.0);
                if ui.add(Button::new("Переименовать").min_size(vec2(200.0, 28.0))).clicked() {
                    self.view.rename = Some((i, t.name.clone()));
                    ui.close();
                }
                if ui.add_enabled(self.tl.tracks.len() > 1, Button::new("Удалить дорожку").min_size(vec2(200.0, 28.0))).clicked() {
                    self.edit(|l| l.remove_track(i));
                    ui.close();
                }
            })
        });
    }

    /// Полоса масштаба, как в Premiere: середину двигаем, за круглые концы меняем масштаб.
    fn minimap(&mut self, ui: &mut Ui, r: Rect) {
        let resp = ui.interact(r, ui.scope_id().with("map"), Sense::click_and_drag());
        let vis = self.view.width / self.view.zoom;
        let total = (to_secs(self.tl.dur()) * 1.02).max(self.view.scroll + vis).max(0.1);
        let k = r.width() as f64 / total;
        let d = r.height();
        let w = ((vis * k) as f32).max(d * 2.0 + 10.0).min(r.width());
        let x = (r.left() + (self.view.scroll * k) as f32).min(r.right() - w).max(r.left());
        let th = Rect::from_min_size(pos2(x, r.top()), vec2(w, d));
        let ends = [th.left_center() + vec2(d / 2.0, 0.0), th.right_center() - vec2(d / 2.0, 0.0)];
        let over = resp.hover_pos().and_then(|p| ends.iter().position(|e| e.distance(p) < d * 0.75));
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.drag_started() || resp.clicked() {
                let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
                self.view.drag = Some(match ends.iter().position(|e| e.distance(from) < d * 0.75) {
                    Some(0) => Drag::MapEnd(true, self.view.scroll + vis),
                    Some(_) => Drag::MapEnd(false, self.view.scroll),
                    None => Drag::Map(if th.contains(from) { (from.x - th.left()) as f64 } else { w as f64 / 2.0 }),
                });
            }
            let t = ((pos.x - r.left()) as f64 / k).max(0.0);
            match self.view.drag {
                Some(Drag::Map(off)) => {
                    self.view.scroll = (((pos.x - r.left()) as f64 - off) / k).clamp(0.0, (total - vis).max(0.0));
                    self.view.fitted = false;
                }
                Some(Drag::MapEnd(left, fixed)) if resp.dragged() => {
                    let span = if left { fixed - t } else { t - fixed }.max(self.view.width / 6000.0).min(total);
                    self.view.zoom = self.view.width / span;
                    self.view.scroll = if left { (fixed - span).max(0.0) } else { fixed };
                    self.view.fitted = false;
                }
                _ => {}
            }
        }
        if !ui.input(|i| i.pointer.any_down()) && matches!(self.view.drag, Some(Drag::Map(_) | Drag::MapEnd(..))) {
            self.view.drag = None;
        }
        if over.is_some() || matches!(self.view.drag, Some(Drag::MapEnd(..))) {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
        let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || resp.dragged(), 0.12);
        let p = ui.painter();
        p.rect_filled(r, d / 2.0, WELL);
        let bar = mix(HOVER, FAINT, 0.15 + 0.35 * h);
        p.rect_filled(th, d / 2.0, bar);
        let hx = r.left() + (to_secs(self.player.time()) * k) as f32;
        p.vline(hx, r.top() + 2.0..=r.bottom() - 2.0, Stroke::new(1.5, ACCENT));
        for (i, e) in ends.iter().enumerate() {
            p.circle_filled(*e, d / 2.0 - 2.5, if over == Some(i) { Color32::WHITE } else { mix(WELL, bar, 0.25) });
            p.circle_stroke(*e, d / 2.0 - 2.5, Stroke::new(1.5, mix(bar, TEXT, 0.6)));
        }
        resp.tip("Середину двигай, за концы меняй масштаб");
    }
}

/// Место под волну внутри дорожки: ниже полоски имени.
fn wave_rect(lane: Rect) -> Rect {
    Rect::from_min_max(pos2(lane.left(), lane.top() + NAME + 3.0), pos2(lane.right(), lane.bottom() - 2.0))
}
fn gain_y(r: Rect, db: f32) -> f32 {
    r.center().y - db.clamp(-SWING, SWING) / (SWING * 2.0) * r.height()
}
/// Цветной ярлык дорожки: V, A1, A2...
fn chip(p: &Painter, at: Pos2, text: &str, color: Color32) {
    let r = Rect::from_min_size(at, vec2(28.0, 20.0));
    p.rect_filled(r, 5.0, mix(RAISED, color, 0.45));
    p.text(r.center(), Align2::CENTER_CENTER, text, bold(11.5), mix(color, Color32::WHITE, 0.75));
}
/// Магнит нарисован сами: в системном наборе значков его нет.
fn magnet(ui: &mut Ui, on: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
    let k = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    if on {
        ui.painter().rect_filled(r, 8.0, ACCENT.gamma_multiply(0.20 + 0.08 * k));
    } else if k > 0.0 {
        ui.painter().rect_filled(r, 8.0, Color32::from_white_alpha((22.0 * k) as u8));
    }
    let col = if on { mix(ACCENT, Color32::WHITE, 0.25) } else { mix(Color32::from_gray(208), Color32::WHITE, k) };
    let c = r.center() + vec2(0.0, 1.0);
    let mut v = vec![c + vec2(-5.5, -7.0), c + vec2(-5.5, 0.0)];
    v.extend((0..=12).map(|i| c + 5.5 * Vec2::angled(std::f32::consts::PI * (1.0 - i as f32 / 12.0))));
    v.push(c + vec2(5.5, -7.0));
    ui.painter().line(v, Stroke::new(3.0, col));
    for d in [-5.5, 5.5] {
        ui.painter().hline(c.x + d - 2.2..=c.x + d + 2.2, c.y - 4.2, Stroke::new(1.4, if on { mix(PANEL, ACCENT, 0.2) } else { PANEL }));
    }
    resp
}

pub fn track_name(t: &Track, i: usize) -> String {
    if t.name.is_empty() { format!("Дорожка {}", i + 1) } else { t.name.clone() }
}
pub fn db_text(db: f32) -> String {
    if db <= MIN_DB { "тихо".into() } else if db.abs() < 0.05 { "0 дБ".into() } else { format!("{db:+.1} дБ").replace('.', ",").replace('-', "−") }
}
