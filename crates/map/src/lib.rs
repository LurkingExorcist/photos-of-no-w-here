mod camera;
mod draw;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use gloo_events::{EventListener, EventListenerOptions};
use gloo_timers::callback::Timeout;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};
use web_sys::{
    Blob, Event, HtmlCanvasElement, ImageBitmap, KeyboardEvent, PointerEvent, Response, WebGlTexture,
    WheelEvent,
};

use camera::{Bounds, Camera};
use draw::{Painter, SIDES, Shape, TileId};

/// Real pixels per photo above which the next zoom level is used.
const SWITCH: [f64; 2] = [44.0, 180.0];
/// A tile takes about 5 MB of video memory.
const MAX_TILES: usize = 60;
const MAX_LOADING: usize = 8;
const FADE: f64 = 180.0;
/// How long photos fly to their places in another layout.
const FLIGHT: f64 = 1100.0;
/// Moving further than this many pixels is a drag, not a click.
const CLICK: f64 = 6.0;

pub struct Hover {
    pub photo: usize,
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, PartialEq)]
pub struct Layout {
    /// Cell of every photo; callbacks get indexes into this list.
    pub cells: Rc<Vec<(i32, i32)>>,
    /// Tiles are loaded from `{tiles}/{level}/{x}_{y}.jpg`.
    pub tiles: String,
}

pub struct Config {
    pub layout: Layout,
    pub on_open: Box<dyn Fn(usize)>,
    pub on_hover: Box<dyn Fn(Option<Hover>)>,
}

/// A live map. Dropping it removes all event listeners.
pub struct PhotoMap {
    view: Rc<RefCell<View>>,
    _listeners: Vec<EventListener>,
}

enum Tile {
    Loading,
    Ready {
        texture: WebGlTexture,
        since: f64,
        used: u64,
    },
    /// Requested again after `retry_at`.
    Failed {
        tries: u32,
        retry_at: f64,
    },
}

/// A layout with everything loaded for it.
struct Layer {
    layout: Layout,
    at: HashMap<(i32, i32), usize>,
    shape: Option<Shape>,
    tiles: HashMap<TileId, Tile>,
}

impl Layer {
    fn new(layout: Layout, painter: Option<&Painter>) -> Self {
        let at = layout.cells.iter().enumerate().map(|(photo, &cell)| (cell, photo)).collect();
        let shape = painter.and_then(|painter| painter.shape(&layout.cells, &layout.cells).ok());
        Self { layout, at, shape, tiles: HashMap::new() }
    }

    /// Whether the least detailed level is complete, so that the layer has no holes.
    fn is_ready(&self) -> bool {
        let ready = |id| matches!(self.tiles.get(&id), Some(Tile::Ready { .. }));
        self.shape.as_ref().is_some_and(|shape| shape.tiles(0).all(ready))
    }

    fn needs(&self, id: TileId, now: f64) -> bool {
        match self.tiles.get(&id) {
            None => true,
            Some(Tile::Failed { retry_at, .. }) => now >= *retry_at,
            _ => false,
        }
    }

    fn delete(self, painter: Option<&Painter>) {
        let Some(painter) = painter else { return };
        for tile in self.tiles.values() {
            if let Tile::Ready { texture, .. } = tile {
                painter.delete(texture);
            }
        }
        if let Some(shape) = &self.shape {
            painter.delete_shape(shape);
        }
    }
}

struct View {
    me: Weak<RefCell<View>>,
    canvas: HtmlCanvasElement,
    painter: Option<Painter>,
    config: Rc<Config>,
    layer: Layer,
    /// The layer that photos are flying to, and when they took off.
    next: Option<(Layer, f64)>,
    /// Chosen during a flight, starts after landing.
    queued: Option<Layout>,
    bounds: Bounds,
    camera: Camera,
    /// False while the whole map is shown, so it keeps fitting after a resize.
    moved: bool,
    frame: u64,
    scheduled: Rc<Cell<bool>>,
    fingers: Vec<(i32, (f64, f64))>,
    travelled: f64,
    velocity: (f64, f64),
    last_move: f64,
    last_frame: f64,
    calm: bool,
}

