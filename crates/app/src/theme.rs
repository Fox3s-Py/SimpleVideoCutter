//! Цвета, шрифты и мелкие элементы управления. Все цвета программы собраны здесь.
use eframe::egui::{self, *};
use crate::glass;
use std::sync::Arc;

const fn c(h: u32) -> Color32 {
    Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}
/// Швы между панелями и фон окна.
pub const BG: Color32 = c(0x0F0F0F);
pub const PANEL: Color32 = c(0x1E1E1E);
/// Дорожки линейки: чуть глубже панели, чтобы клипы лежали «внутри».
pub const WELL: Color32 = c(0x171717);
pub const RAISED: Color32 = c(0x2C2C2C);
pub const HOVER: Color32 = c(0x3A3A3A);
pub const LINE: Color32 = c(0x303030);
pub const TEXT: Color32 = c(0xECECEC);
pub const MUTED: Color32 = c(0xB4B4B4);
pub const FAINT: Color32 = c(0x8C8C8C);
/// Синий - только у указателя времени, таймкода и включённых инструментов, как в Premiere.
pub const ACCENT: Color32 = c(0x4C9FFF);
pub const VIDEO: Color32 = c(0x7178C8);
pub const RED: Color32 = c(0xF25B57);
pub const YELLOW: Color32 = c(0xE8C04C);
pub const GREEN: Color32 = c(0x3FC58C);
/// У каждой звуковой дорожки свой цвет, одинаковый на линейке и в микшере.
pub fn track(i: usize) -> Color32 {
    [c(0x35B38C), c(0xC98BD8), c(0xDDA44B), c(0x4DB2C9), c(0xE27D6D), c(0x9DC25A), c(0x8E9BE0), c(0xB59A7C)][i % 8]
}
pub fn mix(a: Color32, b: Color32, k: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

pub mod icon {
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const PREV: &str = "\u{E892}";
    pub const NEXT: &str = "\u{E893}";
    pub const LEFT: &str = "\u{E76B}";
    pub const RIGHT: &str = "\u{E76C}";
    pub const CUT: &str = "\u{E8C6}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const REDO: &str = "\u{E7A6}";
    pub const SAVE: &str = "\u{E74E}";
    pub const OPEN: &str = "\u{E838}";
    pub const CLOSE: &str = "\u{E711}";
    pub const CHECK: &str = "\u{E73E}";
    pub const FLAG: &str = "\u{E7C1}";
    pub const EXPORT: &str = "\u{EDE1}";
    pub const FIT: &str = "\u{E9A6}";
    pub const POINTER: &str = "\u{E8B0}";
    pub const FILM: &str = "\u{E8B2}";
    pub const KEYS: &str = "\u{E765}";
    pub const COPY: &str = "\u{E8C8}";
    pub const MUSIC: &str = "\u{EC4F}";
    pub const NEW: &str = "\u{E8A5}";
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}
pub fn font(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Шрифты берём из Windows: ничего не нужно носить с программой, а кириллица привычная.
fn fonts() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let base = f.families[&FontFamily::Proportional].clone();
    let mut load = |name: &str, files: &[&str]| {
        for file in files {
            if let Ok(b) = std::fs::read(format!("C:/Windows/Fonts/{file}")) {
                f.font_data.insert(name.into(), Arc::new(FontData::from_owned(b)));
                return vec![name.to_owned()];
            }
        }
        vec![]
    };
    let (ui, semi, mono, ic) = (load("ui", &["segoeui.ttf"]), load("semi", &["seguisb.ttf"]), load("mono", &["consola.ttf"]), load("icons", &["SegoeIcons.ttf", "segmdl2.ttf"]));
    let join = |a: Vec<String>| a.into_iter().chain(base.clone()).collect::<Vec<_>>();
    f.families.insert(FontFamily::Proportional, join(ui.clone()));
    f.families.insert(FontFamily::Name("bold".into()), join([semi, ui].concat()));
    f.families.insert(FontFamily::Monospace, join(mono));
    f.families.insert(FontFamily::Name("icons".into()), join(ic));
    f
}

pub fn install(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        for (k, v) in [(TextStyle::Body, 14.0), (TextStyle::Button, 14.0), (TextStyle::Small, 12.0), (TextStyle::Heading, 20.0)] {
            s.text_styles.insert(k, font(v));
        }
        s.text_styles.insert(TextStyle::Monospace, mono(14.0));
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.slider_rail_height = 4.0;
        s.spacing.menu_margin = Margin::same(6);
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.35;
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        // Меню и окна рисуют под собой стекло сами, см. `glass`.
        v.window_fill = Color32::TRANSPARENT;
        v.window_stroke = Stroke::NONE;
        v.popup_shadow = Shadow::NONE;
        v.window_shadow = Shadow::NONE;
        v.window_corner_radius = 12.into();
        v.menu_corner_radius = 12.into();
        v.extreme_bg_color = c(0x141414);
        v.faint_bg_color = RAISED;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.40);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        for (x, bg, fg) in [(&mut w.noninteractive, PANEL, TEXT), (&mut w.inactive, RAISED, TEXT), (&mut w.hovered, HOVER, Color32::WHITE), (&mut w.active, HOVER, Color32::WHITE), (&mut w.open, HOVER, TEXT)] {
            x.bg_fill = bg;
            x.weak_bg_fill = bg;
            x.bg_stroke = Stroke::NONE;
            x.fg_stroke = Stroke::new(1.0, fg);
            x.corner_radius = 8.into();
            x.expansion = 0.0;
        }
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.hovered.bg_stroke = Stroke::NONE;
    });
}

