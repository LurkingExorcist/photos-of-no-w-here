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
in vec2 cell;
uniform vec2 center, scale, origin;
uniform float side;
out vec2 uv;
void main() {
    vec2 corner = cell + vec2(gl_VertexID & 1, gl_VertexID >> 1);
    uv = (corner - origin) / side;
    gl_Position = vec4((corner - center) * scale, 0.0, 1.0);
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
    opacity: Option<WebGlUniformLocation>,
}

pub struct Painter {
    gl: Gl,
    program: WebGlProgram,
    uniforms: Uniforms,
    cells: WebGlBuffer,
    /// Which cells in the buffer belong to a tile: first and count.
    ranges: HashMap<TileId, (i32, i32)>,
}

impl Painter {
    pub fn new(canvas: &HtmlCanvasElement, cells: &[(i32, i32)]) -> Result<Self, JsValue> {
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

        let mut ranges = HashMap::new();
        let mut data = Vec::with_capacity(cells.len() * 2 * SIDES.len());
        for (level, side) in SIDES.into_iter().enumerate() {
            let tile = |&(x, y): &(i32, i32)| TileId { level, x: x.div_euclid(side), y: y.div_euclid(side) };
            let mut sorted = cells.to_vec();
            sorted.sort_by_key(|cell| (tile(cell).y, tile(cell).x));
            for group in sorted.chunk_by(|a, b| tile(a) == tile(b)) {
                ranges.insert(tile(&group[0]), ((data.len() / 2) as i32, group.len() as i32));
                data.extend(group.iter().flat_map(|&(x, y)| [x as f32, y as f32]));
            }
        }
        let buffer = gl.create_buffer().ok_or("WebGL недоступен")?;
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&buffer));
        gl.buffer_data_with_array_buffer_view(
            Gl::ARRAY_BUFFER,
            &Float32Array::from(&data[..]),
            Gl::STATIC_DRAW,
        );

        let find = |name| gl.get_uniform_location(&program, name);
        let uniforms = Uniforms {
            center: find("center"),
            scale: find("scale"),
            origin: find("origin"),
            side: find("side"),
            opacity: find("opacity"),
        };
        Ok(Self { gl, program, uniforms, cells: buffer, ranges })
    }

    pub fn has(&self, id: TileId) -> bool {
        self.ranges.contains_key(&id)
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
        gl.bind_buffer(Gl::ARRAY_BUFFER, Some(&self.cells));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_divisor(0, 1);
        gl.uniform2f(self.uniforms.center.as_ref(), camera.x as f32, camera.y as f32);
        let scale = |size: f64| (2.0 * camera.zoom / size) as f32;
        gl.uniform2f(self.uniforms.scale.as_ref(), scale(screen.0), -scale(screen.1));
    }

    pub fn tile(&self, id: TileId, texture: &WebGlTexture, opacity: f32) {
        let Some(&(first, count)) = self.ranges.get(&id) else { return };
        let (gl, side) = (&self.gl, SIDES[id.level]);
        gl.bind_texture(Gl::TEXTURE_2D, Some(texture));
        gl.vertex_attrib_pointer_with_i32(0, 2, Gl::FLOAT, false, 0, first * 8);
        gl.uniform2f(self.uniforms.origin.as_ref(), (id.x * side) as f32, (id.y * side) as f32);
        gl.uniform1f(self.uniforms.side.as_ref(), side as f32);
        gl.uniform1f(self.uniforms.opacity.as_ref(), opacity);
        gl.draw_arrays_instanced(Gl::TRIANGLE_STRIP, 0, 4, count);
    }
}
