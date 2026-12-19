//! `weld-client-mod`: what a Weld mod's **client part** is written against (design: docs/design/client.md, 8f).
//!
//! A client part runs in the player's game, inside Weld Client, sandboxed: it can draw on its mod's HUD and
//! over its mod's screens, react to its keys, screens, ticks and messages from its server part, read a
//! snapshot of the player, and send messages back. Nothing else: no files, no network, no system access.
//!
//! ```ignore
//! use weld_client_mod::prelude::*;
//!
//! fn init(c: &mut Client) {
//!     c.on_message("polished", |ctx, _data| {
//!         ctx.screen(&[Element::sprite("example_gems:sparkle", 124, 34, 16, 16)]);
//!     });
//! }
//!
//! weld_client_mod::main!(init);
//! ```
//!
//! The mod names this crate in its `mod.toml` (`[client] crate = "client"`); `weld mod build` and the weave
//! build it for `wasm32-unknown-unknown`.

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "wit",
        world: "client",
        pub_export_macro: true,
        export_macro_name: "__export_world",
        default_bindings_module: "weld_client_mod::bindings",
    });
}

use std::cell::RefCell;
use std::collections::HashMap;

use bindings::weld::client::host;

pub use host::{Anchor, PlayerState};

/// What `use weld_client_mod::prelude::*;` brings in.
pub mod prelude {
    pub use super::{Anchor, Client, Ctx, Element, PlayerState};
}

type KeyHook = Box<dyn Fn(&Ctx, bool)>;
type MessageHook = Box<dyn Fn(&Ctx, &[u8])>;
type ScreenHook = Box<dyn Fn(&Ctx, bool)>;
type TickHook = Box<dyn Fn(&Ctx)>;

/// The part's handlers, registered in `init`. A part runs on one thread, so a thread-local is enough.
#[derive(Default)]
struct Handlers {
    keys: HashMap<u32, KeyHook>,
    messages: HashMap<String, MessageHook>,
    screens: HashMap<u32, ScreenHook>,
    tick: Option<TickHook>,
}

thread_local! {
    static HANDLERS: RefCell<Handlers> = RefCell::default();
}

/// What `init` registers handlers on.
pub struct Client {
    _private: (),
}

impl Client {
    /// Runs `hook` when the player presses (`true`) or releases (`false`) the mod's key `name`: the same key
    /// the server part registered, with no round trip to the server.
    pub fn on_key(&mut self, name: &str, hook: impl Fn(&Ctx, bool) + 'static) -> &mut Self {
        let key = host::subscribe_key(name);
        HANDLERS.with_borrow_mut(|h| h.keys.insert(key, Box::new(hook)));
        self
    }

    /// Runs `hook` for each message the server part sends on `channel` (`ctx.send_to_client` on the server).
    pub fn on_message(&mut self, channel: &str, hook: impl Fn(&Ctx, &[u8]) + 'static) -> &mut Self {
        HANDLERS.with_borrow_mut(|h| h.messages.insert(channel.to_owned(), Box::new(hook)));
        self
    }

    /// Runs `hook` when the mod's screen `name` opens (`true`) or closes (`false`).
    pub fn on_screen(&mut self, name: &str, hook: impl Fn(&Ctx, bool) + 'static) -> &mut Self {
        let screen = host::subscribe_screen(name);
        HANDLERS.with_borrow_mut(|h| h.screens.insert(screen, Box::new(hook)));
        self
    }

    /// Runs `hook` every `ticks` client ticks (20 a second). One tick handler per part; a second replaces it.
    pub fn on_tick(&mut self, ticks: u32, hook: impl Fn(&Ctx) + 'static) -> &mut Self {
        HANDLERS.with_borrow_mut(|h| h.tick = Some(Box::new(hook)));
        host::tick_every(ticks);
        self
    }
}

/// What a handler gets: the player's snapshot, drawing, and the way to the server part.
pub struct Ctx {
    _private: (),
}

impl Ctx {
    /// The player, as the game saw them at the last client tick.
    #[must_use]
    pub fn player(&self) -> PlayerState {
        host::player()
    }

