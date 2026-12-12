//! A test package (step 6d): two blocks whose hooks fail, one each way a WebAssembly mod can.
//! - `loop_block`: breaking it runs an `on_drops` that never returns; Weld stops it at tick_limit_ms.
//! - `panic_block`: right-clicking it runs an `on_used` that panics.
//! - `toggle_block` (step 7a): its `on_placed` changes its own state on every change, so placing it starts a chain
//!   of changes that never ends on its own. Weld stops it at the limit with a warning; the mod doesn't fail.

use weld_mod::prelude::*;

pub fn register(reg: &mut Registrar) {
    let looping = reg
        .block("loop_block")
        .copy_of("minecraft:stone")
        .looks_like("minecraft:crying_obsidian")
        .on_drops(|_| {
            let mut n = 0u64;
            loop {
                n = std::hint::black_box(n.wrapping_add(1));
            }
        })
        .register();
    reg.block_item(looping);
    let panicking = reg
        .block("panic_block")
        .copy_of("minecraft:stone")
        .looks_like("minecraft:magma_block")
        .on_used(|_| panic!("this hook fails on purpose"))
        .register();
    reg.block_item(panicking);
    let toggling = reg
        .block("toggle_block")
        .copy_of("minecraft:redstone_lamp")
        .on_placed(|ctx| {
            let lit = ctx.state().property("lit").as_deref() == Some("true");
            if let Some(next) = ctx.state().with("lit", if lit { "false" } else { "true" }) {
                ctx.world().set_block(ctx.pos(), next);
            }
        })
        .register();
    reg.block_item(toggling);
}

weld_mod::export!(register);
