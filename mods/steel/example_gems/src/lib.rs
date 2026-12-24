//! Example Gems: a ruby ore, a ruby, a ruby lamp, a ruby candy, a ruby polisher with its own screen, and a ruby
//! block with its recipes as data files. Written against `weld_mod` only (`mode = "api"`), so the same source is woven into the server or built as a WebAssembly package (`weld mod build`); Weld's tests
//! check the two give the same content and pass the same Flint test. With Weld Client players see them as they
//! are (textures in `assets/`); without it, the server requires Weld Client by default.

use weld_mod::hooks::Hand;
use weld_mod::prelude::*;

/// How long the polisher's hum is, in ticks.
const HUM_TICKS: i32 = 20;

pub fn register(reg: &mut Registrar) {
    // Step 9e's settings: Weld keeps them in `config/weld/example_gems.toml`, each under its help and limits.
    let sense_radius = reg.setting("sense_radius", 8).range(1, 16).help("How far ruby sense (the K key) reaches, in blocks.").register();
    let vein_size =
        reg.setting("vein_size", 16).range(0, 64).help("The most ruby ore one swing of the ruby pickaxe mines after the first; 0 turns it off.").register();
    let polish_ticks = reg.setting("polish_ticks", 60).range(1, 1200).help("How long the Ruby Polisher takes per ruby, in ticks (20 are a second).").register();
    // Only the client part uses this one: `.synced()` sends it there, now and after every change.
    reg.setting("polish_sparkle", true).help("Whether a finished ruby sparkles in the polisher's screen.").synced().register();
    // The polisher's screen is built with it, so it's the value the server started with: a change needs a restart.
    let polish_ticks = polish_ticks.get();

    // Diamond ore's settings and behaviour (its experience), mined like it, dropping a ruby: itself with
    // silk touch, more with fortune, nothing with the wrong tool.
    let ore = reg
        .block("ruby_ore")
        .copy_of("minecraft:diamond_ore")
        .looks_like("minecraft:redstone_ore")
        .strength(4.0)
        .vanilla_behavior()
        .mined_with(Tool::Pickaxe, Tier::Iron)
        .drops(Loot::ore("example_gems:ruby"))
        .register();
    reg.block_item(ore);
    // An ore like any other: its tags are data files (`data/c/tags/...`, as a Fabric mod ships them), so mods
    // that work on ores (Ore Pieces) find it in `c:ores`, which includes `#c:ores/ruby`.
    // Step 9h: the world has it, in new chunks: about six small veins in each, most around y -8, in stone and deepslate alike.
    reg.ore("ruby_ore")
        .replaces("#minecraft:stone_ore_replaceables", "ruby_ore")
        .replaces("#minecraft:deepslate_ore_replaceables", "ruby_ore")
        .vein(5)
        .per_chunk(6)
        .between(-48, 32)
        .register();
    // Step 9h-3: two buildings saved with a structure block (`data/example_gems/structure/`). A shrine in forests, about one
    // in 24 by 24 chunks, its chest filled from `chests/ruby_shrine`; and a stall that plains villages may build as a house.
    reg.building("ruby_shrine").in_biomes("#minecraft:is_forest").every(24).register();
    reg.add_to_pool("minecraft:village/plains/houses", "gem_stall", 10);
    // Step 9j: two biomes. A grove in place of a tenth of the forests, and caves under a part of the overworld, with more rubies.
    reg.biome("ruby_grove")
        .copy_of("minecraft:forest")
        .instead_of("#minecraft:is_forest", 0.1)
        .grass(0xb0_40_60)
        .leaves(0xd0_50_70)
        .sky(0xe0_a0_b8)
        .fog(0xf0_c8_d8)
        .creature("minecraft:cow", 20, 2..=4)
        .ground("minecraft:grass_block", "minecraft:packed_mud", 3)
        .sea_floor("minecraft:red_sand", "minecraft:red_sandstone", 3)
        .register();
    reg.biome("ruby_caves")
        .copy_of("minecraft:dripstone_caves")
        .in_caves(0.15)
        .in_caves_of("ruby_depths", 0.6)
        .fog(0x3a_0a_18)
        .water(0xc0_30_4a)
        .generate("ruby_ore_rich", Step::UndergroundOres)
        .replaces("minecraft:stone", "minecraft:tuff")
        .register();
    // And a dimension with both. It has hills of its own under a red night. A frame of ruby blocks lit with a ruby leads there.
    reg.dimension("ruby_depths")
        .land(Land::Overworld)
        .biome("ruby_grove", 3)
        .biome("minecraft:dark_forest", 1)
        .replaces("minecraft:stone", "minecraft:granite")
        .sky(0x20_00_08)
        .fog(0x40_10_18)
        .night()
        .portal(Portal::frame("ruby_block").lit_with("ruby").color(0xd0_20_40))
        .register();
    reg.on_dimension_changed(|ev| {
        if ev.to() == "example_gems:ruby_depths" {
            ev.tell_player("It is always night in the Ruby Depths.");
        }
    });
    reg.ore("ruby_ore_rich")
        .replaces("#minecraft:stone_ore_replaceables", "ruby_ore")
        .replaces("#minecraft:deepslate_ore_replaceables", "ruby_ore")
        .vein(8)
        .per_chunk(20)
        .between(-56, 56)
        .even()
        .in_biomes("example_gems:ruby_caves")
        .register();
    // Settings beyond the copy's (players with Weld Client get them too): rubies stack to 16 and survive lava.
    reg.item("ruby").copy_of("minecraft:diamond").looks_like("minecraft:emerald").stack_size(16).fire_resistant().trim_material("example_gems:ruby").register();

    // A migration example: say an earlier version had `old_ruby_lamp`, a copy of glowstone (no properties).
    // Now it's `ruby_lamp`, a copy of the redstone lamp, which has `lit`: old saves still load, unlit.
    // It lights from redstone like the lamp it copies, and glows a little while dark; it drops itself. Right-clicking it with a stick
    // tells you whether it's lit, and counts the checks (a hook); with anything else, it's used as usual.
    let lamp = reg
        .block("ruby_lamp")
        .copy_of("minecraft:redstone_lamp")
        .light(6)
        .light_when("lit", "true", 15)
        .vanilla_behavior()
        .drops(Loot::itself())
        .on_used(|ctx| {
            if !ctx.held().is("minecraft:stick") {
                return Used::Pass;
            }
            let lit = ctx.state().property("lit").is_some_and(|v| v == "true");
            let hand = if ctx.hand() == Hand::Main { "main" } else { "off" };
            // The mod's own state: how often a lamp was checked, since the server started.
            static CHECKS: ModState<u32> = ModState::new(0);
            let n = CHECKS.with(|n| {
                *n += 1;
                *n
            });
            ctx.tell_player(&format!(
                "The ruby lamp is {} ({}, {} hand; check {n}).",
                if lit { "lit" } else { "dark" },
                ctx.player_name(),
                hand
            ));
            Used::Handled
        })
        .register();
    reg.block_item(lamp);
    reg.migrate_rename("old_ruby_lamp", lamp);
    reg.migrate_property(lamp, "lit", "false");

    // Sugar you can eat: a food setting on an item that isn't food, drawn with sugar's model.
    reg.item("ruby_candy").copy_of("minecraft:sugar").model("minecraft:item/sugar").food(3, 0.4).register();

    // The Ruby Polisher (steps 8c and 9f): a screen described by data, drawn by Weld Client, whose slots and arrow the
    // block keeps: rubies stay in it when the screen closes and across restarts, and drop when it's broken. Shift-clicks
    // go where vanilla's furnace sends them. The polishing is the block's own work, so it goes on with the screen closed.
    reg.item("polished_ruby").copy_of("minecraft:diamond").looks_like("minecraft:emerald").stack_size(16).fire_resistant().register();
    // Step 9c-2's block data: each polisher counts the rubies it polished; breaking it loses the count.
    let polished = reg.block_data::<u32>("polished");
    // Step 9g-1: its hum, `assets/example_gems/sounds/polish_hum.ogg`; Weld writes the `sounds.json`.
    let hum = reg.sound("polish_hum").subtitle("Polisher hums").register();
    // Step 9g-2: its sparkle, `textures/particle/ruby_sparkle.png`.
    let sparkle = reg.particle("ruby_sparkle").glows().rises().fades().size(0.15).lasts(25).register();
    // Step 9l-7: what it polishes are files, `data/example_gems/recipe/polishing/*.json`; other mods can add theirs.
    let polishing = reg.recipe_kind("polishing").inputs(1..=1).register();
    let polisher = reg
        .menu("polisher")
        .slot("input", 56, 35)
        .accepts_recipe(polishing)
        .slot("output", 116, 35)
        .take_only()
        .player_inventory(8, 84)
        .shift_click("input", "player", Fill::Forward)
        .shift_click("output", "player", Fill::Backward)
        .shift_click("player", "input", Fill::Forward)
        .inventory_hotbar_fallback()
        .progress("progress", 79, 34, 24, 17, "minecraft:container/furnace/burn_progress")
        .max(polish_ticks)
        .button("polish", 52, 58, 72, 20)
        .label("Polish")
        .on_button(|ctx, button| {
            if button == "polish" && ctx.data("progress") == 0 && ctx.count("input") > 0 {
                ctx.set_data("progress", 1);
            }
        })
        .register();
    let station = reg
        .block("ruby_polisher")
        .copy_of("minecraft:polished_andesite")
        .looks_like("minecraft:smithing_table")
        .name("Ruby Polisher")
        .strength(2.5)
        .mined_with(Tool::Pickaxe, Tier::Wood)
        // Its drops are a data file, `data/example_gems/loot_table/blocks/ruby_polisher.json`: itself, with the name it was given.
        .keeps(polisher)
        // Step 9f-6: the ruby being polished and the finished one lie on top, for everyone to see.
        .shows("input", 0.3, 1.0, 0.5)
        .size(0.4)
        .flat()
        .shows("output", 0.7, 1.0, 0.5)
        .size(0.4)
        .flat()
        .on_used(move |ctx| {
            if ctx.hand() == Hand::Main {
                let n = polished.get(&ctx.world(), ctx.pos()).unwrap_or(0);
                ctx.tell_player(&format!("This polisher has polished {n} rubies."));
            }
            Used::Pass // the screen it keeps opens by itself
        })
        // Its work, whether or not anyone looks: the button starts a ruby, and it's polished when the bar is full.
        .on_block_tick(move |ctx| match ctx.data("progress") {
            // Nothing to do until something changes; but beside a Ruby Crate it takes a ruby from it once a second.
            0 => match sides(ctx.pos()).into_iter().find(|p| ctx.block_at(*p).is("example_gems:ruby_crate")) {
                Some(beside) if ctx.count("input") < 16 => {
                    ctx.world().move_items(beside, ctx.pos(), "example_gems:ruby", 1);
                    ctx.sleep_for(20);
                }
                _ => ctx.sleep(),
            },
            _ if ctx.count("input") == 0 => ctx.set_data("progress", 0), // the ruby was taken out
            n if n < polish_ticks => {
                if n % HUM_TICKS == 1 {
                    ctx.world().sound(ctx.pos(), hum).volume(0.4).play();
                }
                if n % 4 == 1 {
                    ctx.world().particles(ctx.pos(), sparkle).at(0.5, 1.2, 0.5).spread(0.2).speed(0.01).send();
                }
                ctx.set_data("progress", n + 1);
            }
            _ => {
                // With a full output it waits here, the bar full.
                if ctx.recipe(polishing, &["input"]).is_some_and(|r| ctx.craft(&r, "output")) {
                    ctx.set_data("progress", 0);
                    ctx.send_to_viewers("polished", &[]); // the client part's sparkle
                    polished.update(&ctx.world(), ctx.pos(), |n| *n.get_or_insert(0) += 1);
                }
            }
        })
        .register();
    reg.block_item(station);
    reg.block_tag("minecraft:mineable/pickaxe", station);

    // Ruby sense (step 8d): hold K to sense ruby ore within 8 blocks (`sense_radius`). A HUD bar fills the closer the nearest
    // one is, and a line of text counts them, updated twice a second while held; letting go hides both. Players with Weld Client see the key in
    // Controls (under "Gems") and can rebind it.
    let closeness = reg.hud("sense_bar").bar("example_gems:hud/sense_bar").at(Anchor::TopCenter, 0, 24).register();
    let count = reg.hud("sense_text").text(48).at(Anchor::TopCenter, 0, 32).register();
    let show = move |ctx: &KeyContext<'_>| {
        let radius = sense_radius.get();
        let (found, nearest) = sense(&ctx.world(), ctx.pos(), radius);
        ctx.hud().set(closeness, nearest.map_or(0.0, |d| 1.0 - d / (radius as f32 + 1.0)));
        ctx.hud().set_text(count, &match found {
            0 => "No ruby ore nearby".to_owned(),
            1 => "1 ruby ore nearby".to_owned(),
            n => format!("{n} ruby ores nearby"),
        });
    };
    reg.key("sense")
        .name("Sense rubies")
        .default_key("key.keyboard.k")
        .on_pressed(show)
        .on_held(10, show)
        .on_released(move |ctx| {
            ctx.hud().hide(closeness);
            ctx.hud().hide(count);
        })
        .register();

    // A storage block of nine rubies. Its drops (`loot_table/blocks/ruby_block.json`), its recipes (both ways,
    // and smelting the ore) and its `c:storage_blocks` tags are data files (`data/`), as a Fabric mod ships
    // them.
    // Walking on it chimes, one of two sounds each time (`ruby_step_1.ogg`, `ruby_step_2.ogg`); the rest is amethyst's.
    let step = reg.sound("ruby_step").subtitle("Ruby chimes").register();
    let block = reg
        .block("ruby_block")
        .copy_of("minecraft:emerald_block")
        .looks_like("minecraft:redstone_block")
        .sounds(BlockSounds::of("minecraft:amethyst_block").step(step))
        .mined_with(Tool::Pickaxe, Tier::Iron)
        .register();
    reg.block_item(block);

    // The Ruby Crate (step 9f-4): 27 slots in one call, and like a shulker box it keeps its items when it's broken, so
    // it can be carried full. A Ruby Polisher beside it takes its rubies from it.
    let inside = reg
        .menu("crate")
        .slots("items", 8, 18, 9, 3)
        .player_inventory(8, 84)
        .shift_click("items", "player", Fill::Backward)
        .shift_click("player", "items", Fill::Forward)
        .register();
    let ruby_crate = reg
        .block("ruby_crate")
        .copy_of("minecraft:oak_planks")
        .looks_like("minecraft:crafting_table")
        .drops(Loot::itself())
        .keeps(inside)
        .keeps_items_when_broken()
        // Step 9m-1: and a right-click in the air opens it without putting it down.
        .opens_in_hand()
        .register();
    reg.block_item(ruby_crate);
    reg.block_tag("minecraft:mineable/axe", ruby_crate);

    // Its creative tab, for players with Weld Client: all of the mod's items, a ruby on the tab.
    reg.creative_tab().icon("ruby").name("Gems");

    // The loot event (step 7c): dungeon chests sometimes hold one to three rubies.
    reg.on_loot(|ev| {
        if ev.table() == "minecraft:chests/simple_dungeon" && ev.chance(0.5) {
            let n = ev.between(1, 3);
            ev.add("example_gems:ruby", n);
        }
    });

    // Step 9b's events. A ruby in the off hand halves fall damage.
    reg.on_entity_damage(|ev| {
        if ev.damage_type() == "minecraft:fall" && ev.entity().off_hand() == "example_gems:ruby" {
            ev.set_amount(ev.amount() / 2.0);
        }
        Verdict::Allow
    });
    // A player who dies is told where, to find their things.
    reg.on_entity_death(|ev| {
        let who = ev.entity();
        if who.is_player() {
            let p = who.pos();
            ev.tell(&who.uuid(), &format!("You died at {} {} {}.", p.x, p.y, p.z));
        }
    });
    reg.on_server_started(|ev| weld_mod::log::info(&format!("Example Gems: the rubies are ready (tick {})", ev.tick())));
    reg.on_server_stopping(|ev| weld_mod::log::info(&format!("Example Gems: goodbye to {} players", ev.players().len())));

    // The ruby pickaxe: an iron pickaxe (its look, recipe and `minecraft:pickaxes` tag are files) that mines a
    // whole ruby vein. Each block is broken as the player, at their next tick: the pickaxe wears per block and
    // the drops, fortune and protection mods all apply. `by_mod` skips the breaks it queued itself.
    reg.item("ruby_pickaxe").copy_of("minecraft:iron_pickaxe").register();
    // Step 9k-1: it counts what it mined, in the item itself. A right-click in the air tells.
    let blocks = reg.item_data::<u32>("blocks");
    reg.on_block_broken(move |ev| {
        if ev.tool().is("example_gems:ruby_pickaxe") {
            blocks.update(&ev.tool(), |n| *n.get_or_insert(0) += 1);
        }
    });
    reg.on_item_use(move |ev| {
        if ev.held().is("example_gems:ruby_pickaxe") {
            ev.tell_player(&format!("This pickaxe has mined {} blocks.", blocks.get(&ev.held()).unwrap_or(0)));
        }
        UseVerdict::Pass
    });
    // Step 9d-2: a server can take vein mining away (deny `example_gems.vein_mine`); the block itself still breaks.
    let vein_mine = reg.permission("vein_mine").everyone();
    reg.on_block_broken(move |ev| {
        if ev.by_mod() || !ev.state().is("example_gems:ruby_ore") || !ev.tool().is("example_gems:ruby_pickaxe") || !ev.allowed(&vein_mine) {
            return;
        }
        for pos in vein(&ev.world(), ev.pos(), vein_size.get()) {
            ev.break_block_as_player(pos);
        }
    });

    // Step 9g-3's attributes: gem luck, one more ruby per ore for each point, which the Ruby Charm gives from the off hand,
    // with two hearts. And health may go past vanilla's 1024, which `/gems hearts` shows.
    let luck = reg.attribute("gem_luck").range(0.0, 10.0).on_players().register();
    reg.change_attribute("minecraft:max_health").range(1.0, 4096.0).register();
    reg.item("ruby_charm")
        .copy_of("minecraft:emerald")
        .model("minecraft:item/heart_of_the_sea")
        .stack_size(1)
        .modifier(luck, Change::Add, 2.0, WornIn::OffHand)
        .modifier("minecraft:max_health", Change::Add, 4.0, WornIn::OffHand)
        // Step 9k-4: or worn, which leaves the off hand free.
        .extra_slot("charm", |w| w.modifier(luck, Change::Add, 2.0).modifier("minecraft:max_health", Change::Add, 4.0).only_one())
        .register();
    // Step 9k-4: a ring, worn in an extra slot; two hearts each, on two fingers. A right-click puts it on.
    reg.extra_slot("ring").count(2).register();
    reg.item("ruby_ring")
        .copy_of("minecraft:gold_nugget")
        .stack_size(1)
        .extra_slot("ring", |w| w.modifier("minecraft:max_health", Change::Add, 4.0))
        .register();
    reg.on_block_broken(move |ev| {
        let more = ev.player().attribute(luck).unwrap_or(0.0) as i32;
        let tool = ev.tool();
        if more > 0 && ev.state().is("example_gems:ruby_ore") && tool.in_tag("minecraft:pickaxes") && tool.enchantment("minecraft:silk_touch") == 0 {
            ev.world().drop_items(ev.pos(), [("example_gems:ruby", more)]);
        }
    });

    // Step 9g-4's effect and potion: using a polished ruby gives Ruby Sight for 30 seconds: a sparkle around you, one more
    // gem luck, and a line above the hotbar with the way to the nearest ruby ore, each second. Milk ends it, as any effect.
    // The potion of it lasts three minutes (creative inventory, or `/give`: there's no brewing in SteelMC yet).
    let sight = reg
        .effect("ruby_sight")
        .beneficial()
        .color(0xE0_11_5F)
        .changes(luck, Change::Add, 1.0)
        .every(20, move |ctx| {
            let line = match sense(&ctx.world(), ctx.pos(), sense_radius.get()).1 {
                Some(far) => format!("The nearest ruby ore is {far:.0} blocks away"),
                None => "No ruby ore nearby".to_owned(),
            };
            ctx.entity().show_above_hotbar(&line);
            ctx.world().particles(ctx.pos(), sparkle).count(5).spread(0.5).send();
        })
        .on_end(|ctx| ctx.entity().show_above_hotbar("Your ruby sight fades"))
        .register();
    let _ = reg.potion("ruby_sight").effect(sight, 3600, 1).register();
    reg.on_item_use(move |ev| {
        if !ev.held().is("example_gems:polished_ruby") {
            return UseVerdict::Pass;
        }
        ev.player().give_effect(sight, 600, 1);
        UseVerdict::Handled
    });

    // Step 9g-5's enchantment and damage type, both files. Gem Finder, from the enchanting table, on a pickaxe: one more
    // ruby per ore for each level. It has no effects in its file, so all of it is here.
    reg.enchantment_code("example_gems:gem_finder").on_block_broken(|ev, level| {
        if ev.state().is("example_gems:ruby_ore") {
            ev.world().drop_items(ev.pos(), [("example_gems:ruby", level as i32)]);
        }
    });
    // Standing on a Ruby Polisher hurts, and who dies of it is told so (`lang/en_us.json`).
    reg.on_player_tick(|ev| {
        let at = ev.pos();
        if ev.world().block_at(Pos { y: at.y - 1, ..at }).is("example_gems:ruby_polisher") {
            ev.player().hurt("example_gems:polisher", 1.0);
        }
    });

    // Step 9g-6: a music disc. The sound is all it needs: Weld makes the song from it. A ruby is a trim material (above), and
    // recipes give iron armor with a ruby trim and a banner with the mod's own pattern (files; SteelMC has no smithing table
    // or loom yet).
    let tune = reg.sound("ruby_tune").register();
    reg.item("ruby_disc").copy_of("minecraft:music_disc_cat").plays(tune).register();

    // Step 9c's saved data: each player's mined ruby ore, and everyone's, kept across restarts and told on
    // joining.
    let mined = reg.player_data::<u32>("rubies_mined");
    let everyone = reg.server_data::<u32>("rubies_mined");
    reg.on_block_broken(move |ev| {
        if ev.state().is("example_gems:ruby_ore") {
            mined.update(&ev.player_id(), |n| *n.get_or_insert(0) += 1);
            // Step 9h-4: an advancement only code gives. It's given once, however often this asks.
            if mined.get(&ev.player_id()).unwrap_or(0) >= 10 {
                ev.player().award("example_gems:ruby_miner");
            }
            everyone.update(&ev.world(), |n| *n.get_or_insert(0) += 1);
        }
    });
    reg.on_player_joined(move |ev| {
        let (mine, all) = (mined.get(&ev.player_id()).unwrap_or(0), everyone.get(&ev.world()).unwrap_or(0));
        ev.tell_player(&format!("You have mined {mine} ruby ore (everyone: {all})."));
    });

    // Step 9h-2: rubies in village smiths' chests, and now and then on a blaze (more often with Looting). The shrine's own
    // table is a file, `loot_table/chests/ruby_shrine.json`; `/gems treasure` drops one roll of it.
    reg.change_loot("minecraft:chests/village/village_weaponsmith", Loot::current().chance(0.5, |l| l.item("example_gems:ruby").count(1..=3)));
    reg.change_loot(
        "minecraft:entities/blaze",
        Loot::current().chance_by_level("minecraft:looting", [0.05, 0.1, 0.15, 0.2], |l| l.item("example_gems:ruby")),
    );

    // Step 9h-4: the advancements are files (`advancement/`). `first_ruby` and `shrine_finder` are earned by playing.
    reg.on_advancement(|ev| {
        if ev.name() == "example_gems:first_ruby" {
            ev.tell_player("Keep a ruby in your off hand for softer landings.");
        }
    });

    // Step 9d's commands: `/gems` (or `/rubies`) tells your count and everyone's; `/gems reset <player>` sets a
    // player's back to 0, for ops or a group given `example_gems.command.gems.reset`.
    reg.command("gems")
        .everyone()
        .alias("rubies")
        .executes(move |cmd| {
            let all = everyone.get(&cmd.source_world()).unwrap_or(0);
            let Some(id) = cmd.player_id() else {
                cmd.reply(&format!("Everyone has mined {all} ruby ore."));
                return Ok(i32::try_from(all).unwrap_or(i32::MAX));
            };
            let mine = mined.get(&id).unwrap_or(0);
            cmd.reply(&format!("You have mined {mine} ruby ore (everyone: {all})."));
            Ok(i32::try_from(mine).unwrap_or(i32::MAX))
        })
        .then(literal("reset").needs_permission().then(argument("player", Arg::player()).executes(move |cmd| {
            let who = cmd.player("player")?;
            mined.remove(&who.id);
            cmd.reply_admins(&format!("Reset {}'s ruby count.", who.name));
            Ok(1)
        })))
        .then(literal("luck").executes(move |cmd| {
            let Some(me) = cmd.source_player() else { return Err(cmd.fail("Only players have gem luck.")) };
            let luck = me.attribute(luck).unwrap_or(0.0);
            cmd.reply(&format!("Your gem luck is {luck}: each ruby ore drops that many more rubies."));
            Ok(luck as i32)
        }))
        .then(literal("treasure").needs_permission().executes(|cmd| {
            cmd.source_world().drop_loot(cmd.source_pos(), "example_gems:chests/ruby_shrine");
            cmd.reply("A shrine's treasure.");
            Ok(1)
        }))
        // Hearts of your own, over restarts and death; 0 takes them off again.
        .then(literal("hearts").needs_permission().then(argument("more", Arg::int(0, 1500)).executes(|cmd| {
            let more = cmd.int("more")?;
            let Some(me) = cmd.source_player() else { return Err(cmd.fail("Only players have hearts.")) };
            if more == 0 {
                me.unchange("minecraft:max_health", "hearts");
            } else {
                me.change("minecraft:max_health", "hearts", Change::Add, f64::from(more) * 2.0);
                me.heal(more as f32 * 2.0);
            }
            cmd.reply(&format!("You have {more} more hearts."));
            Ok(more)
        })))
        .register();

    // Step 9i: a ruby golem, from its egg or `/summon example_gems:ruby_golem`. It strolls about, fights blazes and whoever hits it, and
    // drops a few rubies. It guards the place where it was made and goes back there, mends itself slowly, and a ruby mends it at once.
    let home = reg.entity_data::<(i32, i32, i32)>("home");
    reg.mob("ruby_golem")
        .size(1.4, 2.7)
        .health(60.0)
        .attack(8.0)
        .armor(4.0)
        .attribute("minecraft:knockback_resistance", 0.8)
        .xp(5)
        .sounds(MobSounds::of("minecraft:iron_golem"))
        .goals(|g| g.float().melee(1.0).orders().stroll(0.6).look_at_players(6.0).look_around())
        .targets(|t| t.who_hurt_me().nearest("minecraft:blaze"))
        .drops(Loot::new().item("example_gems:ruby").count(1..=3))
        .spawn_egg()
        // A few live in the mountains, and a new one comes now and then where there's none left.
        .spawn(Spawn::in_biomes("#minecraft:is_mountain").in_new_chunks(2.0).up_to(1).every(300))
        .on_tick(100, move |ctx| {
            let (me, at) = (ctx.me(), ctx.pos());
            me.heal(1.0);
            // Step 9l-9: whom it can't reach gets a dart.
            if let Some(target) = me.target().filter(|t| t.exact_pos().distance(me.exact_pos()) > 5.0) {
                me.throw_at(Item::new("example_gems:ruby_dart"), &target);
            }
            let Some((x, y, z)) = home.get(&me) else { return home.set(&me, (at.x, at.y, at.z)) };
            if me.target().is_none() && (at.x - x).abs().max((at.z - z).abs()) > 12 {
                me.walk_to(Pos { x, y, z }, 1.0);
            }
        })
        .on_use(|ctx| {
            let me = ctx.me();
            let hurt = me.health() < me.attribute("minecraft:max_health").map(|most| most as f32);
            if !hurt || !ctx.held().is("example_gems:ruby") || ctx.take_held(1) == 0 {
                return false;
            }
            me.heal(15.0);
            me.look_at(&ctx.player().uuid());
            ctx.world().sound(ctx.pos(), "minecraft:entity.iron_golem.repair").play();
            true
        })
        // Step 9l-9: any other click gets on its shoulders, and it goes where its rider walks.
        .rideable(0.5)
        .seat(2.5, -0.3)
        // Its walk, its blow and its end play by themselves; this one when it's hit.
        .on_hurt(|ev| ev.entity().play("shiver"))
        .register();

    // And a ruby beetle, an animal: it follows whoever holds a ruby, an apple or sweet berries, and two that were fed have a young one.
    reg.animal("ruby_beetle")
        .size(0.8, 0.5)
        .health(6.0)
        .sounds(MobSounds::of("minecraft:silverfish"))
        .food("#example_gems:beetle_food")
        .goals(|g| g.like_a_cow())
        // Step 9l-9: a grown one is stronger than it looks, and flies with who sits on it.
        .rideable(1.2)
        .flies_ridden()
        .seat(0.45, 0.0)
        .drops(Loot::new().chance(0.25, |l| l.item("example_gems:ruby")))
        .spawn_egg()
        .spawn(Spawn::in_biomes("#minecraft:is_forest").in_new_chunks(4.0).group(2..=4))
        .register();

    // Step 9l-1: blocks of vanilla's kinds. A door is a copy of a door: it opens by hand and by redstone, mobs know it, its item places
    // both halves and it drops once. A flower is a copy of a flower: it stands on grass, and bees like it.
    let door = reg
        .block("ruby_door")
        .copy_of("minecraft:oak_door")
        .sounds(BlockSounds::of("minecraft:amethyst_block"))
        .mined_with(Tool::Pickaxe, Tier::Wood)
        .drops(Loot::like("minecraft:oak_door"))
        .vanilla_behavior()
        .register();
    reg.block_item(door);
    // Step 9l-8: tools and armour as diamond's but for a few numbers, crafted from rubies and repaired with them; recipes, tags and models are
    // made. (The pickaxe above came first, with files of its own.) The shovel digs what a hoe does too.
    let pieces = [Gear::Axe, Gear::Shovel, Gear::Hoe, Gear::Sword, Gear::Helmet, Gear::Chestplate, Gear::Leggings, Gear::Boots];
    reg.gear_set("ruby", Tier::Diamond, "example_gems:ruby", &pieces, |gear, item| match gear {
        Gear::Sword => item.attack(8.0, 1.6),
        Gear::Shovel => item.tool_speed(9.0).also_tool(Tool::Hoe),
        gear if gear.is_armor() => item.toughness(3.0).enchantable(18),
        _ => item,
    });
    // A pie that anybody can eat, quickly; it heals, and leaves its bowl.
    reg.item("ruby_pie").copy_of("minecraft:pumpkin_pie").stack_size(16).always_edible().eaten_in(20).effect("minecraft:regeneration", 100, 2, 1.0).leaves("minecraft:bowl").register();
    reg.on_eaten(|ev| {
        if ev.item().is("example_gems:ruby_pie") {
            ev.player().show_above_hotbar("That was a good pie.");
        }
    });

    // Step 9l-9: a dart to throw, which marks whom it hits, and wings for the back slot.
    reg.item("ruby_dart").copy_of("minecraft:snowball").throws(|t| {
        t.speed(2.2).spread(0.5).damage(4.0).sound("minecraft:entity.arrow.shoot").on_hit(move |ev| {
            if let Some(hit) = ev.entity() {
                hit.give_effect("minecraft:glowing", 100, 1);
            }
            ev.world().particles(ev.projectile().pos(), sparkle).count(4).spread(0.3).send();
        })
    }).register();
    reg.extra_slot("back").register();
    reg.item("ruby_wings").copy_of("minecraft:gold_nugget").durability(300).repaired_with("example_gems:ruby").extra_slot("back", |w| w.glides().drawn_as_wings("ruby_wings")).register();

    // Step 9m-1: a bag. A right-click opens it, a sneaking one puts it on the back, where a key opens it (O).
    let pouch = reg
        .menu("ruby_pouch")
        .slots("items", 8, 18, 9, 2)
        .player_inventory(8, 66)
        .shift_click("items", "player", Fill::Backward)
        .shift_click("player", "items", Fill::Forward)
        .register();
    reg.item("ruby_pouch").copy_of("minecraft:leather").keeps(pouch).extra_slot("back", |w| w.drawn_on(BodyPart::Torso, 0.0, -0.35, -0.2)).register();
    reg.key("pouch").name("Open the pouch on your back").default_key("key.keyboard.o").on_pressed(|ctx| ctx.player().open_worn("back")).register();

    // Step 9m-4: a vanilla block that keeps something. Every bookshelf has room for nine books, behind the ones you see.
    let shelf = reg
        .menu("bookshelf")
        .slots("books", 8, 18, 9, 1)
        .accepts_tag("minecraft:bookshelf_books")
        .player_inventory(8, 50)
        .shift_click("books", "player", Fill::Backward)
        .shift_click("player", "books", Fill::Forward)
        .register();
    reg.keep_in("minecraft:bookshelf", shelf);

    // Step 9l-7: a crop. Ruby seeds grow on farmland as wheat does, in three steps, and give a ruby when ripe (its loot table asks for the age).
    let sprout = reg.block("ruby_sprout").copy_of("minecraft:wheat").crop(3).register();
    reg.item("ruby_seeds").copy_of("minecraft:wheat_seeds").places(sprout).register();
    let bloom = reg.block("ruby_bloom").copy_of("minecraft:poppy").drops(Loot::itself()).vanilla_behavior().register();
    reg.block_item(bloom);

    // Step 9l-4: a block with its stairs, slab and wall, and a whole kind of wood, from one call and one picture for each. The items, drops,
    // recipes and models are made by Weld; the axe strips the log, and the sapling grows into a tree of the wood's own.
    let _ = reg.block_set("ruby_bricks").copy_of("minecraft:stone_bricks").mined_with(Tool::Pickaxe, Tier::Wood).stairs().slab().wall().register();
    let gemwood = reg.wood("gemwood").planks_like("minecraft:cherry_planks").register();
    reg.block_tag("minecraft:enderman_holdable", gemwood.block(Piece::Sapling));

    // Blocks with states and shapes of their own (step 9l-2). A chair that faces who puts it down; a click with wool lays a cushion on it.
    let chair = reg
        .block("ruby_chair")
        .copy_of("minecraft:oak_planks")
        .faces_player()
        .state("cushion", &["none", "white", "red", "blue"])
        .waterlogged()
        .shape(&[[2, 0, 2, 14, 8, 14], [2, 8, 12, 14, 18, 14]])
        .drops(Loot::itself())
        .on_used(|ctx| {
            let Some(cushion) = ["white", "red", "blue"].into_iter().find(|c| ctx.held().is(&format!("minecraft:{c}_wool"))) else {
                ctx.player().sit(ctx.pos(), 0.5);
                return Used::Handled;
            };
            if let Some(state) = ctx.state().with("cushion", cushion) {
                ctx.world().set_block(ctx.pos(), state);
            }
            Used::Handled
        })
        .register();
    reg.block_item(chair);
    // Slept on as a bed, but it's no home: one still comes back where the last bed was.
    let bedroll = reg
        .block("ruby_bedroll")
        .copy_of("minecraft:red_wool")
        .faces_player()
        .shape(&[[1, 0, 0, 15, 2, 16]])
        .stands_on_any()
        .drops(Loot::itself())
        .on_used(|ctx| {
            ctx.player().sleep(ctx.pos());
            Used::Handled
        })
        .register();
    reg.block_item(bedroll);
    // Two blocks high, light in its upper half; its two models are all the art it needs.
    let post = reg
        .block("ruby_post")
        .copy_of("minecraft:iron_block")
        .two_high()
        .waterlogged()
        .shape_when("half", "lower", &[[6, 0, 6, 10, 16, 10]])
        .shape_when("half", "upper", &[[4, 0, 4, 12, 12, 12]])
        .light_when("half", "upper", 14)
        .stands_on_any()
        .drops(Loot::itself())
        .register();
    reg.block_item(post);
    // Joins its own kind and fences.
    let rail = reg
        .block("ruby_rail")
        .copy_of("minecraft:oak_planks")
        .waterlogged()
        .connects_to_itself()
        .connects_to("#minecraft:fences")
        .shape(&[[6, 0, 6, 10, 16, 10]])
        .shape_per_connection(&[[7, 6, 0, 9, 14, 6]])
        .drops(Loot::itself())
        .register();
    reg.block_item(rail);
    reg.block_tag("minecraft:mineable/axe", chair);
    reg.block_tag("minecraft:mineable/axe", rail);
    reg.block_tag("minecraft:mineable/pickaxe", post);

    // Step 9l-5: asking the world. The Ruby Staff strikes what its holder looks at, up to 24 blocks away, for a ruby a blast: a mob flies off
    // burning, at a block it goes off without breaking anything. Sneaking, it tells of the place instead.
    reg.item("ruby_staff").copy_of("minecraft:blaze_rod").model("minecraft:item/blaze_rod").stack_size(1).register();
    reg.on_item_use(|ev| {
        if !ev.held().is("example_gems:ruby_staff") {
            return UseVerdict::Pass;
        }
        let (world, player) = (ev.world(), ev.player());
        if player.is_sneaking() {
            let near = world.entities_near(ev.pos(), 32.0).list().into_iter().filter(|e| !e.is_player()).count();
            let biome = world.biome(ev.pos()).unwrap_or_default();
            ev.tell_player(&format!("{biome}, day {}, light {}, {near} creatures near.", world.day(), world.light(ev.pos())));
            return UseVerdict::Handled;
        }
        let Some(seen) = player.looks_at(24.0) else { return UseVerdict::Handled };
        if player.game_mode() != Some(GameMode::Creative) {
            if player.count_items("example_gems:ruby") == 0 {
                player.show_above_hotbar("The staff needs a ruby.");
                return UseVerdict::Handled;
            }
            player.take_items("example_gems:ruby", 1);
        }
        match seen {
            LookedAt::Entity(e) => {
                e.push_by(player.looking() * 1.5 + Vec3::new(0.0, 0.5, 0.0));
                e.set_on_fire(60);
            }
            LookedAt::Block { pos, .. } => world.explosion(Pos { y: pos.y + 1, ..pos }, 2.0).spares_blocks().by(&player).explode(),
        }
        UseVerdict::Handled
    });

    // Ruby Gloves pick up a chest with all that's in it, or a creature, and put it down again: only what stands before you, so by sneaking.
    let held = reg.carried("held");
    reg.item("ruby_gloves").copy_of("minecraft:leather").model("minecraft:item/leather").stack_size(1).register();
    // A Ruby Compass looks for the nearest village, or sneaking the nearest ocean.
    let search = reg.on_found(|ev| match (ev.found_at(), ev.found()) {
        (Some(at), Some(name)) => ev.tell_player(&format!("The nearest {name} is at {}, {}.", at.x, at.z)),
        _ => ev.tell_player(&format!("There's no {} near.", ev.what())),
    });
    reg.item("ruby_compass").copy_of("minecraft:compass").model("minecraft:item/recovery_compass_00").stack_size(1).register();
    reg.on_item_use(move |ev| {
        let (world, player) = (ev.world(), ev.player());
        if ev.held().is("example_gems:ruby_compass") {
            let started = if player.is_sneaking() {
                world.find_biome(&search, "#minecraft:is_ocean", ev.pos(), &player)
            } else {
                world.find_structure(&search, "#minecraft:village", ev.pos(), &player)
            };
            player.show_above_hotbar(if started { "The compass turns..." } else { "The compass is still turning." });
            return UseVerdict::Handled;
        }
        if !ev.held().is("example_gems:ruby_gloves") {
            return UseVerdict::Pass;
        }
        match (held.what(&player), player.looks_at(4.5)) {
            (Some(_), Some(LookedAt::Block { pos, face })) => world.put_down(&held, &player, sides(pos)[side(face)]),
            (None, Some(LookedAt::Entity(e))) => e.pick_up(&held, &player),
            (None, Some(LookedAt::Block { pos, .. })) if world.block_at(pos).is("minecraft:chest") => world.pick_up_block(pos, &held, &player),
            (Some(what), _) => player.show_above_hotbar(&format!("You carry {what}.")),
            _ => return UseVerdict::Pass,
        }
        UseVerdict::Handled
    });

    // Ruby blocks are stubborn: an explosion leaves them and what touches them whole, and no piston moves them.
    reg.on_explosion(|ev| {
        let world = ev.world();
        let ruby = |p: Pos| world.block_at(p).is("example_gems:ruby_block");
        ev.spare(ev.blocks().into_iter().filter(|p| ruby(*p) || sides(*p).into_iter().any(ruby)));
        Verdict::Allow
    });
    reg.on_piston(|ev| {
        let world = ev.world();
        if ev.blocks().iter().any(|p| world.block_at(*p).is("example_gems:ruby_block")) { Verdict::Cancel } else { Verdict::Allow }
    });
    // Making one teaches something.
    reg.on_crafted(|ev| {
        if ev.item().is("example_gems:ruby_block") {
            ev.player().give_xp(5 * ev.item().count());
        }
    });
}

