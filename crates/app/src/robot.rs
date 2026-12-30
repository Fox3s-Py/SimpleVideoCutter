//! Управление по сценарию для проверок: те же события, что от настоящих мыши и клавиатуры.
//! Команды по одной в строке: wait, move, click, rclick, dclick, down, up, key, text, scroll, shot, state, drop, quit.
use crate::app::App;
use eframe::egui::*;
use engine::time::to_secs;
use std::time::{Duration, Instant};

pub struct Robot {
    lines: Vec<String>,
    i: usize,
    until: Instant,
    pos: Pos2,
    queue: Vec<Vec<Event>>,
    mods: Modifiers,
}
impl Robot {
    pub fn from_env() -> Option<Self> {
        let s = std::fs::read_to_string(std::env::var_os("VC_SCRIPT")?).ok()?;
        Some(Robot { lines: s.lines().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect(), i: 0, until: Instant::now() + Duration::from_millis(600), pos: Pos2::ZERO, queue: vec![], mods: Modifiers::NONE })
    }
    fn btn(&self, b: PointerButton, pressed: bool) -> Event {
        Event::PointerButton { pos: self.pos, button: b, pressed, modifiers: self.mods }
    }
    pub fn drive(&mut self, ctx: &Context, raw: &mut RawInput, app: &mut App) {
        ctx.request_repaint();
        // Настоящая мышь не должна вмешиваться в проверку.
        raw.events.retain(|e| matches!(e, Event::WindowFocused(_)));
        raw.focused = true;
        raw.events.push(Event::ModifiersChanged(self.mods));
        if !self.queue.is_empty() {
            raw.events.extend(self.queue.remove(0));
            return;
        }
        self.mods = Modifiers::NONE;
        raw.events.push(Event::ModifiersChanged(self.mods));
        if Instant::now() < self.until {
            return;
        }
        let Some(l) = self.lines.get(self.i).cloned() else { return };
        self.i += 1;
        let a: Vec<&str> = l.split_whitespace().collect();
        let n = |k: usize| a.get(k).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
        let mods = |s: &str| Modifiers { alt: s.contains("alt"), ctrl: s.contains("ctrl"), command: s.contains("ctrl"), shift: s.contains("shift"), ..Default::default() };
        let last = a.last().copied().unwrap_or("").to_owned();
        let hold = mods(&last);
        match a[0] {
            "wait" => self.until = Instant::now() + Duration::from_millis(n(1) as u64),
            "move" => {
                self.pos = pos2(n(1), n(2));
                self.queue.push(vec![Event::PointerMoved(self.pos)]);
                self.queue.push(vec![]);
            }
            "click" | "rclick" | "dclick" => {
                self.mods = hold;
                self.pos = pos2(n(1), n(2));
                let b = if a[0] == "rclick" { PointerButton::Secondary } else { PointerButton::Primary };
                self.queue.push(vec![Event::PointerMoved(self.pos)]);
                for _ in 0..if a[0] == "dclick" { 2 } else { 1 } {
                    self.queue.push(vec![self.btn(b, true)]);
                    self.queue.push(vec![self.btn(b, false)]);
                }
                self.queue.push(vec![]);
            }
            "drag" => {
                self.mods = hold;
                let (p, q) = (pos2(n(1), n(2)), pos2(n(3), n(4)));
                self.pos = p;
                self.queue.push(vec![Event::PointerMoved(p)]);
                self.queue.push(vec![self.btn(PointerButton::Primary, true)]);
                for k in 1..=12 {
                    self.pos = p + (q - p) * k as f32 / 12.0;
                    self.queue.push(vec![Event::PointerMoved(self.pos)]);
                }
                self.queue.push(vec![]);
                self.queue.push(vec![self.btn(PointerButton::Primary, false)]);
                self.queue.push(vec![]);
            }
            "key" => {
                let name = a[1].rsplit('+').next().unwrap();
                self.mods = mods(&a[1].to_lowercase());
                let key = Key::from_name(name).unwrap_or_else(|| panic!("нет клавиши {name}"));
                for _ in 0..(n(2) as usize).max(1) {
                    for pressed in [true, false] {
                        self.queue.push(vec![Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: self.mods }]);
                    }
                }
            }
            "text" => self.queue.push(vec![Event::Text(l[5..].to_owned())]),
            "scroll" => {
                self.mods = hold;
                self.pos = pos2(n(1), n(2));
                self.queue.push(vec![Event::PointerMoved(self.pos)]);
                self.queue.push(vec![Event::MouseWheel { unit: MouseWheelUnit::Line, delta: vec2(0.0, n(3)), modifiers: self.mods, phase: TouchPhase::Move, source: MouseWheelSource::Wheel }]);
                for _ in 0..12 {
                    self.queue.push(vec![]);
                }
            }
            "scale" => ctx.set_zoom_factor(n(1)),
            "drop" => app.open_files(vec![l[5..].into()], None),
            "shot" => {
                let path = l[5..].to_owned();
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(ScreenshotCallback::new(move |img| {
                    let mut b = format!("P6\n{} {}\n255\n", img.resolution()[0], img.resolution()[1]).into_bytes();
                    b.extend(img.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]));
                    let _ = std::fs::write(path, b);
                })));
                self.until = Instant::now() + Duration::from_millis(150);
            }
            "state" => {
                let v: Vec<_> = app.tl.video.iter().map(|c| format!("{:.3}+{:.3}@{:.3}", to_secs(c.start), to_secs(c.dur), to_secs(c.src))).collect();
                let s: Vec<_> = app.tl.tracks.iter().map(|t| format!("{} кл. {:.1} дБ{}{}", t.clips.len(), t.gain, if t.mute { " M" } else { "" }, if t.fx.denoise { " шум" } else { "" })).collect();
                let line = format!("{}: провал звука {:.0} мс, t={:.3} скорость={} выделено={} показано={} видео=[{}] звук={s:?} длина={:.3}\n", l, app.player.missed() * 1e3, to_secs(app.player.time()), app.player.speed(), app.sel.len(), std::mem::take(&mut app.frames_seen).len(), v.join(", "), to_secs(app.tl.dur()));
                use std::io::Write;
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(std::env::var("VC_LOG").unwrap_or("robot.log".into())) {
                    let _ = f.write_all(line.as_bytes());
                }
            }
            "quit" => ctx.send_viewport_cmd(ViewportCommand::Close),
            x => panic!("нет команды {x}"),
        }
    }
}