    /// Replaces HUD group `group` (0 to 7) with `elements`, placed at `anchor` + (`x`, `y`). An empty slice
    /// hides it.
    pub fn hud(&self, group: u32, anchor: Anchor, x: i32, y: i32, elements: &[Element]) {
        host::set_hud(group, anchor, x, y, &elements.iter().map(|e| e.0.clone()).collect::<Vec<_>>());
    }

    /// Replaces what the part draws over its mod's open screen, from the screen's top-left.
    pub fn screen(&self, elements: &[Element]) {
        host::set_screen(&elements.iter().map(|e| e.0.clone()).collect::<Vec<_>>());
    }

    /// Sends `data` to the mod's server part, on `channel`.
    pub fn send(&self, channel: &str, data: &[u8]) {
        host::send(channel, data);
    }

    /// Writes a line to the game's log, under the mod's name.
    pub fn log(&self, text: &str) {
        host::log(text);
    }

    /// An item's registry number (as `player().held_item`), if the game has it.
    #[must_use]
    pub fn item_number(&self, id: &str) -> Option<u32> {
        host::item_number(id)
    }
}

/// One thing to draw.
#[derive(Debug, Clone)]
pub struct Element(host::Element);

impl Element {
    /// A filled rectangle, in ARGB (`0xFF_FF0000` is opaque red).
    #[must_use]
    pub fn rect(x: i32, y: i32, w: i32, h: i32, argb: u32) -> Self {
        Self(host::Element::Rect(host::Rect { x, y, w, h, argb }))
    }

    /// A GUI sprite (`example_gems:hud/sparkle`, or vanilla's), stretched to `w` × `h`.
    #[must_use]
    pub fn sprite(id: &str, x: i32, y: i32, w: i32, h: i32) -> Self {
        Self(host::Element::Sprite(host::Sprite { id: id.to_owned(), x, y, w, h }))
    }

    /// A line of text, in ARGB, with the game's shadow.
    #[must_use]
    pub fn text(text: &str, x: i32, y: i32, argb: u32) -> Self {
        Self(host::Element::Text(host::Text { x, y, argb, text: text.to_owned() }))
    }

    /// An item's icon (`minecraft:diamond`), 16 × 16.
    #[must_use]
    pub fn item(id: &str, x: i32, y: i32) -> Self {
        Self(host::Element::Item(host::Item { id: id.to_owned(), x, y }))
    }
}

#[doc(hidden)]
pub fn __init(init: fn(&mut Client)) {
    init(&mut Client { _private: () });
}

#[doc(hidden)]
pub fn __on_key(key: u32, pressed: bool) {
    HANDLERS.with_borrow(|h| {
        if let Some(f) = h.keys.get(&key) {
            f(&Ctx { _private: () }, pressed);
        }
    });
}

#[doc(hidden)]
pub fn __on_message(channel: &str, data: &[u8]) {
    HANDLERS.with_borrow(|h| {
        if let Some(f) = h.messages.get(channel) {
            f(&Ctx { _private: () }, data);
        }
    });
}

#[doc(hidden)]
pub fn __on_screen(screen: u32, open: bool) {
    HANDLERS.with_borrow(|h| {
        if let Some(f) = h.screens.get(&screen) {
            f(&Ctx { _private: () }, open);
        }
    });
}

#[doc(hidden)]
pub fn __on_tick() {
    HANDLERS.with_borrow(|h| {
        if let Some(f) = &h.tick {
            f(&Ctx { _private: () });
        }
    });
}

/// Exports the part, with `init` registering its handlers.
#[macro_export]
macro_rules! main {
    ($init:path) => {
        #[doc(hidden)]
        struct __WeldClient;
        impl $crate::bindings::Guest for __WeldClient {
            fn init() {
                $crate::__init($init);
            }
            fn on_key(key: u32, pressed: bool) {
                $crate::__on_key(key, pressed);
            }
            fn on_message(channel: ::std::string::String, data: ::std::vec::Vec<u8>) {
                $crate::__on_message(&channel, &data);
            }
            fn on_screen(screen: u32, open: bool) {
                $crate::__on_screen(screen, open);
            }
            fn on_tick() {
                $crate::__on_tick();
            }
        }
        $crate::bindings::__export_world!(__WeldClient with_types_in $crate::bindings);
    };
}