/// Which of `sides` a face looks at.
const fn side(face: Face) -> usize {
    match face {
        Face::East => 0,
        Face::West => 1,
        Face::Up => 2,
        Face::Down => 3,
        Face::South => 4,
        Face::North => 5,
    }
}

/// The six positions around `p`.
fn sides(p: Pos) -> [Pos; 6] {
    [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)].map(|(x, y, z)| Pos { x: p.x + x, y: p.y + y, z: p.z + z })
}

/// The ruby ore touching `start` (corners too), nearest first, up to `most` blocks; `start` itself is
/// already broken.
fn vein(world: &weld_mod::hooks::World, start: Pos, most: usize) -> Vec<Pos> {
    let mut seen = vec![start];
    let mut next = 0;
    while next < seen.len() && seen.len() <= most {
        let at = seen[next];
        next += 1;
        for (dx, dy, dz) in (-1..=1).flat_map(|x| (-1..=1).flat_map(move |y| (-1..=1).map(move |z| (x, y, z)))) {
            let pos = Pos { x: at.x + dx, y: at.y + dy, z: at.z + dz };
            if seen.len() <= most && !seen.contains(&pos) && world.block_at(pos).is("example_gems:ruby_ore") {
                seen.push(pos);
            }
        }
    }
    seen.split_off(1)
}

