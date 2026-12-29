//! What workers ask of the page, which does what only it can.

use js_sys::{Object, Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use web_sys::WorkerGlobalScope;

fn worker() -> web_sys::DedicatedWorkerGlobalScope {
    js_sys::global().unchecked_into()
}

/// Send the page a message of a kind, with some values.
pub fn send(kind: &str, values: &[(&str, JsValue)]) {
    let message = Object::new();
    let kind = ("kind", JsValue::from(kind));
    for (name, value) in std::iter::once(&kind).chain(values) {
        // Setting a value of a new object can't fail.
        _ = Reflect::set(&message, &JsValue::from(*name), value);
    }
    if let Err(error) = worker().post_message(&message) {
        web_sys::console::error_1(&error);
    }
}

pub(super) fn start_worker() {
    send("worker", &[]);
}

/// Keep a file for the next visit, or forget it.
pub(super) fn keep(path: &str, content: Option<&[u8]>) {
    let content = content.map_or(JsValue::NULL, |content| Uint8Array::from(content).into());
    send("keep", &[("path", path.into()), ("content", content)]);
}

pub(super) fn processors() -> usize {
    worker().unchecked_into::<WorkerGlobalScope>().navigator().hardware_concurrency() as usize
}

pub(crate) fn log(message: &str) {
    web_sys::console::log_1(&message.into());
}
