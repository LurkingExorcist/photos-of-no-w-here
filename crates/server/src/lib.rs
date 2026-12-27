mod archive;
mod import;
mod pictures;
mod store;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::StreamExt;
use subtle::ConstantTimeEq;
use tokio::io::AsyncWriteExt;
use tokio::sync::OwnedMutexGuard;
use tower_http::compression::CompressionLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use import::Status;
use store::{Map, Store};

/// Instagram splits exports into files of a few gigabytes.
const MAX_ARCHIVES: u64 = 30 << 30;

pub struct Config {
    pub data: PathBuf,
    pub web: PathBuf,
    pub password: String,
}

struct App {
    data: PathBuf,
    password: String,
    status: Mutex<Status>,
    /// Held while archives are being uploaded or imported, so the two never overlap.
    busy: Arc<tokio::sync::Mutex<()>>,
    wrong_password: tokio::sync::Mutex<()>,
}

type Shared = Arc<App>;

pub fn router(config: Config) -> anyhow::Result<Router> {
    Store::open(&config.data)?;
    // Whatever an earlier run left there will never be imported.
    import::clear(&config.data)?;
    let app = Arc::new(App {
        data: config.data.clone(),
        password: config.password,
        status: Mutex::default(),
        busy: Default::default(),
        wrong_password: Default::default(),
    });
    if import::is_outdated(&config.data)? {
        let app = app.clone();
        let busy = app.busy.clone().try_lock_owned()?;
        tokio::task::spawn_blocking(move || {
            let status = import::refresh(&app.data, &app.status);
            finish(&app, busy, status);
        });
    }
    let owner = Router::new()
        .route("/archives", post(upload).delete(discard))
        .route("/import", post(start_import).get(import_status))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_password));
    let files = |name: &str| ServeDir::new(config.data.join(name)).append_index_html_on_directories(false);
    let files = Router::new()
        .nest_service("/photos", files("photos"))
        .nest_service("/tiles", files("tiles"))
        .route_service("/upload", ServeFile::new(config.web.join("index.html")))
        .fallback_service(ServeDir::new(&config.web))
        .layer(SetResponseHeaderLayer::if_not_present(header::CACHE_CONTROL, cache_policy));
    Ok(Router::new()
        .route("/api/map", get(map))
        .route("/health", get(|| async { "ok" }))
        .nest("/api", owner)
        .layer(CompressionLayer::new())
        .merge(files)
        .with_state(app))
}

/// Every file gets a new name when it changes, except for the page that refers to them.
fn cache_policy(response: &Response) -> Option<HeaderValue> {
    let is_page =
        response.headers().get(header::CONTENT_TYPE).is_some_and(|t| t.as_bytes().starts_with(b"text/html"));
    let value = match response.status() {
        StatusCode::NOT_MODIFIED => return None,
        status if !status.is_success() => "no-store",
        _ if is_page => "no-cache",
        _ => "public, max-age=31536000, immutable",
    };
    Some(HeaderValue::from_static(value))
}

struct Failure(anyhow::Error);

impl<E: Into<anyhow::Error>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self(error.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        tracing::error!("{:#}", self.0);
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

async fn require_password(State(app): State<Shared>, request: Request, next: Next) -> Response {
    let given = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.as_bytes().strip_prefix(b"Bearer "))
        .unwrap_or_default();
    if bool::from(given.ct_eq(app.password.as_bytes())) {
        return next.run(request).await;
    }
    // One wrong guess per second for everyone together.
    let _turn = app.wrong_password.lock().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    (StatusCode::UNAUTHORIZED, "Неверный пароль").into_response()
}

async fn map(State(app): State<Shared>) -> Result<Json<Map>, Failure> {
    let data = app.data.clone();
    let cells = |n| import::cells(n).iter().map(|cell| (cell.x, cell.y)).collect();
    let map = tokio::task::spawn_blocking(move || Store::open(&data)?.map(import::LAYOUTS.len(), cells));
    Ok(Json(map.await??))
}

/// An unfinished upload. It is deleted when the connection breaks; after a successful upload the
/// file has another name and there is nothing to delete.
struct Partial(PathBuf);

impl Drop for Partial {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn upload(State(app): State<Shared>, body: Body) -> Result<Response, Failure> {
    let Ok(_busy) = app.busy.try_lock() else { return Ok(busy()) };
    let mut left = MAX_ARCHIVES;
    let waiting = import::incoming(&app.data)?;
    for path in &waiting {
        left = left.saturating_sub(tokio::fs::metadata(path).await?.len());
    }
    let part = Partial(app.data.join("incoming/upload.part"));
    let mut file = tokio::fs::File::create(&part.0).await?;
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk?;
        let Some(rest) = left.checked_sub(chunk.len() as u64) else {
            return Ok((StatusCode::PAYLOAD_TOO_LARGE, "Архив слишком большой").into_response());
        };
        left = rest;
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    tokio::fs::rename(&part.0, app.data.join(format!("incoming/{:03}.zip", waiting.len()))).await?;
    Ok(StatusCode::CREATED.into_response())
}

async fn discard(State(app): State<Shared>) -> Result<Response, Failure> {
    let Ok(_busy) = app.busy.try_lock() else { return Ok(busy()) };
    import::clear(&app.data)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn start_import(State(app): State<Shared>) -> Result<Response, Failure> {
    let Ok(busy_guard) = app.busy.clone().try_lock_owned() else { return Ok(busy()) };
    if import::incoming(&app.data)?.is_empty() {
        return Ok((StatusCode::BAD_REQUEST, "Сначала загрузите архив").into_response());
    }
    *app.status.lock().unwrap() = Status::Reading { done: 0, total: 0 };
    tokio::spawn(async move {
        let worker = app.clone();
        let work = tokio::task::spawn_blocking(move || import::run(&worker.data, &worker.status));
        let status = work.await.unwrap_or_else(|_| {
            let message = "Внутренняя ошибка при обработке архива".to_owned();
            Status::Failed { message }
        });
        finish(&app, busy_guard, status);
    });
    Ok(StatusCode::ACCEPTED.into_response())
}

/// Whoever sees the final status can upload the next archive right away, so `busy` is released
/// while the status is still locked.
fn finish(app: &App, busy: OwnedMutexGuard<()>, status: Status) {
    let mut shown = app.status.lock().unwrap_or_else(|e| e.into_inner());
    drop(busy);
    *shown = status;
}

async fn import_status(State(app): State<Shared>) -> Json<Status> {
    Json(app.status.lock().unwrap().clone())
}

fn busy() -> Response {
    (StatusCode::CONFLICT, "Сервер ещё занят прошлым архивом").into_response()
}