/// Панель рабочей области: скруглённая плита в сетке с тонкими швами.
pub fn panel(ui: &Ui, r: Rect) {
    ui.painter().rect_filled(r, 10.0, PANEL);
}
/// Заголовок панели и пояснение рядом. Возвращает x, где кончился текст.
pub fn heading(ui: &Ui, at: Pos2, title: &str, note: &str) -> f32 {
    let r = ui.painter().text(at, Align2::LEFT_CENTER, title, bold(13.0), TEXT);
    if note.is_empty() { r.right() } else { ui.painter().text(pos2(r.right() + 9.0, at.y), Align2::LEFT_CENTER, note, font(13.0), FAINT).right() }
}

/// Текст, который гарантированно влезает в `w`: лишнее заменяется многоточием.
pub fn fit_text(ui: &Ui, s: &str, f: FontId, w: f32) -> String {
    let wide = |s: &str| ui.painter().layout_no_wrap(s.into(), f.clone(), TEXT).size().x;
    if wide(s) <= w {
        return s.into();
    }
    let mut c: Vec<char> = s.chars().collect();
    while c.len() > 1 {
        c.pop();
        let t = format!("{}…", c.iter().collect::<String>().trim_end());
        if wide(&t) <= w {
            return t;
        }
    }
    "…".into()
}

/// Проявление от 0 до 1 при появлении на экране: быстро в начале, мягко в конце.
pub fn appear(ctx: &Context, id: Id, secs: f64) -> f32 {
    let (now, pass) = (ctx.input(|i| i.time), ctx.cumulative_pass_nr());
    let start = ctx.data_mut(|d| {
        let e = d.get_temp_mut_or(id, (now, pass));
        if pass > e.1 + 2 {
            e.0 = now;
        }
        e.1 = pass;
        e.0
    });
    let k = ((now - start) / secs).clamp(0.0, 1.0) as f32;
    if k < 1.0 {
        ctx.request_repaint();
    }
    1.0 - (1.0 - k).powi(3)
}

/// Кладёт содержимое на стекло. Размер узнаём после раскладки, поэтому место в очереди рисования
/// занимаем заранее.
pub fn on_glass<R>(ui: &mut Ui, kind: glass::Kind, radius: f32, pad: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = ui.ctx().layer_painter(ui.layer_id());
    let slot = p.add(Shape::Noop);
    let k = appear(ui.ctx(), ui.scope_id().with("glass"), 0.18);
    // На стекле поверхности элементов - это светлая плёнка, а не свой серый.
    let v = ui.visuals_mut();
    v.widgets.inactive.bg_fill = Color32::from_white_alpha(20);
    v.widgets.inactive.weak_bg_fill = Color32::from_white_alpha(20);
    for w in [&mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.bg_fill = Color32::from_white_alpha(38);
        w.weak_bg_fill = Color32::from_white_alpha(38);
    }
    v.extreme_bg_color = Color32::from_black_alpha(80);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_white_alpha(22));
    let r = add(ui);
    p.set(slot, glass::plate(ui.min_rect().expand(pad), radius, kind, k));
    r
}
/// Меню и выпадающие списки.
pub fn menu<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    on_glass(ui, glass::MENU, 14.0, 7.0, |ui| {
        let v = ui.visuals_mut();
        v.widgets.inactive.bg_fill = Color32::TRANSPARENT;
        v.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
        ui.spacing_mut().item_spacing.y = 2.0;
        add(ui)
    })
}
/// Рамка для окон на стекле.
pub fn sheet() -> Frame {
    Frame::new().inner_margin(Margin::same(24))
}

/// Подсказка: маленькая и непрозрачная, чтобы читалась поверх чего угодно.
pub trait Tip {
    fn tip(self, text: impl Into<String>) -> Response;
}
impl Tip for Response {
    fn tip(self, text: impl Into<String>) -> Response {
        let text = text.into();
        self.on_hover_ui(|ui| {
            let p = ui.ctx().layer_painter(ui.layer_id());
            let slot = p.add(Shape::Noop);
            ui.set_max_width(320.0);
            ui.label(RichText::new(text).size(13.0).color(TEXT));
            let r = ui.min_rect().expand2(vec2(8.0, 5.0));
            p.set(slot, Shape::Vec(vec![epaint::RectShape::filled(r, 8.0, c(0x303030)).into(), epaint::RectShape::stroke(r, 8.0, Stroke::new(1.0, c(0x474747)), StrokeKind::Inside).into()]))
        })
    }
}

