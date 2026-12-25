use gloo_timers::future::TimeoutFuture;
use web_sys::{File, HtmlDialogElement, HtmlInputElement, SubmitEvent};
use yew::platform::spawn_local;
use yew::prelude::*;

use crate::api::{self, Import};

/// Failed status requests in a row, a minute at two per second.
const MAX_LOST: u32 = 120;

#[derive(Properties, PartialEq)]
pub struct Props {
    pub on_close: Callback<()>,
    pub on_done: Callback<()>,
}

#[derive(Clone, PartialEq)]
enum Stage {
    Form,
    Sending { sent: f64, size: f64 },
    Importing(Import),
    Failed(String),
}

#[component]
pub fn Upload(props: &Props) -> Html {
    let (dialog, password, files) = (use_node_ref(), use_node_ref(), use_node_ref());
    let stage = use_state(|| Stage::Form);
    use_effect_with((), {
        let dialog = dialog.clone();
        move |()| {
            let _ = dialog.cast::<HtmlDialogElement>().expect("dialog is rendered").show_modal();
        }
    });

    let finished = matches!(*stage, Stage::Importing(Import::Done { .. }));
    let working = matches!(*stage, Stage::Sending { .. } | Stage::Importing(_)) && !finished;
    let onsubmit = {
        let (password, files, stage, on_done) =
            (password.clone(), files.clone(), stage.clone(), props.on_done.clone());
        move |event: SubmitEvent| {
            event.prevent_default();
            let input = |node: &NodeRef| node.cast::<HtmlInputElement>().expect("input is rendered");
            let password = input(&password).value();
            let list = input(&files).files();
            let files: Vec<File> =
                list.iter().flat_map(|list| (0..list.length()).filter_map(|i| list.get(i))).collect();
            let (stage, on_done) = (stage.clone(), on_done.clone());
            spawn_local(async move {
                match send(&files, &password, stage.clone()).await {
                    Ok(()) => on_done.emit(()),
                    Err(message) => stage.set(Stage::Failed(message)),
                }
            });
        }
    };
    // Escape must not hide an upload that is still going.
    let oncancel = move |event: Event| {
        if working {
            event.prevent_default();
        }
    };
    let onclose = props.on_close.reform(|_: Event| ());
    let close = props.on_close.reform(|_: MouseEvent| ());
    html! {
        <dialog ref={dialog} class="upload" aria-labelledby="upload-title" {oncancel} {onclose}>
            <form {onsubmit}>
                <h2 id="upload-title">{ "Загрузить архив Instagram" }</h2>
                <p>{ "Экспорт в формате JSON, все части .zip сразу. Новые фотографии добавятся к карте, старые останутся рядом со своими местами." }</p>
                <label>{ "Файлы архива" }<input ref={files} type="file" accept=".zip" multiple=true required=true disabled={working || finished} /></label>
                <label>{ "Пароль" }<input ref={password} type="password" autocomplete="current-password" required=true disabled={working || finished} /></label>
                { status(&stage) }
                <div class="row">
                    <button type="button" onclick={close} disabled={working}>{ "Закрыть" }</button>
                    if !finished { <button disabled={working}>{ "Загрузить" }</button> }
                </div>
            </form>
        </dialog>
    }
}

fn status(stage: &Stage) -> Html {
    let (text, progress) = match stage {
        Stage::Form => (String::new(), None),
        Stage::Failed(message) => return html! { <div class="status bad" role="alert">{ message }</div> },
        Stage::Sending { sent, size } => {
            let mb = |bytes: &f64| (bytes / 1e6).round();
            (format!("Отправляю: {} из {} МБ", mb(sent), mb(size)), Some(sent / size.max(1.0)))
        }
        Stage::Importing(Import::Reading { done, total }) => {
            (format!("Читаю фотографии: {done} из {total}"), Some(*done as f64 / (*total).max(1) as f64))
        }
        Stage::Importing(Import::Done { added, skipped, total }) => {
            let skipped =
                if *skipped > 0 { format!(", не открылось: {skipped}") } else { String::new() };
            (format!("Готово. Добавлено: {added}{skipped}, всего на карте: {total}"), None)
        }
        Stage::Importing(_) => ("Раскладываю карту…".into(), Some(1.0)),
    };
    html! {
        <div class="status" role="status">
            { text }
            if let Some(value) = progress { <progress value={value.to_string()} /> }
        </div>
    }
}

async fn send(files: &[File], password: &str, stage: UseStateHandle<Stage>) -> Result<(), String> {
    let size: f64 = files.iter().map(|file| file.size()).sum();
    stage.set(Stage::Sending { sent: 0.0, size });
    api::discard(password).await?;
    let mut before = 0.0;
    for file in files {
        let progress = stage.clone();
        api::upload(file, password, move |sent| progress.set(Stage::Sending { sent: before + sent, size }))
            .await?;
        before += file.size();
    }
    api::start_import(password).await?;
    let mut lost = 0;
    loop {
        match api::import_status(password).await {
            // The server keeps working without us, so a short loss of connection is not a failure.
            Err(message) => {
                lost += 1;
                if lost == MAX_LOST {
                    return Err(message);
                }
            }
            Ok(Import::Failed { message }) => return Err(message),
            Ok(Import::Idle) => return Err("Сервер перезапустился, загрузите архив ещё раз".into()),
            Ok(state) => {
                lost = 0;
                let done = matches!(state, Import::Done { .. });
                stage.set(Stage::Importing(state));
                if done {
                    return Ok(());
                }
            }
        }
        TimeoutFuture::new(500).await;
    }
}
