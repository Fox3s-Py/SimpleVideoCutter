//! Вывод видео на экран. Кадр уходит в видеокарту как есть (YUV), перевод в RGB делает шейдер:
//! процессор на это не тратится, и цвета считаются точно.
use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use engine::ff;
use engine::video::Frame;
use std::sync::{Arc, Mutex};

const VERT: &str = "#version 330
uniform vec4 u;
out vec2 uv;
void main() {
    vec2 p = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    uv = mix(u.xy, u.zw, vec2(p.x, 1.0 - p.y));
    gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);
}";
const FRAG: &str = "#version 330
uniform sampler2D ty, tu, tv;
uniform mat3 m;
uniform vec3 off;
uniform float glow;
in vec2 uv;
out vec4 c;
vec3 soft(vec2 p) {
    vec3 s = vec3(0.0);
    float w = 0.0;
    for (int y = -2; y <= 2; y++) for (int x = -2; x <= 2; x++) {
        float k = exp(-float(x * x + y * y) / 3.0);
        vec2 q = clamp(p + vec2(x, y) * 0.055, 0.02, 0.98);
        s += k * vec3(textureLod(ty, q, 5.5).r, textureLod(tu, q, 4.5).r, textureLod(tv, q, 4.5).r);
        w += k;
    }
    return clamp(m * (s / w - off), 0.0, 1.0);
}
void main() {
    if (glow > 0.0) {
        vec2 e = smoothstep(0.0, 0.16, min(uv, 1.0 - uv));
        float a = glow * e.x * e.y;
        c = vec4(soft(uv) * a, a);
        return;
    }
    if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) { c = vec4(0.0, 0.0, 0.0, 1.0); return; }
    c = vec4(clamp(m * (vec3(texture(ty, uv).r, texture(tu, uv).r, texture(tv, uv).r) - off), 0.0, 1.0), 1.0);
}";

#[derive(Default)]
struct Gl {
    prog: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
    tex: [Option<glow::Texture>; 3],
    size: (i32, i32),
    /// Какой кадр уже загружен. Держим его живым, чтобы сравнение адресов было честным.
    shown: Option<Arc<ff::AvFrame>>,
    failed: bool,
}
#[derive(Default, Clone)]
pub struct Screen(Arc<Mutex<Gl>>);

impl Screen {
    /// `uv` - видимая часть кадра: `[x0, y0, x1, y1]`.
    pub fn paint(&self, f: Frame, uv: [f32; 4]) -> egui_glow::CallbackFn {
        self.draw(f, uv, 0.0)
    }
    /// Размытый отсвет кадра: им подсвечено место вокруг картинки.
    pub fn glow(&self, f: Frame, k: f32) -> egui_glow::CallbackFn {
        self.draw(f, [0.0, 0.0, 1.0, 1.0], k)
    }
    fn draw(&self, f: Frame, uv: [f32; 4], glow: f32) -> egui_glow::CallbackFn {
        let g = self.0.clone();
        egui_glow::CallbackFn::new(move |info, p| {
            let mut g = g.lock().unwrap();
            unsafe { g.draw(p.gl(), &f, uv, info.viewport_in_pixels().width_px, glow) }
        })
    }
}