impl PhotoMap {
    pub fn new(canvas: HtmlCanvasElement, config: Config) -> Result<Self, JsValue> {
        let painter = Painter::new(&canvas)?;
        let bounds = Bounds::of(&config.layout.cells);
        let calm = window()
            .match_media("(prefers-reduced-motion: reduce)")
            .ok()
            .flatten()
            .is_some_and(|query| query.matches());
        let view = Rc::new_cyclic(|me| {
            RefCell::new(View {
                me: me.clone(),
                camera: Camera::fit(&bounds, screen(&canvas)),
                canvas: canvas.clone(),
                layer: Layer::new(config.layout.clone(), Some(&painter)),
                next: None,
                queued: None,
                painter: Some(painter),
                config: Rc::new(config),
                bounds,
                moved: false,
                frame: 0,
                scheduled: Rc::default(),
                fingers: Vec::new(),
                travelled: 0.0,
                velocity: (0.0, 0.0),
                last_move: 0.0,
                last_frame: 0.0,
                calm,
            })
        });
        view.borrow().schedule();
        let listeners = listen(&canvas, &view);
        Ok(Self { view, _listeners: listeners })
    }

    /// Sends the photos to their places in another layout of the same island.
    pub fn show(&self, layout: Layout) {
        let mut view = self.view.borrow_mut();
        if view.next.is_some() {
            view.queued = Some(layout);
        } else {
            view.take_off(layout);
        }
    }

    pub fn show_all(&self) {
        let mut view = self.view.borrow_mut();
        view.moved = false;
        view.velocity = (0.0, 0.0);
        view.schedule();
    }
}

fn listen(canvas: &HtmlCanvasElement, view: &Rc<RefCell<View>>) -> Vec<EventListener> {
    let on = |name: &'static str, handler: fn(&mut View, &Event) -> Option<usize>| {
        let view = view.clone();
        EventListener::new_with_options(
            canvas,
            name,
            EventListenerOptions::enable_prevent_default(),
            move |event| {
                // The callback runs after the borrow ends, it may touch the map again.
                let opened = handler(&mut view.borrow_mut(), event);
                if let Some(photo) = opened {
                    let config = view.borrow().config.clone();
                    (config.on_open)(photo);
                }
            },
        )
    };
    let resized = {
        let view = view.clone();
        EventListener::new(&window(), "resize", move |_| view.borrow().schedule())
    };
    vec![
        resized,
        on("pointerdown", |v, e| v.press(e.unchecked_ref())),
        on("pointermove", |v, e| v.drag(e.unchecked_ref())),
        on("pointerup", |v, e| v.release(e.unchecked_ref())),
        on("pointercancel", |v, e| v.release(e.unchecked_ref())),
        // Not on pointerup: the click that follows a tap would land on the photo that just opened.
        on("click", |v, e| if v.travelled <= CLICK { v.photo_at(position(e.unchecked_ref())) } else { None }),
        on("pointerleave", |v, _| {
            (v.config.on_hover)(None);
            None
        }),
        on("wheel", |v, e| v.wheel(e.unchecked_ref())),
        on("keydown", |v, e| v.key(e.unchecked_ref())),
        on("webglcontextlost", |v, e| {
            e.prevent_default();
            v.painter = None;
            for layer in std::iter::once(&mut v.layer).chain(v.next.as_mut().map(|(next, _)| next)) {
                layer.shape = None;
                layer.tiles.clear();
            }
            None
        }),
        on("webglcontextrestored", |v, _| {
            v.painter = Painter::new(&v.canvas).ok();
            // A flight is not worth restoring, its photos are already in their places.
            let next = v.next.take().map(|(next, _)| next.layout);
            let layout = v.queued.take().or(next).unwrap_or_else(|| v.layer.layout.clone());
            v.layer = Layer::new(layout, v.painter.as_ref());
            v.schedule();
            None
        }),
    ]
}

impl View {
    fn press(&mut self, event: &PointerEvent) -> Option<usize> {
        // Ctrl+click opens the context menu on a Mac, and the release may never come.
        if event.button() != 0 || event.ctrl_key() {
            return None;
        }
        self.fingers.retain(|(id, _)| *id != event.pointer_id());
        let _ = self.canvas.set_pointer_capture(event.pointer_id());
        self.fingers.push((event.pointer_id(), position(event)));
        self.travelled = if self.fingers.len() == 1 { 0.0 } else { f64::INFINITY };
        self.velocity = (0.0, 0.0);
        (self.config.on_hover)(None);
        None
    }

