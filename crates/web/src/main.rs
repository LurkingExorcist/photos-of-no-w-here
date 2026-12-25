mod api;
mod photo;
mod upload;

use std::rc::Rc;

use map::{Config, Hover, PhotoMap};
use web_sys::HtmlCanvasElement;
use yew::platform::spawn_local;
use yew::prelude::*;

use api::Album;
use photo::PhotoView;
use upload::Upload;

fn main() {
    yew::Renderer::<App>::new().render();
}

#[component]
fn App() -> Html {
    let album = use_state(|| None::<Result<Rc<Album>, String>>);
    let opened = use_state(|| None::<usize>);
    let hovered = use_state(|| None::<Hover>);
    let uploading = use_state(|| false);
    let error = use_state(|| None::<String>);
    let canvas = use_node_ref();
    let live = use_mut_ref(|| None::<PhotoMap>);

    let refresh = {
        let album = album.clone();
        use_callback((), move |(), ()| {
            let album = album.clone();
            spawn_local(async move { album.set(Some(api::album().await.map(Rc::new))) });
        })
    };
    use_effect_with((), {
        let refresh = refresh.clone();
        move |()| refresh.emit(())
    });

    let ready = album.as_ref().and_then(|a| a.as_ref().ok()).cloned();
    use_effect_with(ready.clone(), {
        let (canvas, live) = (canvas.clone(), live.clone());
        let (opened, hovered, error) = (opened.clone(), hovered.clone(), error.clone());
        move |album| {
            *live.borrow_mut() = None;
            if let Some(album) = album.as_ref().filter(|album| !album.photos.is_empty()) {
                let config = Config {
                    cells: album.photos.iter().map(|p| (p.x, p.y)).collect(),
                    tiles: format!("/tiles/{}", album.version),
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

    let show_all = move |_| {
        if let Some(map) = live.borrow().as_ref() {
            map.show_all();
        }
    };
    let note = match (&*error, &*album) {
        (Some(error), _) | (_, Some(Err(error))) => error.clone(),
        (_, None) => "Загружаю карту…".into(),
        (_, Some(Ok(album))) if album.photos.is_empty() => "Карта пока пустая".into(),
        _ => String::new(),
    };
    let hint = ready.as_ref().zip(hovered.as_ref()).and_then(|(album, hover)| {
        let right_side = hover.x > web_sys::window()?.inner_width().ok()?.as_f64()? - 170.0;
        let style = format!("left: {}px; top: {}px", hover.x, hover.y);
        let date = album.photos.get(hover.photo)?.date();
        Some(html! { <div class={classes!("hint", right_side.then_some("left"))} {style}>{ date }</div> })
    });
    let view = ready.zip(*opened).map(|(album, index)| {
        let on_move = {
            let opened = opened.clone();
            Callback::from(move |index| opened.set(Some(index)))
        };
        let on_close = Callback::from(move |()| opened.set(None));
        html! { <PhotoView {album} {index} {on_move} {on_close} /> }
    });
    let toggle_upload = |open: bool| {
        let uploading = uploading.clone();
        Callback::from(move |()| uploading.set(open))
    };

    // Yew matches siblings from the end: anything optional next to the canvas would recreate it.
    html! {
        <>
            <canvas ref={canvas} tabindex="0" aria-label="Карта фотографий. Стрелки двигают, плюс и минус меняют масштаб, Enter открывает фото в центре." />
            <div>
                <div class="note" role="status">{ note }</div>
                { hint }
                <div class="corner">
                    <button onclick={show_all}>{ "Вся карта" }</button>
                    <button onclick={toggle_upload(true).reform(|_: MouseEvent| ())}>{ "Загрузить архив" }</button>
                </div>
                { view }
                if *uploading {
                    <Upload on_close={toggle_upload(false)} on_done={refresh} />
                }
            </div>
        </>
    }
}
