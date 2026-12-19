//! hello_wasm's client part (8f): the smallest one that uses each kind of handler, for the build's checks and
//! the bundle; Weld Client runs it from 8f-3.
use weld_client_mod::prelude::*;

fn init(c: &mut Client) {
    c.on_key("wave", |ctx, pressed| {
        let text = if pressed { "waving" } else { "" };
        ctx.hud(0, Anchor::TopCenter, 0, 40, &[Element::text(text, 0, 0, 0xFF_FFFFFF)]);
    });
    c.on_message("hello", |ctx, data| ctx.log(&format!("the server said hello ({} bytes)", data.len())));
}

weld_client_mod::main!(init);
