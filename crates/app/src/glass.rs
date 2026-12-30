//! Стекло: настоящее преломление и размытие того, что уже нарисовано под поверхностью.
//!
//! Берём снимок экрана, размываем его цепочкой уменьшений и рисуем скруглённую плиту: в середине она
//! матовая, у края изгибает картинку, как линза, а по кромке ловит свет. Всё считает видеокарта,
//! и только в те кадры, когда окно и так перерисовывается.
use eframe::egui::*;
use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use std::sync::{Arc, Mutex};

/// Характер стекла. Чем крупнее поверхность, тем она толще и темнее.
#[derive(Clone, Copy)]
pub struct Kind {
    /// Ступени размытия, 1..=5.
    pub blur: usize,
    /// Ширина изогнутой кромки и сила преломления, в точках.
    pub edge: f32,
    pub bend: f32,
    /// Затемнение: без него белый текст на светлом кадре не прочитать.
    pub tint: [f32; 4],
    pub shadow: f32,
}
/// Парящий пульт: тонкое, видно, что под ним.
pub const CLEAR: Kind = Kind { blur: 3, edge: 16.0, bend: 26.0, tint: [0.11, 0.11, 0.11, 0.52], shadow: 0.35 };
/// Меню и списки.
pub const MENU: Kind = Kind { blur: 4, edge: 11.0, bend: 14.0, tint: [0.13, 0.13, 0.13, 0.74], shadow: 0.55 };
/// Большие окна.
pub const SHEET: Kind = Kind { blur: 5, edge: 20.0, bend: 30.0, tint: [0.12, 0.12, 0.12, 0.80], shadow: 0.70 };

