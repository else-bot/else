//! The app's screens: connect to a server, then a navigation stack of the
//! bot list and the chats pushed over it.

mod asks;
mod automation;
mod bot_list;
mod categories;
mod chat;
mod composer;
mod connect;
mod details;
mod edit_bot;
mod exchange;
mod files;
mod list;
mod mail;
mod model;
mod new_bot;
mod parts;
mod routine;
mod rules;
mod search;
pub mod session;
mod sheet;
mod swipe;
mod waits;

use std::rc::Rc;

use nsh_base::nav_stack;
use nsh_core::prelude::*;

use else_native::server::Profile;
use session::Link;

/// A screen over the bot list: its key (unique in the stack) and what
/// makes it.
#[derive(Clone)]
pub struct Route {
    pub key: SharedString,
    pub screen: Rc<dyn Fn() -> NavPage>,
}

impl PartialEq for Route {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

#[derive(Default, Clone, PartialEq)]
pub struct Routes(pub Vec<Route>);

pub fn routes() -> Signal<Routes> {
    global::<Routes>()
}

pub fn push(key: impl Into<SharedString>, screen: impl Fn() -> NavPage + 'static) {
    let route = Route {
        key: key.into(),
        screen: Rc::new(screen),
    };
    routes().update(|routes| {
        if !routes.0.iter().any(|r| r.key == route.key) {
            routes.0.push(route);
        }
    });
}

/// The application's root component.
#[component]
pub fn App() -> impl IntoElement {
    if let Some(profile) = Profile::load()
        && let Err(err) = session::resume(profile)
    {
        log::warn!("{err}");
    }
    session::on_bot_deleted(session::close_bot_screens);
    // Keyed by the server itself, so switching servers builds a new stack.
    let link = computed(|| session::link().get());
    // Closing the Mac window ends `cargo run`; nothing reopens it.
    nsh_core::element::desktop::set_quit_mode(nsh_core::desktop::QuitMode::LastWindowClosed);
    // A Rust root shows nothing on the Mac without a window; on iOS the
    // window is the app's one surface.
    nsh_core::element::desktop::window()
        .title("else.bot")
        .default_size(size(px(402.0), px(874.0)))
        .content(move || {
            view()
                .flex_1()
                .bg(parts::colors::background())
                .child(dynamic(move || match link.get() {
                    Link::Connected(_) => untracked(connected_stack).into_element(),
                    Link::None => untracked(connect::screen).into_element(),
                }))
        })
}

fn connected_stack() -> impl IntoElement {
    routes().set(Routes::default());
    session::start();
    let pushed = each(
        move || routes().with(|r| r.0.clone()),
        |route: &Route| route.key.clone(),
        |route, depth| {
            let route = route.get_untracked();
            (route.screen)().on_dismiss(move || {
                routes().update(|r| r.0.truncate(depth.get_untracked()));
            })
        },
    );
    view()
        .flex_1()
        .child(nav_stack().flex_1().child(bot_list::screen()).child(pushed))
        .child(sheet::layer())
}
