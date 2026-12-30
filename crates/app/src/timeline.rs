//! Линейка: рисование и работа мышью.
use crate::app::App;
use crate::theme::*;
use eframe::egui::{self, *};
use engine::model::*;
use engine::thumbs;
use engine::time::*;
use engine::wave::Wave;
use std::sync::Arc;

const HEAD: f32 = 158.0;
const RULER: f32 = 28.0;
const VIDEO_H: f32 = 66.0;
const GAP: f32 = 3.0;
const MAP: f32 = 16.0;

enum Drag {
    Scrub,
    Move { ids: Ids, from: Arc<Timeline>, grab: T, lane: Lane, moved: bool },
    Trim { ids: Ids, from: Arc<Timeline>, edge: Edge, grab: T },
    Band(Pos2, Ids),
    Pan,
    Map(f64),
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
    menu: Option<(Lane, Option<u32>, T)>,
    pub rename: Option<(usize, String)>,
}
impl Default for View {
    fn default() -> Self {
        View { zoom: 50.0, scroll: 0.0, fit: true, fitted: true, follow: false, snap: true, razor: false, width: 1000.0, vscroll: 0.0, drag: None, snap_line: None, menu: None, rename: None }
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
        let bar = Rect::from_min_size(all.min + vec2(12.0, 4.0), vec2(all.width() - 24.0, 38.0));
        ui.scope_builder(UiBuilder::new().max_rect(bar).layout(egui::Layout::left_to_right(Align::Center)), |ui| self.tools(ui));
        let area = Rect::from_min_max(pos2(all.left(), all.top() + 44.0), all.max);
        let body = Rect::from_min_max(pos2(area.left() + HEAD, area.top()), pos2(area.right() - 8.0, area.bottom() - MAP - 4.0));
        if self.tl.is_empty() {
            ui.painter().rect_filled(body, 6.0, BG);
            ui.painter().text(body.center(), Align2::CENTER_CENTER, "Здесь появятся видео и звуковые дорожки", font(14.0), FAINT);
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
        let free = lanes_area.height() - VIDEO_H - GAP * (n + 1.0) - 30.0;
        let ah = (free / n).clamp(46.0, 110.0);
        let need = VIDEO_H + (ah + GAP) * n + 34.0;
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
        p.rect_filled(body, 0.0, BG);
        let lp = ui.painter().with_clip_rect(Rect::from_min_max(pos2(body.left(), lanes_area.top()), body.max));
        for (l, r) in &lay.lanes {
            lp.rect_filled(*r, 0.0, mix(BG, PANEL, 0.75));
            self.draw_lane(ui, &lp, *l, *r, body);
        }
        self.draw_marks(&p, body);
        self.heads(ui, &lay, lanes_area);
        // Дорожки не поместились: показываем, что ниже есть ещё.
        if need > lanes_area.height() {
            let k = lanes_area.height() / need;
            let top = lanes_area.top() + self.view.vscroll * k;
            ui.painter().rect_filled(Rect::from_min_size(pos2(body.right() + 2.0, top), vec2(4.0, lanes_area.height() * k)), 2.0, FAINT);
        }
        self.minimap(ui, Rect::from_min_max(pos2(body.left(), area.bottom() - MAP), pos2(body.right(), area.bottom() - 4.0)));
        self.want_thumbs(&lay, body);
    }

    fn tools(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.x = 4.0;
        let some = !self.tl.is_empty();
        // В узком окне убираем то, без чего можно обойтись: у масштаба есть колесо, у прилипания - клавиша.
        let width = ui.available_width();
        let ranged = self.tl.range().is_some();
        if icon_button(ui, icon::POINTER, 15.0, !self.view.razor, true, "Выделение (V)").clicked() {
            self.view.razor = false;
        }
        if icon_button(ui, icon::CUT, 15.0, self.view.razor, true, "Лезвие (C): щёлкни по клипу, чтобы разрезать").clicked() {
            self.view.razor = true;
        }
        ui.add_space(8.0);
        if text_button(ui, "", "Разрезать", false, some).on_hover_text("Разрезать под указателем все дорожки, а если что-то выделено, то только выделенное (Ctrl+K)").clicked() {
            self.split_here();
        }
        let sel = !self.sel.is_empty();
        if text_button(ui, icon::DELETE, "Удалить", false, sel).on_hover_text("Удалить выделенное и сомкнуть края (Shift+Delete). Просто Delete оставит пустоту").clicked() {
            self.delete(true);
        }
        if icon_button(ui, icon::FLAG, 15.0, false, some, "Поставить или убрать метку (M)").clicked() {
            self.marker();
        }
        if let Some((a, b)) = self.tl.range() {
            ui.add_space(10.0);
            ui.label(RichText::new(format!("Отрезок {}", crate::app::trim_num(to_secs(b - a)) + " с")).color(ACCENT));
            ui.add_space(2.0);
            if text_button(ui, "", "Оставить только его", false, true).on_hover_text("Удалить всё, что снаружи отрезка").clicked() {
                self.keep_range();
            }
            if text_button(ui, "", "Вырезать", false, true).on_hover_text("Удалить отрезок со всех дорожек и сомкнуть края").clicked() {
                self.cut_range(true);
            }
            if icon_button(ui, icon::CLOSE, 12.0, false, true, "Снять отрезок (X)").clicked() {
                self.clear_marks();
            }
        } else if some && width > 1230.0 {
            ui.add_space(10.0);
            ui.label(RichText::new("I и O отмечают начало и конец нужного отрезка").size(13.0).color(FAINT));
        }
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if text_button(ui, "", "Показать всё", false, some).on_hover_text("Уместить всю линейку (\\)").clicked() {
                self.view.fit = true;
            }
            if width < if ranged { 1210.0 } else { 900.0 } {
                return;
            }
            let (r, resp) = ui.allocate_exact_size(vec2(130.0, 28.0), Sense::click_and_drag());
            let (lo, hi) = ((self.view.width / (to_secs(self.tl.dur()) * 1.02).max(0.05)).clamp(0.002, 3000.0).ln(), 4000f64.ln());
            if let Some(p) = resp.interact_pointer_pos().filter(|_| some && (resp.dragged() || resp.clicked())) {
                let z = (lo + (hi - lo) * egui::remap_clamp(p.x, r.left()..=r.right(), 0.0..=1.0) as f64).exp();
                let head = to_secs(self.player.time());
                let vis = head >= self.view.scroll && head <= self.view.scroll + self.view.width / self.view.zoom;
                self.view.zoom_by(z / self.view.zoom, vis.then_some(head));
            }
            let k = (((self.view.zoom.ln() - lo) / (hi - lo).max(0.01)) as f32).clamp(0.0, 1.0);
            let x = egui::lerp(r.left() + 6.0..=r.right() - 6.0, k);
            ui.painter().rect_filled(Rect::from_center_size(r.center(), vec2(r.width(), 4.0)), 2.0, HOVER);
            ui.painter().circle_filled(pos2(x, r.center().y), 6.0, if some { TEXT } else { FAINT });
            resp.on_hover_text("Масштаб. Удобнее колесом мыши над линейкой");
            ui.label(RichText::new("Масштаб").size(13.0).color(MUTED));
            ui.add_space(8.0);
            let mut s = self.view.snap;
            let (r, resp) = ui.allocate_exact_size(vec2(112.0, 28.0), Sense::click());
            if resp.clicked() {
                s = !s;
            }
            ui.painter().rect_filled(r, 6.0, if s { ACCENT.gamma_multiply(0.2) } else { RAISED });
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "Прилипание", font(13.0), if s { ACCENT } else { MUTED });
            resp.on_hover_text("Клипы и края притягиваются к склейкам, меткам и указателю (S)");
            self.view.snap = s;
        });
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
            Some(Drag::Map(_)) | None => {}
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
        if !ui.input(|i| i.pointer.any_down()) && !matches!(drag, Some(Drag::Map(_))) {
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
            resp.context_menu(|ui| self.clip_menu(ui));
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
            let base = if off { mix(PANEL, FAINT, 0.25) } else { mix(PANEL, color, if l == Lane::V { 0.75 } else { 0.27 }) };
            p.rect_filled(cr, 4.0, base);
            let media = self.pool.get(&c.media).cloned();
            match (&media, l) {
                (None, _) => {
                    p.text(vis.center(), Align2::CENTER_CENTER, "Файл не найден", font(13.0), RED);
                }
                (Some(m), Lane::V) => self.draw_thumbs(ui, p, m.id, c, cr, body),
                (Some(m), Lane::A(_)) => {
                    let ctx = self.ctx.clone();
                    let w = self.waves.entry((m.id, c.stream)).or_insert_with(|| Wave::new(m, c.stream, move || ctx.request_repaint()));
                    let wr = Rect::from_min_max(pos2(vis.left(), r.top() + if vis.width() > 60.0 { 17.0 } else { 3.0 }), pos2(vis.right(), r.bottom() - 3.0));
                    let n = wr.width().ceil().max(0.0) as usize;
                    let view = &self.view;
                    let at = |k: usize| c.src + secs(view.scroll + (wr.left() - body.left() + k as f32) as f64 / view.zoom) - c.start;
                    w.sample(n, at, &mut cols);
                    let g = db_gain(c.gain);
                    let mut mesh = Mesh::default();
                    let (mid, half) = (wr.center().y, wr.height() / 2.0);
                    let wave = if off { mix(PANEL, FAINT, 0.8) } else { color };
                    for (k, v) in cols.iter().enumerate() {
                        let x = wr.left() + k as f32;
                        // Тихое приподнимаем, иначе речь выглядит прямой линией.
                        let (h, col) = match v {
                            Some((v, exact)) => (((v * g).min(1.0).powf(0.62) * half).max(0.5), if v * g > 1.0 { RED } else if *exact { wave } else { mix(base, wave, 0.35) }),
                            None => (0.5, FAINT),
                        };
                        mesh.add_colored_rect(Rect::from_min_max(pos2(x, mid - h), pos2((x + 1.0).min(wr.right()), mid + h)), col);
                    }
                    p.add(mesh);
                }
            }
            if vis.width() > 60.0 {
                let name = media.map_or(String::new(), |m| m.name.clone());
                let gain = if c.gain != 0.0 { format!("  {}", db_text(c.gain)) } else { String::new() };
                let cp = p.with_clip_rect(vis.shrink2(vec2(6.0, 0.0)).intersect(p.clip_rect()));
                if l == Lane::V {
                    cp.rect_filled(Rect::from_min_size(vis.left_top(), vec2(vis.width(), 17.0)), 0.0, Color32::from_black_alpha(120));
                }
                cp.text(vis.left_top() + vec2(7.0, 9.0), Align2::LEFT_CENTER, name + &gain, font(11.5), if off { FAINT } else { mix(TEXT, color, 0.15) });
            }
            if sel {
                p.rect_stroke(cr, 4.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
            }
        }
    }

    /// Шаг миниатюр: степень двойки секунд, чтобы при прокрутке и масштабе брать уже готовые.
    fn thumb_step(&self, m: u32) -> (T, f32) {
        let ratio = self.pool.get(&m).and_then(|m| m.video.as_ref()).map_or(1.78, |v| (v.w as f32 / v.h as f32).clamp(0.4, 3.0));
        let w = VIDEO_H * ratio;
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
                pc.image(e.0.id(), r, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::from_gray(205));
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
            p.rect_filled(r, 0.0, ACCENT.gamma_multiply(0.10));
            p.rect_filled(Rect::from_min_max(r.min, pos2(r.right(), ruler.bottom())), 0.0, ACCENT.gamma_multiply(0.30));
            for x in [r.left(), r.right()] {
                p.vline(x, body.y_range(), Stroke::new(1.0, ACCENT.gamma_multiply(0.7)));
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
                p.vline(x, ruler.bottom() - if k == 0 { 9.0 } else { 4.0 }..=ruler.bottom(), Stroke::new(1.0, if k == 0 { MUTED } else { FAINT }));
            }
            let s = if step >= SEC { let s = t / SEC; format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { timecode(t, fps) };
            p.text(pos2(self.view.x(body, t) + 4.0, ruler.top() + 9.0), Align2::LEFT_CENTER, s, font(11.5), MUTED);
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
                p.rect(Rect::from_two_pos(*o, q), 2.0, ACCENT.gamma_multiply(0.12), Stroke::new(1.0, ACCENT), StrokeKind::Inside);
            }
        }
        // На крупном масштабе показываем ширину текущего кадра.
        let t = self.player.time();
        let x = self.view.x(body, t);
        let w = (to_secs(f) * self.view.zoom) as f32;
        if w > 6.0 && self.player.speed() == 0 {
            p.rect_filled(Rect::from_x_y_ranges(x..=x + w, ruler.bottom()..=body.bottom()), 0.0, ACCENT.gamma_multiply(0.13));
        }
        p.vline(x, ruler.top() + 6.0..=body.bottom(), Stroke::new(2.0, ACCENT));
        p.add(Shape::convex_polygon(vec![pos2(x - 7.0, ruler.top() + 3.0), pos2(x + 7.0, ruler.top() + 3.0), pos2(x + 7.0, ruler.top() + 11.0), pos2(x, ruler.top() + 19.0), pos2(x - 7.0, ruler.top() + 11.0)], ACCENT, Stroke::NONE));
    }

    fn heads(&mut self, ui: &mut Ui, lay: &Layout, area: Rect) {
        let clip = Rect::from_min_max(area.min, pos2(area.left() + HEAD, area.bottom()));
        ui.scope(|ui| {
            ui.set_clip_rect(clip);
            for (l, r) in &lay.lanes {
                let h = Rect::from_min_max(pos2(area.left() + 8.0, r.top()), pos2(area.left() + HEAD - 6.0, r.bottom()));
                match l {
                    Lane::V => {
                        ui.painter().rect_filled(h, 5.0, mix(BG, RAISED, 0.6));
                        ui.painter().rect_filled(Rect::from_min_size(h.min, vec2(4.0, h.height())), 2.0, mix(VIDEO, Color32::WHITE, 0.2));
                        ui.painter().text(h.left_center() + vec2(14.0, 0.0), Align2::LEFT_CENTER, "Видео", font(14.0), TEXT);
                    }
                    Lane::A(i) => self.audio_head(ui, *i, h),
                }
            }
            if let Some((_, last)) = lay.lanes.last().filter(|_| self.tl.tracks.len() < MAX_TRACKS) {
                let r = Rect::from_min_size(pos2(area.left() + 8.0, last.bottom() + 5.0), vec2(HEAD - 14.0, 24.0));
                let resp = ui.interact(r, ui.scope_id().with("add_track"), Sense::click());
                ui.painter().rect_filled(r, 5.0, if resp.hovered() { HOVER } else { PANEL });
                ui.painter().text(r.center(), Align2::CENTER_CENTER, "+ дорожка звука", font(12.5), if resp.hovered() { TEXT } else { MUTED });
                if resp.clicked() {
                    self.edit(|l| l.tracks.push(Track::default()));
                }
            }
        });
    }
    fn audio_head(&mut self, ui: &mut Ui, i: usize, h: Rect) {
        let t = self.tl.tracks[i].clone();
        let resp = ui.interact(h, ui.scope_id().with(("head", i)), Sense::click());
        ui.painter().rect_filled(h, 5.0, if self.track == i { RAISED } else { mix(BG, RAISED, 0.6) });
        ui.painter().rect_filled(Rect::from_min_size(h.min, vec2(4.0, h.height())), 2.0, track(i));
        let top = h.top() + h.height() / 2.0 - 11.0;
        if let Some((_, mut s)) = self.view.rename.take_if(|(k, _)| *k == i) {
            let r = ui.put(Rect::from_min_size(pos2(h.left() + 8.0, top - 11.0), vec2(h.width() - 14.0, 22.0)), TextEdit::singleline(&mut s).font(font(13.0)));
            if !r.has_focus() && !r.lost_focus() {
                r.request_focus();
            }
            if r.lost_focus() {
                self.edit(|l| l.tracks[i].name = s.trim().chars().take(40).collect());
            } else {
                self.view.rename = Some((i, s));
            }
        } else {
            let p = ui.painter().with_clip_rect(h.shrink2(vec2(4.0, 0.0)));
            p.text(pos2(h.left() + 14.0, top), Align2::LEFT_CENTER, track_name(&t, i), font(13.5), if t.mute { FAINT } else { TEXT });
        }
        let y = top + 12.0;
        let b = |k: f32| Rect::from_min_size(pos2(h.left() + 13.0 + k * 28.0, y), vec2(24.0, 19.0));
        if letter(ui, b(0.0), ui.scope_id().with(("m", i)), "M", t.mute, YELLOW, "Заглушить дорожку").clicked() {
            self.edit(|l| l.tracks[i].mute = !t.mute);
        }
        if letter(ui, b(1.0), ui.scope_id().with(("s", i)), "S", t.solo, GREEN, "Слушать только эту дорожку").clicked() {
            self.edit(|l| l.tracks[i].solo = !t.solo);
        }
        ui.painter().text(pos2(h.right() - 8.0, y + 9.5), Align2::RIGHT_CENTER, db_text(t.gain), font(11.5), MUTED);
        if resp.clicked() {
            self.track = i;
        }
        if resp.double_clicked() {
            self.view.rename = Some((i, track_name(&t, i)));
        }
        resp.context_menu(|ui| {
            if ui.button("Переименовать").clicked() {
                self.view.rename = Some((i, track_name(&t, i)));
                ui.close();
            }
            if ui.add_enabled(self.tl.tracks.len() > 1, Button::new("Удалить дорожку")).clicked() {
                self.edit(|l| l.remove_track(i));
                ui.close();
            }
        });
    }

    /// Полоса снизу: вся запись целиком и видимая часть.
    fn minimap(&mut self, ui: &mut Ui, r: Rect) {
        let resp = ui.interact(r, ui.scope_id().with("map"), Sense::click_and_drag());
        let vis = self.view.width / self.view.zoom;
        let total = (to_secs(self.tl.dur()) * 1.02).max(self.view.scroll + vis).max(0.1);
        let k = r.width() as f64 / total;
        let p = ui.painter();
        p.rect_filled(r, 4.0, BG);
        for c in &self.tl.video {
            let a = r.left() + (to_secs(c.start) * k) as f32;
            p.rect_filled(Rect::from_x_y_ranges(a..=(a + (to_secs(c.dur) * k) as f32 - 0.5).max(a + 0.5), r.center().y - 1.5..=r.center().y + 1.5), 0.0, mix(BG, VIDEO, 0.9));
        }
        let w = ((vis * k) as f32).max(24.0).min(r.width());
        let x = (r.left() + (self.view.scroll * k) as f32).min(r.right() - w);
        let th = Rect::from_min_size(pos2(x, r.top()), vec2(w, r.height()));
        if let Some(pos) = resp.interact_pointer_pos() {
            if resp.drag_started() || resp.clicked() {
                let off = if th.contains(pos) { (pos.x - th.left()) as f64 } else { w as f64 / 2.0 };
                self.view.drag = Some(Drag::Map(off));
            }
            if let Some(Drag::Map(off)) = self.view.drag {
                self.view.scroll = (((pos.x - r.left()) as f64 - off) / k).clamp(0.0, (total - vis).max(0.0));
                self.view.fitted = false;
            }
        }
        if !ui.input(|i| i.pointer.any_down()) && matches!(self.view.drag, Some(Drag::Map(_))) {
            self.view.drag = None;
        }
        p.rect_filled(th, 4.0, if resp.hovered() || resp.dragged() { TEXT.gamma_multiply(0.30) } else { TEXT.gamma_multiply(0.17) });
        let hx = r.left() + (to_secs(self.player.time()) * k) as f32;
        p.vline(hx, r.y_range(), Stroke::new(1.5, ACCENT));
    }
}

pub fn track_name(t: &Track, i: usize) -> String {
    if t.name.is_empty() { format!("Дорожка {}", i + 1) } else { t.name.clone() }
}
pub fn db_text(db: f32) -> String {
    if db <= MIN_DB { "тихо".into() } else if db.abs() < 0.05 { "0 дБ".into() } else { format!("{db:+.1} дБ").replace('.', ",").replace('-', "−") }
}
