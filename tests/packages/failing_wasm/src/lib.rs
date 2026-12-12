//! A test package (step 6d): two blocks whose hooks fail, one each way a WebAssembly mod can.
//! - `loop_block`: breaking it runs an `on_drops` that never returns; Weld stops it at tick_limit_ms.
//! - `panic_block`: right-clicking it runs an `on_used` that panics.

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
}

weld_mod::export!(register);