    fn drag(&mut self, event: &PointerEvent) -> Option<usize> {
        let now = position(event);
        if event.buttons() == 0 {
            self.fingers.retain(|(id, _)| *id != event.pointer_id());
        }
        let Some(i) = self.fingers.iter().position(|(id, _)| *id == event.pointer_id()) else {
            let photo = self.photo_at(now);
            (self.config.on_hover)(photo.map(|photo| Hover { photo, x: now.0, y: now.1 }));
            return None;
        };
        let before = std::mem::replace(&mut self.fingers[i].1, now);
        let (dx, dy) = (now.0 - before.0, now.1 - before.1);
        if self.fingers.len() == 1 {
            self.travelled += dx.hypot(dy);
            if self.travelled > CLICK {
                self.camera.pan(dx, dy, &self.bounds);
                let time = event.time_stamp();
                let ms = (time - self.last_move).max(1.0);
                self.velocity = (dx / ms, dy / ms);
                self.moved = true;
            }
            self.last_move = event.time_stamp();
        } else {
            let other = self.fingers[usize::from(i == 0)].1;
            let spread = |p: (f64, f64)| (p.0 - other.0).hypot(p.1 - other.1).max(1.0);
            let middle = ((now.0 + other.0) / 2.0, (now.1 + other.1) / 2.0);
            self.camera.pan(dx / 2.0, dy / 2.0, &self.bounds);
            self.zoom(middle, spread(now) / spread(before));
        }
        self.schedule();
        None
    }

    fn release(&mut self, event: &PointerEvent) -> Option<usize> {
        let i = self.fingers.iter().position(|(id, _)| *id == event.pointer_id())?;
        self.fingers.remove(i);
        if !self.fingers.is_empty() {
            return None;
        }
        if self.calm || event.time_stamp() - self.last_move > 60.0 || !self.travelled.is_finite() {
            self.velocity = (0.0, 0.0);
        }
        self.last_frame = 0.0;
        self.schedule();
        None
    }

    fn wheel(&mut self, event: &WheelEvent) -> Option<usize> {
        event.prevent_default();
        let unit = if event.delta_mode() == WheelEvent::DOM_DELTA_PIXEL { 0.0016 } else { 0.05 };
        // Trackpad pinch comes as a wheel with Ctrl and small deltas.
        let speed = if event.ctrl_key() { unit * 5.0 } else { unit };
        self.zoom(position(event), (-event.delta_y() * speed).exp());
        None
    }

    fn key(&mut self, event: &KeyboardEvent) -> Option<usize> {
        let (w, h) = screen(&self.canvas);
        let step = w.min(h) / 5.0;
        match event.key().as_str() {
            "ArrowLeft" => self.camera.pan(step, 0.0, &self.bounds),
            "ArrowRight" => self.camera.pan(-step, 0.0, &self.bounds),
            "ArrowUp" => self.camera.pan(0.0, step, &self.bounds),
            "ArrowDown" => self.camera.pan(0.0, -step, &self.bounds),
            "+" | "=" => self.zoom((w / 2.0, h / 2.0), 1.4),
            "-" => self.zoom((w / 2.0, h / 2.0), 1.0 / 1.4),
            "Enter" => {
                // The keypress that follows would press the close button of the photo that just opened.
                event.prevent_default();
                return self.photo_at((w / 2.0, h / 2.0));
            }
            _ => return None,
        }
        event.prevent_default();
        self.moved = true;
        self.schedule();
        None
    }

    fn zoom(&mut self, at: (f64, f64), factor: f64) {
        self.camera.zoom_at(at, factor, screen(&self.canvas), &self.bounds);
        self.moved = true;
        self.velocity = (0.0, 0.0);
        self.schedule();
    }

    fn photo_at(&self, at: (f64, f64)) -> Option<usize> {
        let (x, y) = self.camera.to_map(at, screen(&self.canvas));
        let layer = self.next.as_ref().map_or(&self.layer, |(next, _)| next);
        layer.at.get(&(x.floor() as i32, y.floor() as i32)).copied()
    }

    fn schedule(&self) {
        if self.scheduled.replace(true) {
            return;
        }
        let (me, scheduled) = (self.me.clone(), self.scheduled.clone());
        let draw = Closure::once_into_js(move |now: f64| {
            scheduled.set(false);
            if let Some(view) = me.upgrade() {
                view.borrow_mut().draw(now);
            }
        });
        let _ = window().request_animation_frame(draw.unchecked_ref());
    }

