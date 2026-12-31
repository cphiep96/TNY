//! Trạng thái toàn ứng dụng: người dùng, danh sách bảng, tín hiệu thời gian thực, thông báo nổi.

use crate::api;
use dioxus::prelude::*;
use dioxus_primitives::toast::{ToastOptions, Toasts, use_toast};
use gloo_timers::future::TimeoutFuture;
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};
use tny_shared::{Cmd, Event as Live, Home, Me, Site};
use wasm_bindgen::{JsCast, closure::Closure};

#[derive(Clone, Copy)]
pub struct Store {
    /// Thương hiệu và tổ chức đang mở.
    pub site: Signal<Option<Site>>,
    pub me: Signal<Option<Me>>,
    pub home: Signal<Option<Home>>,
    /// (id bảng, số đếm): tăng mỗi khi một bảng thay đổi ở bất kỳ đâu. Id `*` là mọi bảng.
    pub board_event: Signal<(String, u64)>,
    /// Tăng khi có thông báo mới hoặc thông báo được đọc.
    pub notify_event: Signal<u64>,
    /// Khung trợ lý AI đang mở.
    pub ai_open: Signal<bool>,
    /// Bảng và thẻ đang mở trên màn hình, để trợ lý AI hiểu “bảng này”, “thẻ này”.
    pub screen: Signal<(Option<String>, Option<String>)>,
    /// Tình trạng kết nối thời gian thực.
    pub link: Signal<Link>,
    /// Việc vừa làm có thể hoàn tác: (số thứ tự, mô tả, cách hoàn tác).
    pub undoing: Signal<Option<Undo>>,
    toasts: Toasts,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Link {
    /// Chưa mở được luồng sự kiện (mới tải trang, hoặc proxy không cho): tự tải lại định kỳ.
    Polling,
    Live,
    /// Đang mở thì bị ngắt.
    Lost,
}

#[derive(Clone)]
pub struct Undo {
    pub id: u64,
    pub title: String,
    run: Rc<RefCell<dyn FnMut()>>,
}

pub fn use_store() -> Store {
    use_context()
}

pub fn use_store_provider() -> Store {
    let toasts = use_toast();
    use_context_provider(|| Store {
        site: Signal::new(None),
        me: Signal::new(None),
        home: Signal::new(None),
        board_event: Signal::new((String::new(), 0)),
        notify_event: Signal::new(0),
        ai_open: Signal::new(false),
        screen: Signal::new((None, None)),
        link: Signal::new(Link::Polling),
        undoing: Signal::new(None),
        toasts,
    })
}

impl Store {
    pub fn error(&self, message: impl Into<String>) {
        self.toasts.error("Chưa làm được".to_owned(), ToastOptions::new().description(message.into()));
    }
    pub fn success(&self, title: impl Into<String>) {
        self.toasts.success(title.into(), ToastOptions::new());
    }

    /// Báo đã xong việc `title`, kèm nút Hoàn tác (hoặc Ctrl+Z) trong 8 giây.
    pub fn undo(&self, title: impl Into<String>, on_undo: impl FnMut() + 'static) {
        let mut slot = self.undoing;
        let id = slot.peek().as_ref().map_or(1, |u| u.id + 1);
        slot.set(Some(Undo { id, title: title.into(), run: Rc::new(RefCell::new(on_undo)) }));
        dioxus::core::spawn_forever(async move {
            TimeoutFuture::new(8000).await;
            if slot.peek().as_ref().is_some_and(|u| u.id == id) {
                slot.set(None);
            }
        });
    }

    /// Hoàn tác việc gần nhất, nếu còn trong thời hạn.
    pub fn undo_now(&self) -> bool {
        let mut slot = self.undoing;
        let Some(u) = slot.peek().clone() else { return false };
        slot.set(None);
        (u.run.borrow_mut())();
        true
    }

