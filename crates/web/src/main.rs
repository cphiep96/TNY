mod api;
mod board;
#[allow(dead_code, unused_imports)]
mod components;
mod dates;
mod grid;
mod pages;
mod palette;
mod shell;
mod state;
mod time;
mod ui;

use components::toast::ToastProvider;
use dioxus::prelude::*;
use pages::{
    admin::Admin,
    auth::{Invite, Login, Register},
    home::HomePage,
    mine::Mine,
    search::Search,
    settings::Settings,
    workspace::WorkspacePage,
};
use shell::Shell;

macro_rules! css {
    ($p:literal) => {
        asset!($p, AssetOptions::css().with_static_head(true))
    };
}
static STYLES: &[Asset] = &[
    css!("/assets/dx-components-theme.css"),
    css!("/assets/fonts.css"),
    css!("/assets/base.css"),
    css!("/assets/grid.css"),
    css!("/assets/dates.css"),
    css!("/assets/shell.css"),
    css!("/assets/palette.css"),
    css!("/assets/board.css"),
    css!("/assets/card.css"),
    css!("/assets/menu.css"),
    css!("/assets/views.css"),
    css!("/assets/report.css"),
    css!("/assets/pages.css"),
    css!("/assets/ai.css"),
    css!("/assets/brand.css"),
];

#[derive(Routable, Clone, PartialEq, Debug)]
#[rustfmt::skip]
pub enum Route {
    #[route("/login")]
    Login {},
    #[route("/register?:invite")]
    Register { invite: String },
    #[route("/invite/:token")]
    Invite { token: String },
    #[layout(Shell)]
        #[route("/")]
        HomePage {},
        #[route("/mine")]
        Mine {},
        #[route("/search?:q")]
        Search { q: String },
        /// `view`: rỗng (bảng), `table`, `calendar`, `timeline`, `stats`, `report`. `card`: id thẻ đang mở, rỗng nếu không.
        #[route("/b/:id?:view&:card")]
        BoardPage { id: String, view: String, card: String },
        #[route("/w/:id")]
        WorkspacePage { id: String },
        /// `tab`: rỗng (hồ sơ), `security`, `mcp`.
        #[route("/settings?:tab")]
        Settings { tab: String },
        /// `tab`: rỗng (tài khoản), `tenants`, `brand`, `ai`, `sso`.
        #[route("/admin?:tab")]
        Admin { tab: String },
        #[route("/:..path")]
        NotFound { path: Vec<String> },
}

use board::BoardPage;

impl Route {
    pub fn board(id: &str) -> Route {
        Route::BoardPage { id: id.into(), view: String::new(), card: String::new() }
    }
    pub fn card(board: &str, card: &str) -> Route {
        Route::BoardPage { id: board.into(), view: String::new(), card: card.into() }
    }
}

fn main() {
    pages::auth::remember_query();
    launch(App);
}

#[component]
fn App() -> Element {
    rsx! {
        for s in STYLES.iter() {
            document::Stylesheet { href: *s }
        }
        ToastProvider {
            Providers {}
        }
    }
}

#[component]
fn Providers() -> Element {
    let store = state::use_store_provider();
    use_future(move || async move { store.load_site().await });
    rsx! {
        Router::<Route> {}
    }
}

#[component]
fn NotFound(path: Vec<String>) -> Element {
    rsx! {
        ui::Empty { title: "Không có trang này", hint: "Địa chỉ /{path.join(\"/\")} không tồn tại hoặc đã đổi.",
            Link { to: Route::HomePage {}, "Về trang chủ" }
        }
    }
}
