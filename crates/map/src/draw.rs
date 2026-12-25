use std::collections::HashMap;

use js_sys::Float32Array;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{
    HtmlCanvasElement, ImageBitmap, WebGl2RenderingContext as Gl, WebGlBuffer, WebGlProgram, WebGlTexture,
    WebGlUniformLocation,
};

use crate::camera::Camera;

/// Photos per tile side on each zoom level, the same as on the server.
pub const SIDES: [i32; 3] = [32, 8, 2];

const VERTEX: &str = "#version 300 es
in vec4 cells; // where the photo lies in the tile and where it is flying to
uniform vec2 center, scale, origin;
uniform float side, flight;
out vec2 uv;
void main() {
    vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1);
    uv = (cells.xy + corner - origin) / side;
    gl_Position = vec4((mix(cells.xy, cells.zw, flight) + corner - center) * scale, 0.0, 1.0);
}";

const FRAGMENT: &str = "#version 300 es
precision mediump float;
in highp vec2 uv;
uniform sampler2D tile;
uniform float opacity;
out vec4 color;
void main() { color = vec4(texture(tile, uv).rgb, 1.0) * opacity; }";

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TileId {
    pub level: usize,
    pub x: i32,
    pub y: i32,
}

struct Uniforms {
    center: Option<WebGlUniformLocation>,
    scale: Option<WebGlUniformLocation>,
    origin: Option<WebGlUniformLocation>,
    side: Option<WebGlUniformLocation>,
    flight: Option<WebGlUniformLocation>,
    opacity: Option<WebGlUniformLocation>,
}

pub struct Painter {
    gl: Gl,
    program: WebGlProgram,
    uniforms: Uniforms,
}

/// Cells of one layout on the video card, grouped by tiles.
pub struct Shape {
    buffer: WebGlBuffer,
    /// Which cells in the buffer belong to a tile: first and count.
    ranges: HashMap<TileId, (i32, i32)>,
}

impl Shape {
    pub fn has(&self, id: TileId) -> bool {
        self.ranges.contains_key(&id)
    }

    pub fn tiles(&self, level: usize) -> impl Iterator<Item = TileId> + '_ {
        self.ranges.keys().copied().filter(move |id| id.level == level)
    }
}

impl Painter {
    pub fn new(canvas: &HtmlCanvasElement) -> Result<Self, JsValue> {
        let gl: Gl = canvas.get_context("webgl2")?.ok_or("Браузер не поддерживает WebGL2")?.unchecked_into();
        let program = gl.create_program().ok_or("WebGL недоступен")?;
        for (kind, source) in [(Gl::VERTEX_SHADER, VERTEX), (Gl::FRAGMENT_SHADER, FRAGMENT)] {
            let shader = gl.create_shader(kind).ok_or("WebGL недоступен")?;
            gl.shader_source(&shader, source);
            gl.compile_shader(&shader);
            gl.attach_shader(&program, &shader);
        }
        gl.link_program(&program);
        if !gl.get_program_parameter(&program, Gl::LINK_STATUS).is_truthy() {
            return Err(gl.get_program_info_log(&program).unwrap_or_default().into());
        }

        let find = |name| gl.get_uniform_location(&program, name);
        let uniforms = Uniforms {
            center: find("center"),
            scale: find("scale"),
            origin: find("origin"),
            side: find("side"),
            flight: find("flight"),
            opacity: find("opacity"),
        };
        Ok(Self { gl, program, uniforms })
    }