    /// Thực thi lệnh; lỗi thì hiện thông báo và trả `None`.
    pub async fn exec(&self, cmd: Cmd) -> Option<Value> {
        match api::cmd(&cmd).await {
            Ok(v) => Some(v),
            Err(e) => {
                self.error(e);
                None
            }
        }
    }

    pub async fn load_site(&self) {
        let mut site = self.site;
        if let Ok(s) = api::get::<Site>("/site").await {
            api::set_tenant(&s.tenant);
            site.set(Some(s));
        }
    }

    /// Địa chỉ gốc để tạo liên kết chia sẻ: có kèm `/t/<mã>` khi tổ chức chưa có tên miền riêng,
    /// để người nhận mở đúng tổ chức.
    pub fn link_base(&self) -> String {
        let origin = web_sys::window().and_then(|w| w.location().origin().ok()).unwrap_or_default();
        format!("{origin}{}", self.site.read().as_ref().map(|s| s.link_prefix.clone()).unwrap_or_default())
    }

    pub async fn load_me(&self) {
        let mut me = self.me;
        if let Ok(m) = api::get("/me").await {
            me.set(Some(m));
        }
    }

    pub async fn load_home(&self) {
        let mut home = self.home;
        match api::get("/home").await {
            Ok(h) => home.set(Some(h)),
            Err(e) => self.error(e),
        }
    }

    pub fn my_id(&self) -> String {
        self.me.read().as_ref().map(|m| m.user.id.clone()).unwrap_or_default()
    }
    pub fn ai_enabled(&self) -> bool {
        self.me.read().as_ref().is_some_and(|m| m.ai_enabled)
    }
}

/// Phiên hết hạn: về trang đăng nhập (trừ khi đang ở sẵn các trang công khai).
pub fn signed_out() {
    let Some(w) = web_sys::window() else { return };
    let path = w.location().pathname().unwrap_or_default();
    if !["/login", "/register", "/invite"].iter().any(|p| path.starts_with(p)) {
        // Chuyển trang bằng trình duyệt: hàm này có thể chạy ngoài phạm vi router, và cần xóa sạch dữ liệu cũ.
        let _ = w.location().set_href("/login");
    }
}

/// Lắng nghe sự kiện từ máy chủ trong suốt thời gian đăng nhập. EventSource tự kết nối lại;
/// `sign_out` tải lại toàn trang nên luồng được đóng cùng lúc.
///
/// Máy chủ gửi nhịp `beat` mỗi 15 giây. Không nhận được nhịp nào (có proxy chặn, hoặc báo đã nối nhưng giữ lại dữ liệu)
/// thì tải lại định kỳ để vẫn thấy thay đổi của người khác.
pub fn use_live_events(store: Store) {
    use_hook(|| {
        let Ok(es) = web_sys::EventSource::new("/api/events") else { return Rc::new(None) };
        let rt = dioxus::core::Runtime::current();
        let scope = dioxus::core::current_scope_id();
        let refresh = move |id: String| {
            let mut s = store.board_event;
            let n = s.peek().1 + 1;
            s.set((id, n));
        };
        let last_beat = Rc::new(std::cell::Cell::new(0.0_f64));
        let beat = Closure::<dyn FnMut()>::new({
            let last_beat = last_beat.clone();
            move || last_beat.set(js_sys::Date::now())
        });
        let _ = es.add_event_listener_with_callback("beat", beat.as_ref().unchecked_ref());
        let on = Closure::<dyn FnMut(web_sys::MessageEvent)>::new({
            let rt = rt.clone();
            move |m: web_sys::MessageEvent| {
                let Some(e) = m.data().as_string().and_then(|d| serde_json::from_str::<Live>(&d).ok()) else { return };
                rt.in_scope(scope, || match e {
                    Live::Board { id } => refresh(id),
                    Live::Home => {
                        spawn(async move { store.load_home().await });
                    }
                    Live::Notify => {
                        let mut n = store.notify_event;
                        n += 1;
                        spawn(async move { store.load_me().await });
                    }
                });
            }
        });
        es.set_onmessage(Some(on.as_ref().unchecked_ref()));
        let opened = Closure::<dyn FnMut()>::new({
            let rt = rt.clone();
            move || {
                rt.in_scope(scope, || {
                    let mut link = store.link;
                    // Vừa nối lại: có thể đã lỡ sự kiện trong lúc mất kết nối.
                    if *link.peek() == Link::Lost {
                        refresh("*".into());
                    }
                    link.set(Link::Live);
                });
            }
        });
        es.set_onopen(Some(opened.as_ref().unchecked_ref()));
        let failed = Closure::<dyn FnMut()>::new(move || {
            rt.in_scope(scope, || {
                let mut link = store.link;
                if *link.peek() == Link::Live {
                    link.set(Link::Lost);
                }
            });
        });
        es.set_onerror(Some(failed.as_ref().unchecked_ref()));
        spawn(async move {
            loop {
                TimeoutFuture::new(15_000).await;
                let visible = web_sys::window().and_then(|w| w.document()).is_some_and(|d| !d.hidden());
                let silent = js_sys::Date::now() - last_beat.get() > 40_000.0;
                if (silent || *store.link.peek() != Link::Live) && visible {
                    refresh("*".into());
                    store.load_me().await;
                }
            }
        });
        Rc::new(Some((es, on, beat, opened, failed)))
    });
}

pub async fn sign_out(store: Store) {
    match api::post::<_, Value>("/auth/logout", &()).await {
        // Tải lại toàn trang để xóa sạch dữ liệu trong bộ nhớ và đóng luồng sự kiện.
        Ok(_) => {
            let _ = web_sys::window().map(|w| w.location().set_href("/login"));
        }
        Err(e) => store.error(e),
    }
}

/// Dữ liệu tải từ máy chủ kèm hàm tải lại; giữ dữ liệu cũ trong lúc tải.
pub struct Loaded<T: 'static> {
    pub data: Signal<Option<T>>,
    pub error: Signal<Option<String>>,
    seq: Signal<u64>,
    path: Signal<String>,
}