    fn draw(&mut self, now: f64) {
        let size = screen(&self.canvas);
        let ratio = window().device_pixel_ratio();
        let pixels = ((size.0 * ratio).round() as u32, (size.1 * ratio).round() as u32);
        if (self.canvas.width(), self.canvas.height()) != pixels {
            self.canvas.set_width(pixels.0);
            self.canvas.set_height(pixels.1);
        }
        if size.0 < 1.0 || size.1 < 1.0 {
            return;
        }
        let mut again = self.glide(now);
        if !self.moved {
            self.camera = Camera::fit(&self.bounds, size);
        }
        self.land(now);
        let Some(painter) = &self.painter else { return };

        self.frame += 1;
        let density = self.camera.zoom * ratio;
        let target = SWITCH.iter().filter(|&&limit| density > limit).count();
        painter.begin(&self.camera, size, pixels);
        let mut wanted = Vec::new();
        if let Some((next, start)) = &self.next {
            let progress = if self.calm { 1.0 } else { ((now - start) / FLIGHT).clamp(0.0, 1.0) };
            again |= progress < 1.0;
            let eased = progress * progress * (3.0 - 2.0 * progress);
            if let Some(shape) = &self.layer.shape {
                // Photos come from everywhere, so all of them are drawn, but without details.
                for id in shape.tiles(0) {
                    if let Some(Tile::Ready { texture, .. }) = self.layer.tiles.get(&id) {
                        painter.tile(shape, id, texture, 1.0, eased as f32);
                    }
                }
            }
            if let Some(shape) = &next.shape {
                wanted.extend(shape.tiles(0).filter(|id| next.needs(*id, now)));
            }
        } else if let Some(shape) = &self.layer.shape {
            for level in 0..=target {
                for id in visible(&self.camera, size, level).filter(|id| shape.has(*id)) {
                    if let Some(Tile::Ready { texture, since, used }) = self.layer.tiles.get_mut(&id) {
                        *used = self.frame;
                        let opacity = if self.calm { 1.0 } else { ((now - *since) / FADE).clamp(0.0, 1.0) };
                        again |= opacity < 1.0;
                        painter.tile(shape, id, texture, opacity as f32, 0.0);
                    } else if level == target && level > 0 && self.layer.needs(id, now) {
                        // Levels in between are drawn only if they happen to be loaded.
                        wanted.push(id);
                    }
                }
            }
            // The least detailed level is needed as a whole for flights.
            wanted.extend(shape.tiles(0).filter(|id| self.layer.needs(*id, now)));
        }
        let loading = |layer: &Layer| layer.tiles.values().filter(|t| matches!(t, Tile::Loading)).count();
        let busy = loading(&self.layer) + self.next.as_ref().map_or(0, |(next, _)| loading(next));
        let from_centre = |id: &TileId| {
            let middle = |tile: i32| (tile as f64 + 0.5) * SIDES[id.level] as f64;
            (
                id.level != 0,
                ((middle(id.x) - self.camera.x).hypot(middle(id.y) - self.camera.y) * 16.0) as i64,
            )
        };
        wanted.sort_by_key(from_centre);
        for id in wanted.into_iter().take(MAX_LOADING.saturating_sub(busy)) {
            self.load(id);
        }
        self.forget();
        if again {
            self.schedule();
        }
    }

    fn take_off(&mut self, layout: Layout) {
        if layout == self.layer.layout {
            return;
        }
        if let Some(painter) = &self.painter {
            if let Some(shape) = self.layer.shape.take() {
                painter.delete_shape(&shape);
            }
            self.layer.shape = painter.shape(&self.layer.layout.cells, &layout.cells).ok();
        }
        let now = window().performance().map_or(0.0, |p| p.now());
        self.next = Some((Layer::new(layout, self.painter.as_ref()), now));
        (self.config.on_hover)(None);
        self.schedule();
    }

    /// Replaces the old layer when all photos have arrived and the new one can be drawn.
    fn land(&mut self, now: f64) {
        let arrived = self
            .next
            .as_ref()
            .is_some_and(|(next, start)| (self.calm || now - start >= FLIGHT) && next.is_ready());
        if let Some((next, _)) = self.next.take_if(|_| arrived) {
            std::mem::replace(&mut self.layer, next).delete(self.painter.as_ref());
            if let Some(layout) = self.queued.take() {
                self.take_off(layout);
            }
        }
    }

    /// Keeps moving after a flick, returns whether it still moves.
    fn glide(&mut self, now: f64) -> bool {
        let speed = self.velocity.0.hypot(self.velocity.1);
        if !self.fingers.is_empty() || speed < 0.02 {
            return false;
        }
        let ms = if self.last_frame == 0.0 { 16.0 } else { (now - self.last_frame).clamp(0.0, 50.0) };
        self.last_frame = now;
        self.camera.pan(self.velocity.0 * ms, self.velocity.1 * ms, &self.bounds);
        let slowdown = (-ms / 260.0).exp();
        self.velocity = (self.velocity.0 * slowdown, self.velocity.1 * slowdown);
        true
    }

