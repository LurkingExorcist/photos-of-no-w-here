mod api;
mod photo;
mod upload;

use std::rc::Rc;

use map::{Config, Hover, PhotoMap};
use web_sys::{HtmlCanvasElement, HtmlInputElement};
use yew::platform::spawn_local;
use yew::prelude::*;

use api::Album;
use photo::PhotoView;
use upload::Upload;

fn main() {
    yew::Renderer::<App>::new().render();
}

/// The page is chosen once: links between pages load them anew.
#[component]
fn App() -> Html {
    let path = web_sys::window().and_then(|window| window.location().pathname().ok()).unwrap_or_default();
    if path.trim_end_matches('/') == "/upload" {
        html! { <Upload /> }
    } else {
        html! { <MapPage /> }
    }
}

/// The balance of colour and time that the map opens with.
const DEFAULT_LAYOUT: usize = 2;

#[component]
fn MapPage() -> Html {
    let album = use_state(|| None::<Result<Rc<Album>, String>>);
    let opened = use_state(|| None::<usize>);
    let hovered = use_state(|| None::<Hover>);
    let layout = use_state(|| DEFAULT_LAYOUT);
    let error = use_state(|| None::<String>);
    let canvas = use_node_ref();
    let live = use_mut_ref(|| None::<PhotoMap>);

    use_effect_with((), {
        let album = album.clone();
        move |()| spawn_local(async move { album.set(Some(api::album().await.map(Rc::new))) })
    });

    let ready = album.as_ref().and_then(|a| a.as_ref().ok()).cloned();
    use_effect_with(ready.clone(), {
        let (canvas, live) = (canvas.clone(), live.clone());
        let (opened, hovered, error) = (opened.clone(), hovered.clone(), error.clone());
        move |album| {
            *live.borrow_mut() = None;
            if let Some(album) = album.as_ref().filter(|album| !album.photos.is_empty()) {
                let config = Config {
                    layout: album.layouts[DEFAULT_LAYOUT].clone(),
                    on_open: Box::new(move |photo| opened.set(Some(photo))),
                    on_hover: Box::new(move |hover| hovered.set(hover)),
                };
                let canvas = canvas.cast::<HtmlCanvasElement>().expect("canvas is rendered");
                match PhotoMap::new(canvas, config) {
                    Ok(map) => *live.borrow_mut() = Some(map),
                    Err(e) => error.set(Some(e.as_string().unwrap_or("Не удалось нарисовать карту".into()))),
                }
            }
            move || *live.borrow_mut() = None
        }
    });

    let choose_layout = {
        let (live, ready, layout) = (live.clone(), ready.clone(), layout.clone());
        Callback::from(move |event: InputEvent| {
            let chosen = event.target_unchecked_into::<HtmlInputElement>().value_as_number() as usize;
            if let (Some(map), Some(album)) = (live.borrow().as_ref(), &ready) {
                map.show(album.layouts[chosen].clone());
            }
            layout.set(chosen);
        })
    };
    let show_all = move |_| {
        if let Some(map) = live.borrow().as_ref() {
            map.show_all();
        }
    };
    let note = match (&*error, &*album) {
        (Some(error), _) | (_, Some(Err(error))) => error.clone(),
        (_, None) => "Загружаю карту…".into(),
        (_, Some(Ok(album))) if album.photos.is_empty() => "Карта пока пустая или обновляется".into(),
        _ => String::new(),
    };
    let hint = ready.as_ref().zip(hovered.as_ref()).and_then(|(album, hover)| {
        let right_side = hover.x > web_sys::window()?.inner_width().ok()?.as_f64()? - 170.0;
        let style = format!("left: {}px; top: {}px", hover.x, hover.y);
        let date = album.photos.get(hover.photo)?.date();
        Some(html! { <div class={classes!("hint", right_side.then_some("left"))} {style}>{ date }</div> })
    });
    let last_layout = ready.as_ref().map_or(0, |album| album.layouts.len().saturating_sub(1));
    let view = ready.zip(*opened).map(|(album, index)| {
        let on_move = {
            let opened = opened.clone();
            Callback::from(move |index| opened.set(Some(index)))
        };
        let on_close = Callback::from(move |()| opened.set(None));
        html! { <PhotoView {album} {index} layout={*layout} {on_move} {on_close} /> }
    });
    // Yew matches siblings from the end: anything optional next to the canvas would recreate it.
    html! {
        <>
            <canvas ref={canvas} tabindex="0" aria-label="Карта фотографий. Стрелки двигают, плюс и минус меняют масштаб, Enter открывает фото в центре." />
            <div>
                <div class="note" role="status">{ note }</div>
                { hint }
                if last_layout > 0 {
                    <div class="bar">
                        <label for="balance">{ "Цвет" }</label>
                        <input id="balance" type="range" min="0" max={last_layout.to_string()} step="1"
                            value={layout.to_string()} oninput={choose_layout}
                            aria-label="Что важнее для соседства: цвет или время" />
                        <label for="balance">{ "Время" }</label>
                        <button onclick={show_all}>{ "Вся карта" }</button>
                    </div>
                }
                { view }
            </div>
        </>
    }
}