    /// `cells` and `targets` are places of the same photos now and after a flight.
    pub fn shape(&self, cells: &[(i32, i32)], targets: &[(i32, i32)]) -> Result<Shape, JsValue> {
        let mut ranges = HashMap::new();
        let mut data = Vec::with_capacity(cells.len() * 4 * SIDES.len());
        for (level, side) in SIDES.into_iter().enumerate() {
            let tile = |photo: usize| {
                let (x, y) = cells[photo];
                TileId { level, x: x.div_euclid(side), y: y.div_euclid(side) }
            };
            let mut sorted: Vec<usize> = (0..cells.len()).collect();
            sorted.sort_by_key(|&photo| (tile(photo).y, tile(photo).x));
            for group in sorted.chunk_by(|&a, &b| tile(a) == tile(b)) {
                ranges.insert(tile(group[0]), ((data.len() / 4) as i32, group.len() as i32));
                for &photo in group {
                    let (from, to) = (cells[photo], targets[photo]);
                    data.extend([from.0 as f32, from.1 as f32, to.0 as f32, to.1 as f32]);
                }
            }
        }
        let gl = &self.gl;
        let buffer = gl.create_buffer().ok_or("WebGL недоступен")?;
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&buffer));
        gl.buffer_data_with_array_buffer_view(
            Gl::ARRAY_BUFFER,
            &Float32Array::from(&data[..]),
            Gl::STATIC_DRAW,
        );
        Ok(Shape { buffer, ranges })
    }

    pub fn delete_shape(&self, shape: &Shape) {
        self.gl.delete_buffer(Some(&shape.buffer));
    }

    pub fn upload(&self, image: &ImageBitmap) -> Result<WebGlTexture, JsValue> {
        let gl = &self.gl;
        let texture = gl.create_texture().ok_or("WebGL недоступен")?;
        gl.bind_texture(Gl::TEXTURE_2D, Some(&texture));
        gl.tex_image_2d_with_u32_and_u32_and_image_bitmap(
            Gl::TEXTURE_2D,
            0,
            Gl::RGB8 as i32,
            Gl::RGB,
            Gl::UNSIGNED_BYTE,
            image,
        )?;
        gl.generate_mipmap(Gl::TEXTURE_2D);
        for (name, value) in [
            (Gl::TEXTURE_MIN_FILTER, Gl::LINEAR_MIPMAP_LINEAR),
            (Gl::TEXTURE_WRAP_S, Gl::CLAMP_TO_EDGE),
            (Gl::TEXTURE_WRAP_T, Gl::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameteri(Gl::TEXTURE_2D, name, value as i32);
        }
        Ok(texture)
    }

    pub fn delete(&self, texture: &WebGlTexture) {
        self.gl.delete_texture(Some(texture));
    }

    pub fn begin(&self, camera: &Camera, screen: (f64, f64), pixels: (u32, u32)) {
        let gl = &self.gl;
        gl.viewport(0, 0, pixels.0 as i32, pixels.1 as i32);
        gl.clear_color(0.0, 0.0, 0.0, 0.0);
        gl.clear(Gl::COLOR_BUFFER_BIT);
        gl.enable(Gl::BLEND);
        gl.blend_func(Gl::ONE, Gl::ONE_MINUS_SRC_ALPHA);
        gl.use_program(Some(&self.program));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_divisor(0, 1);
        gl.uniform2f(self.uniforms.center.as_ref(), camera.x as f32, camera.y as f32);
        let scale = |size: f64| (2.0 * camera.zoom / size) as f32;
        gl.uniform2f(self.uniforms.scale.as_ref(), scale(screen.0), -scale(screen.1));
    }

    /// `flight` is the finished share of the way to the target cells.
    pub fn tile(&self, shape: &Shape, id: TileId, texture: &WebGlTexture, opacity: f32, flight: f32) {
        let Some(&(first, count)) = shape.ranges.get(&id) else { return };
        let (gl, side) = (&self.gl, SIDES[id.level]);
        gl.bind_texture(Gl::TEXTURE_2D, Some(texture));
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&shape.buffer));
        gl.vertex_attrib_pointer_with_i32(0, 4, Gl::FLOAT, false, 0, first * 16);
        gl.uniform1f(self.uniforms.flight.as_ref(), flight);
        gl.uniform2f(self.uniforms.origin.as_ref(), (id.x * side) as f32, (id.y * side) as f32);
        gl.uniform1f(self.uniforms.side.as_ref(), side as f32);
        gl.uniform1f(self.uniforms.opacity.as_ref(), opacity);
        gl.draw_arrays_instanced(Gl::TRIANGLE_STRIP, 0, 4, count);
    }
}