/// The ruby ore within `r` blocks of `at`: how many, and how far the nearest is.
fn sense(world: &weld_mod::hooks::World, at: Pos, r: i32) -> (u32, Option<f32>) {
    let (mut found, mut nearest) = (0, None::<f32>);
    for x in -r..=r {
        for y in -r..=r {
            for z in -r..=r {
                if world.block_at(Pos { x: at.x + x, y: at.y + y, z: at.z + z }).is("example_gems:ruby_ore") {
                    found += 1;
                    let d = ((x * x + y * y + z * z) as f32).sqrt();
                    nearest = Some(nearest.map_or(d, |n| n.min(d)));
                }
            }
        }
    }
    (found, nearest)
}

weld_mod::export!(register);

#[cfg(test)]
mod tests {
    use steel_registry::{REGISTRY, RegistryExt};
    use steel_utils::Identifier;

    use crate::bootstrap::init_globals;

    /// The recipe files (api.md 9a-2): nine rubies make a block and back, and the ore smelts into a ruby. The
    /// ingredients name tags (`#c:gems/ruby`, `#c:ores/ruby`), which the mod's tag files fill.
    #[test]
    fn rubies_craft_into_a_block_and_back_and_the_ore_smelts() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::recipe::{CraftingInput, SingleItemRecipeInput};
        use steel_registry::recipe::vanilla_recipe_types::{CRAFTING, SMELTING};
        init_globals();
        let item = |name: &str| REGISTRY.items.by_key(&Identifier::new("example_gems", name.to_owned())).unwrap();
        let grid = |n: usize, what: &str| CraftingInput::new(n, n, vec![ItemStack::new(item(what)); n * n]);
        let crafts = |input: &CraftingInput| REGISTRY.recipes.find_match(&CRAFTING, input).map(|r| r.key().to_string());
        assert_eq!(crafts(&grid(3, "ruby")).as_deref(), Some("example_gems:ruby_block"));
        assert_eq!(crafts(&grid(1, "ruby_block")).as_deref(), Some("example_gems:ruby_from_ruby_block"));
        assert_eq!(crafts(&grid(2, "ruby")), None, "four rubies make nothing");
        let ore = SingleItemRecipeInput::new(ItemStack::new(item("ruby_ore")));
        let smelt = REGISTRY.recipes.find_match(&SMELTING, &ore).expect("the ore smelts");
        assert_eq!((smelt.key().to_string().as_str(), smelt.data().result.item().key.path.as_ref()), ("example_gems:ruby_from_smelting_ruby_ore", "ruby"));
    }

    #[test]
    fn the_ruby_ore_and_ruby_are_in_the_registry() {
        init_globals();
        let ore = REGISTRY.blocks.by_key(&Identifier::new("example_gems", "ruby_ore")).expect("ruby ore registered");
        assert_eq!(ore.config.destroy_time, 4.0);
        assert!(REGISTRY.items.by_key(&Identifier::new("example_gems", "ruby")).is_some());
        assert_eq!(REGISTRY.items.by_block(ore).key, ore.key, "the ore has its item");
        let r = super::super::weld_api::registered().expect("registration ran");
        assert!(r.look_alikes.iter().any(|l| l.modded == ore.key && l.vanilla.to_string() == "minecraft:redstone_ore"));
        // the block's states work like any other: a state id maps back to the block
        let state = REGISTRY.blocks.get_default_state_id(ore);
        assert!(std::ptr::eq(REGISTRY.blocks.by_state_id(state).unwrap(), ore));
        // its behaviour is Weld's adapter (around diamond ore's), and its item places it
        #[cfg(feature = "test-framework")]
        assert!(crate::behavior::BLOCK_BEHAVIORS.get_behavior(ore).type_name().contains("ModBlockBehavior"));
        // mined like diamond ore: an iron pickaxe is the correct tool, a stone or wooden one isn't
        let held = |i| steel_registry::item_stack::ItemStack::new(i);
        use steel_registry::vanilla_items as v;
        assert!(held(&v::IRON_PICKAXE).is_correct_tool_for_drops(state));
        assert!(held(&v::DIAMOND_PICKAXE).is_correct_tool_for_drops(state));
        assert!(!held(&v::STONE_PICKAXE).is_correct_tool_for_drops(state));
        assert!(!held(&v::WOODEN_PICKAXE).is_correct_tool_for_drops(state));
        assert!(!held(&v::GOLDEN_PICKAXE).is_correct_tool_for_drops(state));
        assert!(!held(&v::IRON_SHOVEL).is_correct_tool_for_drops(state));
        let diamond_ore = REGISTRY.blocks.get_default_state_id(&steel_registry::vanilla_blocks::DIAMOND_ORE);
        assert_eq!(held(&v::STONE_PICKAXE).get_destroy_speed(state), held(&v::STONE_PICKAXE).get_destroy_speed(diamond_ore));
        let item = REGISTRY.items.by_block(ore);
        #[cfg(feature = "test-framework")]
        assert!(crate::behavior::ITEM_BEHAVIORS.get_behavior(item).type_name().contains("BlockItem"));
        let _ = item;
    }

    /// The ids Weld Client must give these too (its spike logs them): blocks, states and items in
    /// registration order, right after vanilla's.
    #[test]
    fn ids_follow_vanilla_in_registration_order() {
        init_globals();
        let r = crate::mods::weld_api::registered().unwrap();
        let state = |name: &'static str, props: &[(&str, &str)]| {
            let id = Identifier::new("example_gems", name);
            REGISTRY.blocks.state_id_from_properties(&id, props).unwrap().0
        };
        assert_eq!(state("ruby_ore", &[]), r.vanilla_states);
        assert_eq!(state("ruby_depths_portal", &[("axis", "x")]), r.vanilla_states + 1);
        assert_eq!(state("ruby_lamp", &[("lit", "true")]), r.vanilla_states + 3);
        assert_eq!(state("ruby_lamp", &[("lit", "false")]), r.vanilla_states + 4);
        let item = |name: &'static str| REGISTRY.items.id_from_key(&Identifier::new("example_gems", name)).unwrap();
        assert_eq!([item("ruby_ore"), item("ruby"), item("ruby_lamp")], [1658, 1659, 1660].map(|i| i - 1658 + r.vanilla_items));
    }

    #[test]
    fn an_old_save_of_the_lamp_loads_after_the_rename_and_new_property() {
        use std::sync::Weak;

        use steel_utils::{BlockPos, ChunkPos};

        use crate::chunk::Chunk;
        use crate::chunk::section::{ChunkSection, Sections};
        use crate::chunk::status::ChunkStatus;
        use crate::chunk_saver::{ChunkStorage, PersistentBlockState};

        init_globals();
        let pos = ChunkPos::new(0, 0);
        let sections = Sections::from_owned(vec![ChunkSection::new_empty()].into_boxed_slice());
        let chunk = Chunk::new(sections, pos, 0, 16, Weak::new());
        let mut prepared = ChunkStorage::prepare_chunk_save(&chunk, ChunkStatus::Empty, &[], true).unwrap();
        // the section is all palette entry 0: save it as the old block, without its new property
        prepared.persistent.block_states[0] =
            PersistentBlockState { name: Identifier::new("example_gems", "old_ruby_lamp"), properties: Vec::new() };
        assert!(
            crate::mods::weld_api::load::unknown_names(&prepared.persistent).is_empty(),
            "the load path counts a migrated block as known"
        );
        let loaded = ChunkStorage::try_persistent_to_chunk(&prepared.persistent, pos, ChunkStatus::Empty, 0, 16, Weak::new())
            .expect("the old save loads through the migrations");
        let lamp = Identifier::new("example_gems", "ruby_lamp");
        let unlit = REGISTRY.blocks.state_id_from_properties(&lamp, &[("lit", "false")]).unwrap();
        assert_eq!(loaded.chunk.get_block_state(BlockPos::new(1, 2, 3)), unlit);

        // a property the lamp doesn't have is a change the load path catches
        prepared.persistent.block_states[0] = PersistentBlockState {
            name: lamp.clone(),
            properties: vec![("lit", "false"), ("color", "red")],
        };
        let unknown = crate::mods::weld_api::load::unknown_names(&prepared.persistent);
        assert_eq!(unknown.len(), 1, "{unknown:?}");

        // a name no migration covers still fails as before
        prepared.persistent.block_states[0] =
            PersistentBlockState { name: Identifier::new("example_gems", "never_was"), properties: Vec::new() };
        assert!(ChunkStorage::try_persistent_to_chunk(&prepared.persistent, pos, ChunkStatus::Empty, 0, 16, Weak::new()).is_err());
    }

    #[test]
    fn ruby_ore_drops_a_ruby_or_itself_with_silk_touch_and_the_lamp_drops_itself() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::vanilla_items;
        use steel_utils::BlockPos;

        use crate::behavior::BlockLootContext;
        use crate::test_support::fresh_test_world;

        init_globals();
        let ore = REGISTRY.blocks.by_key(&Identifier::new("example_gems", "ruby_ore")).unwrap();
        let ruby = REGISTRY.items.by_key(&Identifier::new("example_gems", "ruby")).unwrap();
        let state = REGISTRY.blocks.get_default_state_id(ore);
        let fixture = fresh_test_world("ruby_ore_drops");
        let world = &fixture.world;
        let pos = BlockPos::new(0, 64, 0);

        let pickaxe = ItemStack::new(&vanilla_items::IRON_PICKAXE);
        let drops = BlockLootContext::new(world, pos).with_tool(&pickaxe).get_drops(state);
        assert_eq!(drops.len(), 1);
        assert!(std::ptr::eq(drops[0].item(), ruby));
        assert_eq!(drops[0].count(), 1);

        let mut silk = ItemStack::new(&vanilla_items::IRON_PICKAXE);
        silk.set_enchantments(&[(Identifier::vanilla_static("silk_touch"), 1)], false);
        let drops = BlockLootContext::new(world, pos).with_tool(&silk).get_drops(state);
        assert_eq!(drops.len(), 1);
        assert!(std::ptr::eq(drops[0].item(), REGISTRY.items.by_block(ore)));

        let lamp = REGISTRY.blocks.by_key(&Identifier::new("example_gems", "ruby_lamp")).unwrap();
        let drops = BlockLootContext::new(world, pos).get_drops(REGISTRY.blocks.get_default_state_id(lamp));
        assert_eq!(drops.len(), 1);
        assert!(std::ptr::eq(drops[0].item(), REGISTRY.items.by_block(lamp)), "the lamp drops itself");

        // The ruby block's drops are a data file (`loot_table/blocks/ruby_block.json`): itself.
        let block = REGISTRY.blocks.by_key(&Identifier::new("example_gems", "ruby_block")).unwrap();
        let drops = BlockLootContext::new(world, pos).with_tool(&pickaxe).get_drops(REGISTRY.blocks.get_default_state_id(block));
        assert_eq!(drops.len(), 1);
        assert!(std::ptr::eq(drops[0].item(), REGISTRY.items.by_block(block)), "the ruby block drops itself, from its file");
    }

}
