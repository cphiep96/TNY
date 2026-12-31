//! Gọi API máy chủ. Mọi hàm trả về `Result<T, String>` với thông báo lỗi tiếng Việt sẵn sàng để hiển thị.

use gloo_net::http::{Request, RequestBuilder, Response};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use tny_shared::*;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

pub type Res<T> = Result<T, String>;

static TENANT: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Ghi nhớ tổ chức của trang này. Nếu thẻ khác chuyển trình duyệt sang tổ chức khác, máy chủ sẽ từ chối
/// thay vì ghi nhầm chỗ.
pub fn set_tenant(slug: &str) {
    let _ = TENANT.set(slug.to_owned());
}

fn tag(b: RequestBuilder) -> RequestBuilder {
    match TENANT.get() {
        Some(t) => b.header("x-tny-tenant", t),
        None => b,
    }
}

const OFFLINE: &str = "Không kết nối được tới máy chủ. Hãy kiểm tra mạng rồi thử lại.";

async fn read<T: DeserializeOwned>(r: Response) -> Res<T> {
    if r.ok() {
        return r.json().await.map_err(|_| "Máy chủ trả dữ liệu không đọc được. Hãy tải lại trang.".into());
    }
    if r.status() == 401 {
        crate::state::signed_out();
    }
    Err(match r.json::<ApiError>().await {
        Ok(e) => e.error,
        Err(_) if r.status() == 413 => "Dữ liệu gửi lên quá lớn.".into(),
        Err(_) => format!("Máy chủ báo lỗi {}. Hãy thử lại.", r.status()),
    })
}

pub async fn get<T: DeserializeOwned>(path: &str) -> Res<T> {
    read(tag(Request::get(&format!("/api{path}"))).send().await.map_err(|_| OFFLINE)?).await
}

pub async fn post<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Res<T> {
    let req = tag(Request::post(&format!("/api{path}"))).json(body).map_err(|e| e.to_string())?;
    read(req.send().await.map_err(|_| OFFLINE)?).await
}

pub async fn put<B: Serialize, T: DeserializeOwned>(path: &str, body: &B) -> Res<T> {
    let req = tag(Request::put(&format!("/api{path}"))).json(body).map_err(|e| e.to_string())?;
    read(req.send().await.map_err(|_| OFFLINE)?).await
}

pub async fn delete<T: DeserializeOwned>(path: &str) -> Res<T> {
    read(tag(Request::delete(&format!("/api{path}"))).send().await.map_err(|_| OFFLINE)?).await
}

/// Gửi nguyên nội dung một ảnh.
pub async fn send_image<T: DeserializeOwned>(path: &str, file: web_sys::File) -> Res<T> {
    if file.size() > 6.0 * 1024.0 * 1024.0 {
        return Err("Ảnh quá lớn. Mỗi ảnh tối đa 6 MB.".into());
    }
    let req = tag(Request::post(&format!("/api{path}"))).header("content-type", "application/octet-stream").body(file).map_err(|e| e.to_string())?;
    read(req.send().await.map_err(|_| OFFLINE)?).await
}

pub async fn cmd(cmd: &Cmd) -> Res<Value> {
    post("/cmd", cmd).await
}

/// Tải một tệp lên thẻ.
pub async fn upload(card_id: &str, file: web_sys::File) -> Res<Value> {
    if file.size() > 25.0 * 1024.0 * 1024.0 {
        return Err(format!("“{}” quá lớn. Mỗi tệp tối đa 25 MB.", file.name()));
    }
    let form = web_sys::FormData::new().map_err(|_| "Trình duyệt không hỗ trợ tải tệp.")?;
    form.append_with_blob_and_filename("file", &file, &file.name()).map_err(|_| "Không đọc được tệp.")?;
    let req = tag(Request::post(&format!("/api/cards/{card_id}/attachments"))).body(form).map_err(|e| e.to_string())?;
    read(req.send().await.map_err(|_| OFFLINE)?).await
}

/// Nhờ máy chủ dựng tệp `xlsx` hoặc `pdf` rồi tải về máy.
pub async fn export(doc: &ExportDoc, format: &str) -> Res<()> {
    let r = tag(Request::post(&format!("/api/export/{format}"))).json(doc).map_err(|e| e.to_string())?.send().await.map_err(|_| OFFLINE)?;
    if !r.ok() {
        return read::<Value>(r).await.map(|_| ());
    }
    let bytes = r.binary().await.map_err(|_| OFFLINE)?;
    save(&bytes, &format!("{}.{format}", doc.file_name)).ok_or_else(|| "Trình duyệt không cho tạo tệp. Hãy thử lại hoặc dùng trình duyệt khác.".into())
}

fn save(bytes: &[u8], name: &str) -> Option<()> {
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts).ok()?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).ok()?;
    let a: web_sys::HtmlElement = web_sys::window()?.document()?.create_element("a").ok()?.dyn_into().ok()?;
    a.set_attribute("href", &url).ok()?;
    a.set_attribute("download", name).ok()?;
    a.click();
    // Trình duyệt đã giữ dữ liệu cho lượt tải; bỏ địa chỉ tạm sau một lúc để không chiếm bộ nhớ.
    gloo_timers::callback::Timeout::new(30_000, move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    })
    .forget();
    Some(())
}

/// Mã hóa chuỗi để đặt vào URL.
pub fn enc(s: &str) -> String {
    js_sys::encode_uri_component(s).into()
}

/// Gửi tin nhắn cho trợ lý AI và gọi `on` với từng sự kiện khi nó tới. Hủy bằng `abort.abort()`.
pub async fn chat(req: &ChatRequest, abort: &web_sys::AbortController, mut on: impl FnMut(ChatEvent)) -> Res<()> {
    let signal = abort.signal();
    let body = serde_json::to_string(req).map_err(|e| e.to_string())?;
    let r = tag(Request::post("/api/ai/chat"))
        .header("content-type", "application/json")
        .abort_signal(Some(&signal))
        .body(body)
        .map_err(|e| e.to_string())?
        .send()
        .await;
    let r = match r {
        Ok(r) if r.ok() => r,
        Ok(r) => return read::<Value>(r).await.map(|_| ()),
        Err(_) if signal.aborted() => return Ok(()),
        Err(_) => return Err(OFFLINE.into()),
    };
    let Some(stream) = r.body() else { return Err(OFFLINE.into()) };
    let reader: web_sys::ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
    let decoder = web_sys::TextDecoder::new().map_err(|_| "Trình duyệt không hỗ trợ.")?;
    let opts = web_sys::TextDecodeOptions::new();
    opts.set_stream(true);
    let mut buf = String::new();
    loop {
        let chunk = match JsFuture::from(reader.read()).await {
            Ok(c) => c,
            Err(_) if signal.aborted() => return Ok(()),
            Err(_) => return Err("Mất kết nối khi đang trả lời. Hãy thử lại.".into()),
        };
        if js_sys::Reflect::get(&chunk, &"done".into()).unwrap_or(JsValue::TRUE).is_truthy() {
            return Ok(());
        }
        let value: js_sys::Uint8Array = js_sys::Reflect::get(&chunk, &"value".into()).unwrap_or_default().unchecked_into();
        buf += &decoder.decode_with_js_u8_array_and_options(&value, &opts).unwrap_or_default();
        while let Some(end) = buf.find("\n\n") {
            let block: String = buf.drain(..end + 2).collect();
            for data in block.lines().filter_map(|l| l.strip_prefix("data:")) {
                if let Ok(e) = serde_json::from_str(data.trim()) {
                    on(e);
                }
            }
        }
    }
}
