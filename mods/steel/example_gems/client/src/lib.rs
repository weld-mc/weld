//! Example Gems' client part (step 8f): runs in the player's game, in Weld Client, once they say it may.
//!
//! For 8f-3's test, it uses each thing a part can do: while the ruby sense key (K) is held, the player's position
//! from the snapshot, refreshed every 5 ticks; over the Ruby Polisher's screen, a line saying it's there. (The
//! polisher's sparkle replaces this in 8f-5.)
use std::cell::Cell;
use weld_client_mod::prelude::*;

thread_local! {
    static SENSING: Cell<bool> = const { Cell::new(false) };
}

fn show(ctx: &Ctx) {
    if !SENSING.get() {
        ctx.hud(0, Anchor::TopCenter, 0, 56, &[]);
        return;
    }
    let p = ctx.player();
    let line = format!("client code: {:.1} {:.1} {:.1}", p.x, p.y, p.z);
    ctx.hud(0, Anchor::TopCenter, 0, 56, &[Element::rect(0, 0, 6 * line.len() as i32, 11, 0x80_000000), Element::text(&line, 2, 2, 0xFF_FFFF55)]);
}

fn init(c: &mut Client) {
    c.on_key("sense", |ctx, pressed| {
        SENSING.set(pressed);
        show(ctx);
    });
    c.on_tick(5, show);
    c.on_screen("polisher", |ctx, open| {
        if open {
            ctx.screen(&[Element::text("Example Gems' client code is running", 0, -12, 0xFF_FFFF55)]);
        }
    });
}

weld_client_mod::main!(init);
