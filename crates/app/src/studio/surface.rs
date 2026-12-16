use super::*;
use iced::futures::{StreamExt, channel::mpsc};
use std::cell::RefCell;
use wry::{Rect, WebView, WebViewBuilder, dpi::LogicalSize};
thread_local! {static VIEW:RefCell<Option<WebView>>=const{RefCell::new(None)};}
fn bounds(size: iced::Size) -> Rect {
    Rect {
        size: LogicalSize::new(size.width.max(1.0) as f64, size.height.max(1.0) as f64).into(),
        ..Default::default()
    }
}
pub fn open(id: window::Id, payload: Value, html: String, isolated: bool) -> Task<Message> {
    window::size(id).then(move |size| {
        let html = html.clone();
        let payload = payload.clone();
        window::run(id, move |host| {
            let (tx, rx) = mpsc::unbounded();
            let view = WebViewBuilder::new()
                .with_incognito(true)
                .with_bounds(bounds(size))
                .with_navigation_handler(|url| url == "about:blank")
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .with_ipc_handler(move |req| {
                    let body = req.body();
                    if isolated
                        && !matches!(
                            body.as_str(),
                            r#"{"action":"loaded"}"# | r#"{"action":"close"}"#
                        )
                    {
                        return;
                    }
                    if body.len() < MAX_SIZE * 3 {
                        let _ = tx.unbounded_send(body.clone());
                    } else {
                        let _ = tx.unbounded_send(String::new());
                    }
                })
                .with_html(html)
                .build_as_child(&host)
                .map_err(|e| e.to_string())?;
            VIEW.with(|cell| cell.replace(Some(view)));
            Ok::<_, String>(rx)
        })
        .then(move |result| match result {
            Err(e) => Task::done(message(Event::Failed(e))),
            Ok(rx) => {
                let payload = payload.clone();
                Task::run(
                    rx.map(move |raw| {
                        if raw == "ready" {
                            Ok(payload.clone())
                        } else {
                            Err(raw)
                        }
                    }),
                    |v| v,
                )
                .then(move |evt| match evt {
                    Ok(payload) => reply(id, payload),
                    Err(raw) => Task::done(message(Event::Request(raw))),
                })
            }
        })
    })
}
pub fn close(id: window::Id) -> Task<Message> {
    window::run(id, |_| {
        VIEW.with(|cell| {
            if let Some(view) = cell.take() {
                let _ = view.focus_parent();
            }
        });
    })
    .discard()
}
pub fn resize(id: window::Id, size: iced::Size) -> Task<Message> {
    window::run(id, move |_| {
        VIEW.with(|cell| {
            if let Some(view) = cell.borrow().as_ref()
                && let Err(e) = view.set_bounds(bounds(size))
            {
                log::warn!("Template size: {e}");
            }
        });
    })
    .discard()
}
pub fn reply(id: window::Id, payload: Value) -> Task<Message> {
    window::run(id, move |_| {
        VIEW.with(|cell| {
            cell.borrow().as_ref().map(|view| {
                view.evaluate_script(&format!("window.receive({payload})"))
                    .map_err(|e| e.to_string())
            })
        })
    })
    .then(|r| match r {
        Some(Err(e)) => Task::done(message(Event::Failed(e))),
        _ => Task::none(),
    })
}