// Viết tay vì `derive` sẽ đòi thêm `T: Copy`.
impl<T> Clone for Loaded<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Loaded<T> {}
impl<T> PartialEq for Loaded<T> {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}

impl<T: serde::de::DeserializeOwned + 'static> Loaded<T> {
    /// Tải lại sau một nhịp ngắn, gộp nhiều lời gọi sát nhau thành một.
    ///
    /// Có thể được gọi từ tác vụ sống lâu hơn trang (người dùng đã sang trang khác khi lệnh chạy xong),
    /// lúc đó các signal đã bị hủy: mọi truy cập đều qua `try_*` và âm thầm bỏ qua.
    pub fn reload(&self) {
        let me = *self;
        let Ok(n) = me.seq.try_peek().map(|s| *s + 1) else { return };
        let mut seq = me.seq;
        seq.set(n);
        dioxus::core::spawn_forever(async move {
            let latest = move || me.seq.try_peek().is_ok_and(|s| *s == n);
            TimeoutFuture::new(60).await;
            if !latest() {
                return;
            }
            let Ok(url) = me.path.try_peek().map(|p| p.clone()) else { return };
            let r = api::get::<T>(&url).await;
            if !latest() {
                return;
            }
            let (mut data, mut error) = (me.data, me.error);
            match r {
                Ok(v) => {
                    data.set(Some(v));
                    error.set(None);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    }
}

/// Tải `path` khi mở và mỗi khi `path` đổi.
pub fn use_loaded<T: serde::de::DeserializeOwned + 'static>(path: String) -> Loaded<T> {
    let mut l = Loaded { data: use_signal(|| None), error: use_signal(|| None), seq: use_signal(|| 0), path: use_signal(String::new) };
    use_effect(use_reactive!(|path| {
        if *l.path.peek() != path {
            l.path.set(path);
            l.data.set(None);
            l.error.set(None);
            l.reload();
        }
    }));
    l
}