/// Кнопка-значок. `on` подсвечивает включённое состояние.
pub fn icon_button(ui: &mut Ui, glyph: &str, size: f32, on: bool, enabled: bool, tip: &str) -> Response {
    let side = (size * 1.95).max(30.0);
    let (r, resp) = ui.allocate_exact_size(vec2(side, side), if enabled { Sense::click() } else { Sense::hover() });
    let k = ui.ctx().animate_bool_with_time(resp.id.with("h"), enabled && resp.hovered(), 0.12);
    let press = resp.is_pointer_button_down_on() as i32 as f32;
    if on {
        ui.painter().rect_filled(r, 8.0, ACCENT.gamma_multiply(0.20 + 0.08 * k));
    } else if k > 0.0 {
        ui.painter().rect_filled(r, 8.0, Color32::from_white_alpha((22.0 * k + 12.0 * press) as u8));
    }
    let col = if !enabled { FAINT.gamma_multiply(0.45) } else if on { mix(ACCENT, Color32::WHITE, 0.25) } else { mix(c(0xD0D0D0), Color32::WHITE, k) };
    ui.painter().text(r.center() + vec2(0.0, press * 0.5), Align2::CENTER_CENTER, glyph, icons(size), col);
    focus_ring(ui, &resp, r);
    resp.tip(tip)
}
fn focus_ring(ui: &Ui, resp: &Response, r: Rect) {
    if resp.has_focus() {
        ui.painter().rect_stroke(r, 6.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    }
}

/// Кнопка с подписью. Главная кнопка белая: на экране она одна.
pub fn text_button(ui: &mut Ui, glyph: &str, text: &str, primary: bool, enabled: bool) -> Response {
    let fg = if !enabled { FAINT.gamma_multiply(0.7) } else if primary { c(0x0D0D0D) } else { TEXT };
    let g = ui.painter().layout_no_wrap(text.into(), if primary { bold(14.0) } else { font(14.0) }, fg);
    let iw = if glyph.is_empty() { 0.0 } else { 22.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + iw + 28.0, 32.0), if enabled { Sense::click() } else { Sense::hover() });
    let k = ui.ctx().animate_bool_with_time(resp.id.with("h"), enabled && resp.hovered(), 0.12);
    let w = &ui.visuals().widgets;
    let bg = if primary && enabled { mix(Color32::WHITE, c(0xD4D4D4), k) } else if k > 0.5 { w.hovered.bg_fill } else { w.inactive.bg_fill };
    ui.painter().rect_filled(r, 16.0, bg);
    if iw > 0.0 {
        ui.painter().text(pos2(r.left() + 21.0, r.center().y), Align2::CENTER_CENTER, glyph, icons(14.0), fg);
    }
    ui.painter().galley(pos2(r.left() + 14.0 + iw, r.center().y - g.size().y / 2.0 - 1.0), g, fg);
    focus_ring(ui, &resp, r.expand(1.0));
    resp
}

/// Маленькая квадратная кнопка с буквой: М (заглушить) и С (соло).
pub fn letter(ui: &mut Ui, r: Rect, id: Id, text: &str, on: bool, color: Color32, tip: &str) -> Response {
    let resp = ui.interact(r, id, Sense::click());
    let bg = if on { color } else { Color32::from_white_alpha(if resp.hovered() { 34 } else { 16 }) };
    ui.painter().rect_filled(r, 4.0, bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, bold(12.0), if on { BG } else { MUTED });
    focus_ring(ui, &resp, r);
    resp.tip(tip)
}

/// Ползунок с подписью слева и значением справа.
pub fn slider(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>, title: &str, value: String, color: Color32) -> Response {
    let (r, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click_and_drag());
    let (a, b) = (*range.start(), *range.end());
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        *v = egui::remap_clamp(p.x, r.left() + 6.0..=r.right() - 6.0, a..=b);
        resp.mark_changed();
    }
    let p = ui.painter();
    p.text(pos2(r.left(), r.top() + 9.0), Align2::LEFT_CENTER, title, font(13.0), MUTED);
    p.text(pos2(r.right(), r.top() + 9.0), Align2::RIGHT_CENTER, value, font(13.0), TEXT);
    let y = r.bottom() - 9.0;
    let x = egui::remap(*v, a..=b, r.left() + 6.0..=r.right() - 6.0);
    p.rect_filled(Rect::from_x_y_ranges(r.x_range(), y - 2.0..=y + 2.0), 2.0, HOVER);
    p.rect_filled(Rect::from_x_y_ranges(r.left()..=x, y - 2.0..=y + 2.0), 2.0, color);
    p.circle_filled(pos2(x, y), if resp.hovered() || resp.dragged() { 7.0 } else { 6.0 }, Color32::WHITE);
    resp
}
