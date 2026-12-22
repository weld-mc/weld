//! Example Gems' client part (step 8f): runs in the player's game, in Weld Client, once they say it may.
//!
//! When the Ruby Polisher finishes a ruby, its server part sends `polished`; this part plays a sparkle over the
//! output slot for a second (five frames, out and back), if the polisher's screen is open and the server's `polish_sparkle` setting is on.
use std::cell::Cell;
use weld_client_mod::prelude::*;

/// Where the polisher's output slot is (its layout's `output`, from the screen's top-left).
const OUTPUT: (i32, i32) = (116, 35);
/// The frames, two ticks each: grows to the brightest, then fades.
const FRAMES: [u8; 10] = [0, 1, 2, 3, 4, 4, 3, 2, 1, 0];

thread_local! {
    static OPEN: Cell<bool> = const { Cell::new(false) };
    /// The frame to show next, while sparkling.
    static FRAME: Cell<Option<usize>> = const { Cell::new(None) };
}

fn step(ctx: &Ctx) {
    let Some(i) = FRAME.get() else { return };
    if !OPEN.get() || i >= FRAMES.len() {
        FRAME.set(None);
        ctx.screen(&[]);
        return;
    }
    let sprite = format!("example_gems:sparkle_{}", FRAMES[i]);
    ctx.screen(&[Element::sprite(&sprite, OUTPUT.0, OUTPUT.1, 16, 16)]);
    FRAME.set(Some(i + 1));
}

fn init(c: &mut Client) {
    c.on_screen("polisher", |_, open| {
        OPEN.set(open);
        FRAME.set(None);
    });
    c.on_message("polished", |ctx, _| {
        if ctx.setting::<bool>("polish_sparkle").unwrap_or(true) {
            FRAME.set(Some(0));
            step(ctx);
        }
    });
    c.on_tick(2, step);
}

weld_client_mod::main!(init);