impl Gl {
    unsafe fn init(&mut self, gl: &glow::Context) {
        unsafe {
            let Ok(p) = gl.create_program() else { return self.failed = true };
            for (k, src) in [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, FRAG)] {
                let Ok(s) = gl.create_shader(k) else { return self.failed = true };
                gl.shader_source(s, src);
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    eprintln!("шейдер: {}", gl.get_shader_info_log(s));
                    return self.failed = true;
                }
                gl.attach_shader(p, s);
            }
            gl.link_program(p);
            if !gl.get_program_link_status(p) {
                return self.failed = true;
            }
            self.prog = Some(p);
            self.vao = gl.create_vertex_array().ok();
            for t in &mut self.tex {
                *t = gl.create_texture().ok();
            }
        }
    }

    unsafe fn draw(&mut self, gl: &glow::Context, f: &Frame, uv: [f32; 4], width_px: i32, glow: f32) {
        unsafe {
            if self.prog.is_none() && !self.failed {
                self.init(gl);
            }
            let Some(p) = self.prog.filter(|_| !self.failed) else { return };
            let (w, h) = (f.av.w(), f.av.h());
            let fresh = self.shown.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &f.av));
            let small = glow > 0.0 || w as f32 * (uv[2] - uv[0]) > width_px as f32 * 2.0;
            for i in 0..3 {
                gl.active_texture(glow::TEXTURE0 + i as u32);
                gl.bind_texture(glow::TEXTURE_2D, self.tex[i]);
                let (pw, ph) = if i == 0 { (w, h) } else { ((w + 1) / 2, (h + 1) / 2) };
                if fresh {
                    let Some((data, stride)) = f.av.plane(i, ph as usize) else { continue };
                    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                    gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, stride as i32);
                    let px = glow::PixelUnpackData::Slice(Some(data));
                    if self.size != (w, h) {
                        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::R8 as i32, pw, ph, 0, glow::RED, glow::UNSIGNED_BYTE, px);
                    } else {
                        gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, pw, ph, glow::RED, glow::UNSIGNED_BYTE, px);
                    }
                    gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                    gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                    for k in [glow::TEXTURE_WRAP_S, glow::TEXTURE_WRAP_T] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, k, glow::CLAMP_TO_EDGE as i32);
                    }
                }
                // Сильное уменьшение (4K в маленьком окне) без уровней детализации рябит.
                if small {
                    gl.generate_mipmap(glow::TEXTURE_2D);
                }
                let min = if small { glow::LINEAR_MIPMAP_LINEAR } else { glow::LINEAR };
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, min as i32);
                // При большом увеличении видны честные пиксели.
                let zoomed = (width_px as f32) > w as f32 * (uv[2] - uv[0]) * 3.0;
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, if zoomed { glow::NEAREST } else { glow::LINEAR } as i32);
            }
            self.size = (w, h);
            self.shown = Some(f.av.clone());

            let (kr, kb) = match ff::matrix(f.av.colorspace(), h) {
                5 => (0.299f32, 0.114f32),
                9 => (0.2627, 0.0593),
                _ => (0.2126, 0.0722),
            };
            let kg = 1.0 - kr - kb;
            let full = ff::is_full(&f.av);
            let (sy, sc) = if full { (1.0, 1.0) } else { (255.0 / 219.0, 255.0 / 224.0) };
            let (rv, bu) = (2.0 * (1.0 - kr) * sc, 2.0 * (1.0 - kb) * sc);
            let (gu, gv) = (-bu * kb / kg, -rv * kr / kg);
            gl.use_program(Some(p));
            let at = |n: &str| gl.get_uniform_location(p, n);
            gl.uniform_matrix_3_f32_slice(at("m").as_ref(), false, &[sy, sy, sy, 0.0, gu, bu, rv, gv, 0.0]);
            gl.uniform_3_f32(at("off").as_ref(), if full { 0.0 } else { 16.0 / 255.0 }, 128.0 / 255.0, 128.0 / 255.0);
            gl.uniform_4_f32(at("u").as_ref(), uv[0], uv[1], uv[2], uv[3]);
            for (i, n) in ["ty", "tu", "tv"].iter().enumerate() {
                gl.uniform_1_i32(at(n).as_ref(), i as i32);
            }
            gl.uniform_1_f32(at("glow").as_ref(), glow);
            if glow > 0.0 {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
            } else {
                gl.disable(glow::BLEND);
            }
            gl.bind_vertex_array(self.vao);
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
            gl.bind_vertex_array(None);
            gl.enable(glow::BLEND);
            gl.active_texture(glow::TEXTURE0);
        }
    }
}