const VERT: &str = "#version 330
out vec2 uv;
void main() { uv = vec2(gl_VertexID & 1, gl_VertexID >> 1); gl_Position = vec4(uv * 2.0 - 1.0, 0.0, 1.0); }";
// Двойной фильтр Кавасэ: широкое размытие за несколько дешёвых проходов.
const DOWN: &str = "#version 330
uniform sampler2D t; uniform vec2 px; in vec2 uv; out vec4 c;
void main() {
    vec3 s = texture(t, uv).rgb * 4.0;
    s += texture(t, uv + px * vec2(-1, -1)).rgb + texture(t, uv + px * vec2(1, -1)).rgb;
    s += texture(t, uv + px * vec2(-1, 1)).rgb + texture(t, uv + px * vec2(1, 1)).rgb;
    c = vec4(s / 8.0, 1.0);
}";
const UP: &str = "#version 330
uniform sampler2D t; uniform vec2 px; in vec2 uv; out vec4 c;
void main() {
    vec3 s = texture(t, uv + px * vec2(-2, 0)).rgb + texture(t, uv + px * vec2(2, 0)).rgb;
    s += texture(t, uv + px * vec2(0, -2)).rgb + texture(t, uv + px * vec2(0, 2)).rgb;
    s += 2.0 * (texture(t, uv + px * vec2(-1, 1)).rgb + texture(t, uv + px * vec2(1, 1)).rgb);
    s += 2.0 * (texture(t, uv + px * vec2(1, -1)).rgb + texture(t, uv + px * vec2(-1, -1)).rgb);
    c = vec4(s / 12.0, 1.0);
}";
const PLATE: &str = "#version 330
uniform sampler2D t;
uniform vec2 screen, mid, half_;
uniform float radius, edge, bend, alpha, shadow, ppp;
uniform vec4 tint;
out vec4 c;
float sd(vec2 p, vec2 b, float r) { vec2 q = abs(p) - b + r; return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r; }
float noise(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
void main() {
    vec2 p = gl_FragCoord.xy - mid;
    float d = sd(p, half_, radius);
    // Тень снаружи: сдвинута вниз и мягкая.
    float s = sd(p + vec2(0.0, 10.0 * ppp), half_, radius);
    float dark = shadow * alpha * exp(-max(s, 0.0) / (15.0 * ppp)) * smoothstep(-6.0, 0.0, s + 6.0);
    float cover = clamp(0.5 - d, 0.0, 1.0) * alpha;
    if (cover <= 0.0) { c = vec4(0.0, 0.0, 0.0, dark); return; }
    // Наклон поверхности: ноль в середине, круто у кромки.
    vec2 e = vec2(1.0, 0.0);
    vec2 n = normalize(vec2(sd(p + e.xy, half_, radius) - sd(p - e.xy, half_, radius), sd(p + e.yx, half_, radius) - sd(p - e.yx, half_, radius)) + 1e-5);
    float h = clamp(1.0 + d / edge, 0.0, 1.0);
    float lens = h * h * h;
    vec2 off = -n * lens * bend;
    // Лёгкое разложение цвета у самой кромки, как у настоящего стекла.
    vec3 col = vec3(texture(t, (gl_FragCoord.xy + off * 0.90) / screen).r, texture(t, (gl_FragCoord.xy + off) / screen).g, texture(t, (gl_FragCoord.xy + off * 1.10) / screen).b);
    float l = dot(col, vec3(0.2126, 0.7152, 0.0722));
    col = max(mix(vec3(l), col, 1.55), 0.0);
    col = mix(col, tint.rgb, tint.a * (1.0 - 0.28 * lens));
    // Свет сверху слева; напротив - отблеск, прошедший сквозь стекло.
    float g = dot(n, normalize(vec2(-0.55, 0.83)));
    float rim = smoothstep(1.7 * ppp, 0.2 * ppp, abs(d + 0.9 * ppp));
    col += rim * (0.07 + 0.34 * pow(max(g, 0.0), 1.6) + 0.17 * pow(max(-g, 0.0), 2.2));
    col += 0.035 * lens * max(g, 0.0) + 0.022 * smoothstep(-half_.y, half_.y, p.y);
    col += (noise(gl_FragCoord.xy) - 0.5) / 190.0;
    c = vec4(clamp(col, 0.0, 1.0) * cover, cover + dark * (1.0 - cover));
}";

const LEVELS: usize = 5;
#[derive(Default)]
struct Gl {
    ready: bool,
    failed: bool,
    progs: Vec<glow::Program>,
    vao: Option<glow::VertexArray>,
    shot: Option<glow::Texture>,
    chain: Vec<(glow::Texture, glow::Framebuffer, (i32, i32))>,
    size: (i32, i32),
}
static GLASS: std::sync::LazyLock<Arc<Mutex<Gl>>> = std::sync::LazyLock::new(Default::default);

/// Плита под содержимым. `alpha` - проявление при открытии.
pub fn plate(rect: Rect, radius: f32, k: Kind, alpha: f32) -> Shape {
    let f = egui_glow::CallbackFn::new(move |info, p| {
        let mut g = GLASS.lock().unwrap();
        unsafe { g.draw(p.gl(), &info, rect, radius, k, alpha) }
    });
    // Область шире самой плиты: вокруг ложится тень.
    Shape::Callback(PaintCallback { rect: rect.expand(56.0), callback: Arc::new(f) })
}

unsafe fn program(gl: &glow::Context, frag: &str) -> Option<glow::Program> {
    unsafe {
        let p = gl.create_program().ok()?;
        for (k, src) in [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, frag)] {
            let s = gl.create_shader(k).ok()?;
            gl.shader_source(s, src);
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                eprintln!("стекло: {}", gl.get_shader_info_log(s));
                return None;
            }
            gl.attach_shader(p, s);
        }
        gl.link_program(p);
        gl.get_program_link_status(p).then_some(p)
    }
}

