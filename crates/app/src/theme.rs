//! Цвета, шрифты и мелкие элементы управления. Все цвета программы собраны здесь.
use eframe::egui::{self, *};
use std::sync::Arc;

const fn c(h: u32) -> Color32 {
    Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8)
}
pub const BG: Color32 = c(0x101115);
pub const PANEL: Color32 = c(0x17191E);
pub const RAISED: Color32 = c(0x22252C);
pub const HOVER: Color32 = c(0x2C3039);
pub const LINE: Color32 = c(0x2A2D35);
pub const TEXT: Color32 = c(0xE6E8EC);
pub const MUTED: Color32 = c(0x949AA6);
pub const FAINT: Color32 = c(0x5D636F);
/// Главный цвет: указатель времени, выделение, основная кнопка.
pub const ACCENT: Color32 = c(0xFF7A3D);
pub const VIDEO: Color32 = c(0x34506E);
pub const RED: Color32 = c(0xF0524F);
pub const YELLOW: Color32 = c(0xE9B949);
pub const GREEN: Color32 = c(0x4CC38A);
/// У каждой звуковой дорожки свой цвет, одинаковый на линейке и в микшере.
pub fn track(i: usize) -> Color32 {
    [c(0x3FA7A0), c(0x9A84EC), c(0xD9A23E), c(0x5B9BE6), c(0xD96C9B), c(0x86B84C), c(0xC98553), c(0x7C8AA5)][i % 8]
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
    pub const DELETE: &str = "\u{E74D}";
    pub const CLOSE: &str = "\u{E711}";
    pub const CHECK: &str = "\u{E73E}";
    pub const FLAG: &str = "\u{E7C1}";
    pub const EXPORT: &str = "\u{EDE1}";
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
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.35;
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = 12.into();
        v.menu_corner_radius = 8.into();
        v.extreme_bg_color = BG;
        v.faint_bg_color = RAISED;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.45);
        v.selection.stroke = Stroke::new(1.0, TEXT);
        v.slider_trailing_fill = true;
        let w = &mut v.widgets;
        for (x, bg, fg) in [(&mut w.noninteractive, PANEL, TEXT), (&mut w.inactive, RAISED, TEXT), (&mut w.hovered, HOVER, Color32::WHITE), (&mut w.active, HOVER, Color32::WHITE), (&mut w.open, HOVER, TEXT)] {
            x.bg_fill = bg;
            x.weak_bg_fill = bg;
            x.bg_stroke = Stroke::NONE;
            x.fg_stroke = Stroke::new(1.0, fg);
            x.corner_radius = 6.into();
            x.expansion = 0.0;
        }
        w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        w.hovered.bg_stroke = Stroke::new(1.0, mix(LINE, TEXT, 0.15));
    });
}

/// Подложка окон поверх программы.
pub fn sheet() -> Frame {
    Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE)).corner_radius(12).inner_margin(Margin::same(22)).shadow(Shadow { offset: [0, 12], blur: 40, spread: 0, color: Color32::from_black_alpha(140) })
}

/// Кнопка-значок. `on` подсвечивает включённое состояние.
pub fn icon_button(ui: &mut Ui, glyph: &str, size: f32, on: bool, enabled: bool, tip: &str) -> Response {
    let side = size * 1.9;
    let (r, resp) = ui.allocate_exact_size(vec2(side, side.max(28.0)), if enabled { Sense::click() } else { Sense::hover() });
    if on {
        ui.painter().rect_filled(r, 6.0, ACCENT.gamma_multiply(0.22));
    } else if enabled && resp.hovered() {
        ui.painter().rect_filled(r, 6.0, if resp.is_pointer_button_down_on() { RAISED } else { HOVER });
    }
    let col = if !enabled { FAINT.gamma_multiply(0.6) } else if on { ACCENT } else if resp.hovered() { Color32::WHITE } else { TEXT };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, glyph, icons(size), col);
    focus_ring(ui, &resp, r);
    resp.on_hover_text(tip)
}
fn focus_ring(ui: &Ui, resp: &Response, r: Rect) {
    if resp.has_focus() {
        ui.painter().rect_stroke(r, 6.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
    }
}

/// Кнопка со значком и подписью.
pub fn text_button(ui: &mut Ui, glyph: &str, text: &str, primary: bool, enabled: bool) -> Response {
    let fg = if !enabled { FAINT } else if primary { c(0x1B0E06) } else { TEXT };
    let g = ui.painter().layout_no_wrap(text.into(), if primary { bold(14.0) } else { font(14.0) }, fg);
    let iw = if glyph.is_empty() { 0.0 } else { 23.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + iw + 24.0, 32.0), if enabled { Sense::click() } else { Sense::hover() });
    let bg = match (primary && enabled, enabled && resp.hovered()) {
        (true, false) => ACCENT,
        (true, true) => mix(ACCENT, Color32::WHITE, 0.15),
        (false, true) => HOVER,
        _ => RAISED,
    };
    ui.painter().rect_filled(r, 6.0, bg);
    if iw > 0.0 {
        ui.painter().text(pos2(r.left() + 20.0, r.center().y), Align2::CENTER_CENTER, glyph, icons(15.0), fg);
    }
    ui.painter().galley(pos2(r.left() + 12.0 + iw, r.center().y - g.size().y / 2.0 - 1.0), g, fg);
    focus_ring(ui, &resp, r);
    resp
}

/// Переключатель с подписью и пояснением.
pub fn toggle(ui: &mut Ui, on: &mut bool, title: &str, note: &str, color: Color32) -> Response {
    let h = if note.is_empty() { 30.0 } else { 42.0 };
    let (r, mut resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    if resp.hovered() {
        ui.painter().rect_filled(r.expand2(vec2(6.0, 0.0)), 6.0, RAISED);
    }
    let k = ui.ctx().animate_bool(resp.id, *on);
    let s = Rect::from_center_size(pos2(r.right() - 17.0, r.center().y), vec2(34.0, 18.0));
    ui.painter().rect_filled(s, 9.0, mix(c(0x3A3E48), color, k));
    ui.painter().circle_filled(pos2(egui::lerp(s.left() + 9.0..=s.right() - 9.0, k), s.center().y), 6.5, Color32::WHITE);
    let p = ui.painter().with_clip_rect(r.with_max_x(s.left() - 8.0));
    if note.is_empty() {
        p.text(r.left_center(), Align2::LEFT_CENTER, title, font(14.0), TEXT);
    } else {
        p.text(pos2(r.left(), r.top() + 13.0), Align2::LEFT_CENTER, title, font(14.0), TEXT);
        p.text(pos2(r.left(), r.top() + 30.0), Align2::LEFT_CENTER, note, font(12.0), MUTED);
    }
    focus_ring(ui, &resp, r);
    resp
}

/// Маленькая квадратная кнопка с буквой: М (заглушить) и С (соло).
pub fn letter(ui: &mut Ui, r: Rect, id: Id, text: &str, on: bool, color: Color32, tip: &str) -> Response {
    let resp = ui.interact(r, id, Sense::click());
    let bg = if on { color } else if resp.hovered() { HOVER } else { RAISED };
    ui.painter().rect_filled(r, 4.0, bg);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, text, bold(12.0), if on { BG } else { MUTED });
    focus_ring(ui, &resp, r);
    resp.on_hover_text(tip)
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
