//! A test package (steps 6b, 6d): the same registration a woven mod would do, built as WebAssembly, with
//! declared drops sent as loot nodes.

use weld_mod::loot::correct_tool;
use weld_mod::prelude::*;

pub fn register(reg: &mut Registrar) {
    weld_mod::log::info(&format!("registering as {}", reg.owner()));
    let block = reg
        .block("glow_block")
        .copy_of("minecraft:glowstone")
        .looks_like("minecraft:sea_lantern")
        .strength(1.0)
        .mined_with(Tool::Pickaxe, Tier::Wood)
        .drops(Loot::new().when(correct_tool(), |l| l.item("hello_wasm:glow_dust").count(2..=4).fortune_uniform(1)))
        // Right-clicked with a stick: says so in chat, with what's around it (step 6d's hooks).
        .on_used(|ctx| {
            if !ctx.held().is("minecraft:stick") {
                return Used::Pass;
            }
            let p = ctx.pos();
            let below = ctx.block_at(weld_mod::hooks::Pos { y: p.y - 1, ..p }).block();
            // One count for the whole mod, kept between calls (`ModState`, as woven mods use it).
            static HUMS: ModState<u32> = ModState::new(0);
            let n = HUMS.with(|n| {
                *n += 1;
                *n
            });
            ctx.tell_player(&format!("The glow block hums at {} {} {}, above {below} (hum {n}).", p.x, p.y, p.z));
            Used::Handled
        })
        // Broken with shears: a pile of vanilla glowstone dust instead of the declared drops.
        .on_drops(|ctx| {
            if ctx.tool().is("minecraft:shears") {
                Drops::items([("minecraft:glowstone_dust", 9)])
            } else {
                Drops::Default
            }
        })
        .register();
    reg.block_item(block);
    reg.block_tag("minecraft:mineable/pickaxe", block);
    reg.item("glow_dust").copy_of("minecraft:glowstone_dust").name("Glow Dust").register();
}

weld_mod::export!(register);
