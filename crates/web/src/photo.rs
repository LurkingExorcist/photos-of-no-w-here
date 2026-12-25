use std::rc::Rc;

use web_sys::HtmlDialogElement;
use yew::prelude::*;

use crate::api::Album;

#[derive(Properties, PartialEq)]
pub struct Props {
    pub album: Rc<Album>,
    pub index: usize,
    pub on_move: Callback<usize>,
    pub on_close: Callback<()>,
}

/// One photo on the whole screen. Arrow keys walk to its neighbours on the map.
#[component]
pub fn PhotoView(props: &Props) -> Html {
    let dialog = use_node_ref();
    use_effect_with((), {
        let dialog = dialog.clone();
        move |()| {
            let _ = dialog.cast::<HtmlDialogElement>().expect("dialog is rendered").show_modal();
        }
    });
    let Some(photo) = props.album.photos.get(props.index) else { return html! {} };

    let onkeydown = {
        let (album, on_move, (x, y)) = (props.album.clone(), props.on_move.clone(), (photo.x, photo.y));
        move |event: KeyboardEvent| {
            let (dx, dy) = match event.key().as_str() {
                "ArrowLeft" => (-1, 0),
                "ArrowRight" => (1, 0),
                "ArrowUp" => (0, -1),
                "ArrowDown" => (0, 1),
                _ => return,
            };
            event.prevent_default();
            if let Some(next) = album.photos.iter().position(|p| (p.x, p.y) == (x + dx, y + dy)) {
                on_move.emit(next);
            }
        }
    };
    let onclose = props.on_close.reform(|_: Event| ());
    let close = props.on_close.reform(|_: MouseEvent| ());
    let alt = if photo.title.is_empty() { "Фотография".to_owned() } else { photo.title.clone() };
    html! {
        <dialog ref={dialog} class="photo" aria-label="Фотография" {onclose} {onkeydown}>
            <img key={photo.id} src={format!("/photos/{}.jpg", photo.id)} {alt} onclick={close.clone()} />
            <div class="about"><time>{ photo.date() }</time>{ &photo.title }</div>
            <button class="close" onclick={close}>{ "Закрыть" }</button>
        </dialog>
    }
}
