use crate::{Route, api, state::use_store, ui::{PopCtl, Submit, Wallpapers}};
use dioxus::prelude::*;
use serde_json::Value;
use tny_shared::*;

const PRESETS: &[(&str, &[&str])] = &[
    ("Kanban cơ bản", &["Cần làm", "Đang làm", "Hoàn thành"]),
    ("Phát triển phần mềm", &["Tồn đọng", "Sẵn sàng", "Đang làm", "Đang kiểm thử", "Đã phát hành"]),
    ("Nội dung và marketing", &["Ý tưởng", "Đang viết", "Chờ duyệt", "Đã lên lịch", "Đã đăng"]),
    ("Tuyển dụng", &["Hồ sơ mới", "Sàng lọc", "Phỏng vấn", "Đề nghị", "Đã nhận"]),
    ("Bảng trống", &[]),
];

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Preset,
    Ai,
    Trello,
}

/// Biểu mẫu tạo bảng, nằm trong một `Pop`. Có thể bắt đầu từ mẫu, từ mô tả cho AI, hoặc từ tệp Trello.
#[component]
pub fn CreateBoard(workspace_id: Option<String>) -> Element {
    let store = use_store();
    let nav = use_navigator();
    let pop = use_context::<PopCtl>();
    let spaces: Vec<Workspace> =
        store.home.read().as_ref().map(|h| h.workspaces.iter().filter(|w| w.role.is_some_and(|r| r >= WsRole::Member)).cloned().collect()).unwrap_or_default();
    let templates: Vec<BoardTile> =
        store.home.read().as_ref().map(|h| h.workspaces.iter().flat_map(|w| &w.boards).filter(|b| b.is_template && !b.closed).cloned().collect()).unwrap_or_default();
    let first = spaces.first().map(|w| w.id.clone()).unwrap_or_default();
    let mut ws = use_signal(|| workspace_id.clone().unwrap_or(first));
    let mut mode = use_signal(|| Mode::Preset);
    let mut name = use_signal(String::new);
    let mut bg = use_signal(|| "teal".to_owned());
    let mut vis = use_signal(|| Visibility::Workspace);
    let mut preset = use_signal(|| "0".to_owned());
    let mut prompt = use_signal(String::new);
    let mut file = use_signal(|| None::<dioxus::html::FileData>);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);

    if spaces.is_empty() {
        return rsx! { p { class: "muted", "Bạn đang là khách nên chưa tạo được bảng. Hãy tạo không gian làm việc riêng ở trang chủ." } };
    }
    let submit = move |e: FormEvent| {
        e.prevent_default();
        let pop = pop.clone();
        async move {
            busy.set(true);
            error.set(None);
            let r: api::Res<Value> = match mode() {
                Mode::Preset => {
                    let cmd = match preset().parse::<usize>() {
                        Ok(i) => Cmd::CreateBoard { workspace_id: ws(), name: name(), background: bg(), visibility: vis(), lists: PRESETS[i].1.iter().map(|s| s.to_string()).collect() },
                        Err(_) => Cmd::CopyBoard { id: preset(), workspace_id: ws(), name: name(), with_cards: true },
                    };
                    api::cmd(&cmd).await
                }
                Mode::Ai => api::post("/ai/board", &AiBoardRequest { workspace_id: ws(), prompt: prompt() }).await,
                Mode::Trello => {
                    let f = file.peek().clone();
                    match f {
                        None => Err("Hãy chọn tệp JSON xuất từ Trello.".into()),
                        Some(f) => match f.read_string().await.ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
                            Some(v) => api::post(&format!("/import/trello?workspace_id={}", ws()), &v).await,
                            None => Err("Tệp này không phải JSON hợp lệ. Hãy xuất lại từ Trello.".into()),
                        },
                    }
                }
            };
            busy.set(false);
            match r {
                Ok(v) => {
                    store.load_home().await;
                    if let Some(id) = result_id(&v) {
                        pop.close();
                        nav.push(Route::board(&id));
                    }
                }
                Err(m) => error.set(Some(m)),
            }
        }
    };
    rsx! {
        form { class: "stack", onsubmit: submit,
            div { class: "seg", role: "group", aria_label: "Cách tạo bảng",
                button { r#type: "button", aria_pressed: mode() == Mode::Preset, onclick: move |_| mode.set(Mode::Preset), "Từ mẫu" }
                if store.ai_enabled() {
                    button { r#type: "button", aria_pressed: mode() == Mode::Ai, onclick: move |_| mode.set(Mode::Ai), "Mô tả cho AI" }
                }
                button { r#type: "button", aria_pressed: mode() == Mode::Trello, onclick: move |_| mode.set(Mode::Trello), "Nhập từ Trello" }
            }
            if let Some(m) = error() { p { class: "form-error", role: "alert", "{m}" } }
            match mode() {
                Mode::Preset => rsx! {
                    div { class: "field",
                        label { r#for: "nb-name", "Tên bảng" }
                        input { id: "nb-name", class: "input", required: true, maxlength: 200, value: "{name}", oninput: move |e| name.set(e.value()),
                            onmounted: move |e| async move { let _ = e.set_focus(true).await; } }
                    }
                    div { class: "field",
                        label { r#for: "nb-preset", "Mẫu" }
                        select { id: "nb-preset", class: "select", value: "{preset}", onchange: move |e| preset.set(e.value()),
                            for (i , (n , lists)) in PRESETS.iter().enumerate() { option { key: "{i}", value: "{i}", selected: preset() == i.to_string(), "{n}" if !lists.is_empty() { " ({lists.len()} danh sách)" } } }
                            for t in templates { option { key: "{t.id}", value: "{t.id}", "{t.name} (mẫu của nhóm)" } }
                        }
                    }
                    if preset().parse::<usize>().is_ok() {
                        div { class: "field",
                            span { class: "label", "Nền" }
                            div { class: "bg-picks",
                                for (k , n) in BACKGROUNDS.iter().copied() {
                                    button { key: "{k}", r#type: "button", class: "bg-pick bg-{k}", aria_pressed: bg() == k, aria_label: "Nền {n}", title: "{n}", onclick: move |_| bg.set(k.into()) }
                                }
                                input { r#type: "color", class: "accent-any", aria_label: "Màu nền khác", title: "Màu khác", value: if is_hex_color(&bg.read()) { "{bg}" } else { "#2f628f" }, "data-on": is_hex_color(&bg.read()), onchange: move |e| bg.set(e.value()) }
                            }
                            Wallpapers { value: bg.read().strip_prefix("pic:").unwrap_or_default().to_owned(), onpick: move |k| bg.set(format!("pic:{k}")) }
                            div {
                            }
                        }
                        div { class: "field",
                            label { r#for: "nb-vis", "Ai xem được" }
                            select { id: "nb-vis", class: "select", onchange: move |e| if let Some(v) = Visibility::parse(&e.value()) { vis.set(v) },
                                option { value: "workspace", selected: true, "Mọi thành viên không gian làm việc" }
                                option { value: "private", "Chỉ người được thêm vào bảng" }
                                option { value: "public", "Mọi người có tài khoản" }
                            }
                        }
                    }
                },
                Mode::Ai => rsx! {
                    div { class: "field",
                        label { r#for: "nb-ai", "Dự án của bạn" }
                        textarea { id: "nb-ai", class: "input", rows: 6, required: true, maxlength: 10000, value: "{prompt}", oninput: move |e| prompt.set(e.value()),
                            placeholder: "Ví dụ: Mở cửa hàng cà phê ở Quận 3 trước ngày 1/3, đã thuê mặt bằng, cần làm nội thất, tuyển 5 người và chạy quảng cáo khai trương." }
                        span { class: "hint", "AI lập danh sách, thẻ, hạn chót và việc con. Thường mất 20 đến 60 giây. Bạn sửa lại được mọi thứ sau đó." }
                    }
                },
                Mode::Trello => rsx! {
                    div { class: "field",
                        label { r#for: "nb-file", "Tệp JSON của Trello" }
                        input { id: "nb-file", class: "input", r#type: "file", accept: ".json,application/json", onchange: move |e| file.set(e.files().into_iter().next()) }
                        span { class: "hint", "Trong Trello: mở menu bảng, chọn In, xuất và chia sẻ, rồi Xuất JSON. Danh sách, thẻ, nhãn, việc con, hạn chót và bình luận được giữ lại; tệp đính kèm chuyển thành liên kết." }
                    }
                },
            }
            if spaces.len() > 1 {
                div { class: "field",
                    label { r#for: "nb-ws", "Không gian làm việc" }
                    select { id: "nb-ws", class: "select", onchange: move |e| ws.set(e.value()),
                        for w in spaces { option { key: "{w.id}", value: "{w.id}", selected: ws() == w.id, "{w.name}" } }
                    }
                }
            }
            Submit { busy: busy(),
                match (mode(), busy()) {
                    (Mode::Ai, true) => "Đang lập kế hoạch",
                    (Mode::Ai, false) => "Lập bảng bằng AI",
                    (Mode::Trello, _) => "Nhập bảng",
                    _ => "Tạo bảng",
                }
            }
        }
    }
}