    /// The layer that tiles are being loaded for.
    fn loading_layer(&mut self) -> &mut Layer {
        match &mut self.next {
            Some((next, _)) => next,
            None => &mut self.layer,
        }
    }

    fn load(&mut self, id: TileId) {
        let layer = self.loading_layer();
        let tries = match layer.tiles.insert(id, Tile::Loading) {
            Some(Tile::Failed { tries, .. }) => tries,
            _ => 0,
        };
        let tiles = layer.layout.tiles.clone();
        let me = self.me.clone();
        spawn_local(async move {
            let image = fetch_image(&format!("{tiles}/{}/{}_{}.jpg", id.level, id.x, id.y)).await;
            let Some(view) = me.upgrade() else { return };
            let view = &mut *view.borrow_mut();
            let mut layers = std::iter::once(&mut view.layer).chain(view.next.as_mut().map(|(next, _)| next));
            // The layout may have been left while the tile was on its way.
            let Some(layer) = layers.find(|layer| layer.layout.tiles == tiles) else { return };
            let Some(painter) = &view.painter else {
                // The video card was reset; the tile will be requested again when it is back.
                layer.tiles.remove(&id);
                return;
            };
            let texture = image.and_then(|image| {
                let texture = painter.upload(&image);
                image.close();
                texture
            });
            let now = window().performance().map_or(0.0, |p| p.now());
            let mut retry = None;
            let tile = match texture {
                Ok(texture) => Tile::Ready { texture, since: now, used: view.frame },
                Err(_) => {
                    let delay = 1000 * 2u32.pow(tries.min(5));
                    retry = Some(delay);
                    Tile::Failed { tries: tries + 1, retry_at: now + delay as f64 }
                }
            };
            if let Some(Tile::Ready { texture, .. }) = layer.tiles.insert(id, tile) {
                painter.delete(&texture);
            }
            if let Some(delay) = retry {
                view.wake_in(delay);
            }
            view.schedule();
        });
    }

    fn wake_in(&self, ms: u32) {
        let me = self.me.clone();
        Timeout::new(ms + 20, move || {
            if let Some(view) = me.upgrade() {
                view.borrow().schedule();
            }
        })
        .forget();
    }

    fn forget(&mut self) {
        let mut old: Vec<(u64, TileId)> = self
            .layer
            .tiles
            .iter()
            .filter_map(|(id, tile)| match tile {
                Tile::Ready { used, .. } if id.level > 0 => Some((*used, *id)),
                _ => None,
            })
            .collect();
        old.sort_unstable_by_key(|(used, _)| *used);
        for (used, id) in old.iter().take(old.len().saturating_sub(MAX_TILES)) {
            if *used == self.frame {
                break;
            }
            if let (Some(Tile::Ready { texture, .. }), Some(painter)) =
                (self.layer.tiles.remove(id), &self.painter)
            {
                painter.delete(&texture);
            }
        }
    }
}

fn visible(camera: &Camera, size: (f64, f64), level: usize) -> impl Iterator<Item = TileId> + use<> {
    let side = SIDES[level] as f64;
    let (left, top) = camera.to_map((0.0, 0.0), size);
    let (right, bottom) = camera.to_map(size, size);
    let range = move |from: f64, to: f64| (from / side).floor() as i32..=(to / side).floor() as i32;
    range(top, bottom).flat_map(move |y| range(left, right).map(move |x| TileId { level, x, y }))
}

async fn fetch_image(url: &str) -> Result<ImageBitmap, JsValue> {
    let response: Response = JsFuture::from(window().fetch_with_str(url)).await?.unchecked_into();
    if !response.ok() {
        return Err(response.status().into());
    }
    let blob: Blob = JsFuture::from(response.blob()?).await?.unchecked_into();
    // Decodes outside of the main thread.
    Ok(JsFuture::from(window().create_image_bitmap_with_blob(&blob)?).await?.unchecked_into())
}

fn position(event: &web_sys::MouseEvent) -> (f64, f64) {
    (event.offset_x() as f64, event.offset_y() as f64)
}

fn screen(canvas: &HtmlCanvasElement) -> (f64, f64) {
    (canvas.client_width() as f64, canvas.client_height() as f64)
}

fn window() -> web_sys::Window {
    web_sys::window().expect("runs in a browser window")
}
