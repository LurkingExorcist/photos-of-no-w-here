use std::cell::RefCell;
use std::rc::Rc;

use gloo_events::EventListener;
use gloo_net::http::{Request, RequestBuilder, Response};
use js_sys::{Date, Object, Promise, Reflect};
use map::Layout;
use serde::Deserialize;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{EventTarget, File, ProgressEvent, XmlHttpRequest};

const OFFLINE: &str = "Нет связи с сервером";

#[derive(Deserialize)]
struct RawAlbum {
    version: i64,
    cells: Vec<(i32, i32)>,
    photos: Vec<Photo>,
    layouts: Vec<Vec<usize>>,
}

#[derive(PartialEq)]
pub struct Album {
    pub photos: Vec<Photo>,
    /// From colour only to time first.
    pub layouts: Vec<Layout>,
}

#[derive(Deserialize, PartialEq)]
pub struct Photo {
    pub id: i64,
    pub taken_at: i64,
    pub title: String,
}

impl Photo {
    pub fn date(&self) -> String {
        let options = Object::new();
        for (key, value) in [("day", "numeric"), ("month", "long"), ("year", "numeric")] {
            let _ = Reflect::set(&options, &key.into(), &value.into());
        }
        let date = Date::new(&JsValue::from_f64(self.taken_at as f64 * 1000.0));
        date.to_locale_date_string("ru", &options).into()
    }
}

#[derive(Deserialize, Clone, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Import {
    Idle,
    Reading { done: usize, total: usize },
    Drawing { done: usize, total: usize },
    Done { added: usize, skipped: usize, total: usize },
    Failed { message: String },
}

pub async fn album() -> Result<Album, String> {
    let response = Request::get("/api/map").send().await.map_err(|_| OFFLINE)?;
    let raw: RawAlbum = response.json().await.map_err(|_| "Сервер прислал непонятный ответ")?;
    let layouts = raw.layouts.iter().enumerate().map(|(i, order)| {
        let mut cells = vec![(0, 0); raw.photos.len()];
        for (&photo, &cell) in order.iter().zip(&raw.cells) {
            cells[photo] = cell;
        }
        Layout { cells: Rc::new(cells), tiles: format!("/tiles/{}/{i}", raw.version) }
    });
    Ok(Album { layouts: layouts.collect(), photos: raw.photos })
}

/// Browsers throw on header values outside of Latin-1, and the server only accepts ASCII passwords.
fn authorization(password: &str) -> Result<String, String> {
    if password.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
        Ok(format!("Bearer {password}"))
    } else {
        Err("Неверный пароль".into())
    }
}

async fn send(request: RequestBuilder, password: &str) -> Result<Response, String> {
    let request = request.header("Authorization", &authorization(password)?);
    let response = request.send().await.map_err(|_| OFFLINE)?;
    if response.ok() { Ok(response) } else { Err(problem(response.status(), response.text().await.ok())) }
}

fn problem(status: u16, text: Option<String>) -> String {
    text.filter(|t| !t.is_empty()).unwrap_or_else(|| format!("Ошибка сервера: {status}"))
}

/// Forgets archives left from an interrupted upload; also checks the password before a long upload.
pub async fn discard(password: &str) -> Result<(), String> {
    send(Request::delete("/api/archives"), password).await.map(drop)
}

pub async fn start_import(password: &str) -> Result<(), String> {
    send(Request::post("/api/import"), password).await.map(drop)
}

pub async fn import_status(password: &str) -> Result<Import, String> {
    send(Request::get("/api/import"), password).await?.json().await.map_err(|e| e.to_string())
}

/// `fetch` cannot report upload progress, so this uses XMLHttpRequest.
pub async fn upload(file: &File, password: &str, progress: impl Fn(f64) + 'static) -> Result<(), String> {
    let failed = |_: JsValue| OFFLINE.to_owned();
    let xhr = XmlHttpRequest::new().map_err(failed)?;
    xhr.open("POST", "/api/archives").map_err(failed)?;
    xhr.set_request_header("Authorization", &authorization(password)?).map_err(failed)?;
    let upload: EventTarget = xhr.upload().map_err(failed)?.into();
    let _progress = EventListener::new(&upload, "progress", move |event| {
        progress(event.unchecked_ref::<ProgressEvent>().loaded());
    });
    let finished = Rc::new(RefCell::new(None));
    let promise = Promise::new(&mut |resolve, _| {
        *finished.borrow_mut() = Some(EventListener::once(&xhr, "loadend", move |_| {
            let _ = resolve.call0(&JsValue::NULL);
        }));
    });
    xhr.send_with_opt_blob(Some(file)).map_err(failed)?;
    JsFuture::from(promise).await.map_err(failed)?;
    match xhr.status().unwrap_or(0) {
        0 => Err(OFFLINE.into()),
        200..300 => Ok(()),
        status => Err(problem(status, xhr.response_text().ok().flatten())),
    }
}