impl Gl {
    unsafe fn init(&mut self, gl: &glow::Context) {
        self.ready = true;
        unsafe {
            self.progs = [DOWN, UP, PLATE].iter().filter_map(|f| program(gl, f)).collect();
            self.vao = gl.create_vertex_array().ok();
        }
        self.failed = self.progs.len() != 3 || self.vao.is_none();
    }
    unsafe fn texture(gl: &glow::Context, w: i32, h: i32) -> Option<glow::Texture> {
        unsafe {
            let t = gl.create_texture().ok()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
            }
            Some(t)
        }
    }
    unsafe fn resize(&mut self, gl: &glow::Context, w: i32, h: i32) {
        unsafe {
            if let Some(t) = self.shot.take() {
                gl.delete_texture(t);
            }
            for (t, f, _) in self.chain.drain(..) {
                gl.delete_texture(t);
                gl.delete_framebuffer(f);
            }
            self.shot = Self::texture(gl, w, h);
            for i in 1..=LEVELS {
                let (lw, lh) = ((w >> i).max(1), (h >> i).max(1));
                let (Some(t), Ok(f)) = (Self::texture(gl, lw, lh), gl.create_framebuffer()) else { return self.failed = true };
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t), 0);
                self.chain.push((t, f, (lw, lh)));
            }
            self.size = (w, h);
        }
    }

    unsafe fn draw(&mut self, gl: &glow::Context, info: &PaintCallbackInfo, rect: Rect, radius: f32, k: Kind, alpha: f32) {
        unsafe {
            if !self.ready {
                self.init(gl);
            }
            let (w, h) = (info.screen_size_px[0] as i32, info.screen_size_px[1] as i32);
            if self.failed || w == 0 || h == 0 {
                return;
            }
            let target = gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING);
            let mut vp = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut vp);
            gl.active_texture(glow::TEXTURE0);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::BLEND);
            gl.bind_vertex_array(self.vao);
            if self.size != (w, h) {
                self.resize(gl, w, h);
                gl.bind_framebuffer(glow::FRAMEBUFFER, target);
                if self.failed {
                    return;
                }
            }
            gl.bind_texture(glow::TEXTURE_2D, self.shot);
            gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, w, h);
            let n = k.blur.clamp(1, LEVELS);
            let pass = |prog: glow::Program, src: glow::Texture, src_px: (i32, i32), to: usize, spread: f32| {
                let (_, f, (tw, th)) = self.chain[to];
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
                gl.viewport(0, 0, tw, th);
                gl.use_program(Some(prog));
                gl.bind_texture(glow::TEXTURE_2D, Some(src));
                gl.uniform_1_i32(gl.get_uniform_location(prog, "t").as_ref(), 0);
                gl.uniform_2_f32(gl.get_uniform_location(prog, "px").as_ref(), spread / src_px.0 as f32, spread / src_px.1 as f32);
                gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            };
            pass(self.progs[0], self.shot.unwrap(), (w, h), 0, 1.0);
            for i in 1..n {
                pass(self.progs[0], self.chain[i - 1].0, self.chain[i - 1].2, i, 1.0);
            }
            for i in (1..n).rev() {
                pass(self.progs[1], self.chain[i].0, self.chain[i].2, i - 1, 0.5);
            }

            gl.bind_framebuffer(glow::FRAMEBUFFER, target);
            gl.viewport(vp[0], vp[1], vp[2], vp[3]);
            gl.enable(glow::SCISSOR_TEST);
            gl.enable(glow::BLEND);
            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            let (p, s) = (self.progs[2], info.pixels_per_point);
            gl.use_program(Some(p));
            gl.bind_texture(glow::TEXTURE_2D, Some(self.chain[0].0));
            let at = |n: &str| gl.get_uniform_location(p, n);
            gl.uniform_1_i32(at("t").as_ref(), 0);
            gl.uniform_2_f32(at("screen").as_ref(), w as f32, h as f32);
            gl.uniform_2_f32(at("mid").as_ref(), rect.center().x * s, h as f32 - rect.center().y * s);
            gl.uniform_2_f32(at("half_").as_ref(), rect.width() * s / 2.0, rect.height() * s / 2.0);
            let r = radius.min(rect.height() / 2.0).min(rect.width() / 2.0);
            for (n, v) in [("radius", r * s), ("edge", k.edge * s), ("bend", k.bend * s), ("alpha", alpha), ("shadow", k.shadow), ("ppp", s)] {
                gl.uniform_1_f32(at(n).as_ref(), v);
            }
            gl.uniform_4_f32(at("tint").as_ref(), k.tint[0], k.tint[1], k.tint[2], k.tint[3]);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_vertex_array(None);
        }
    }
}
