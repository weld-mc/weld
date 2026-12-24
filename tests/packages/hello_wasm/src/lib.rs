//! A test package (steps 6b, 6d, 7a): the same registration a woven mod would do, built as WebAssembly, with
//! declared drops sent as loot nodes, deciding hooks, reacting hooks that change the world, and a screen (8c-3).

use weld_mod::loot::correct_tool;
use weld_mod::hooks::{Face, Pos, World};
use weld_mod::prelude::*;

/// How often `greeting` changed while running (9e), counted twice with nobody online.
static CHANGES: ModState<u32> = ModState::new(0);

/// A setting of several values (9e).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Limits {
    most: u32,
    name: String,
}

pub fn register(reg: &mut Registrar) {
    // Settings (9e): read in a hook, in `register`, in `blocks().each`, and with a rule of the mod's own.
    let reach = reg.setting("wave.reach", 2.5_f32).range(0.5, 8.0).help("How far a wave is seen.").register();
    let greeting = reg.setting("greeting", "Hello".to_owned()).one_of(["Hello", "Hi"]).synced().on_change(|ev, _| CHANGES.with(|n| *n += u32::from(ev.players().is_empty()) + 1)).register();
    let start = reg.setting("start", 3).register();
    let late = reg.setting("late", true).register();
    let limits = reg.setting("limits", Limits { most: 5, name: "x".into() }).check(|l| if l.most > 9 { Err("most is at most 9".into()) } else { Ok(()) }).register();
    let _ = start.get();
    reg.blocks().with_tag("minecraft:beds").each(move |_, _| {
        let _ = late.get();
    });
    reg.command("hello_settings").everyone().executes(move |cmd| {
        cmd.reply(&format!("{} {} {} {}", greeting.get(), reach.get(), limits.with(|l| format!("{}{}", l.name, l.most)), CHANGES.get()));
        Ok(1)
    }).register();
    weld_mod::log::info(&format!("registering as {}", reg.owner()));
    // A HUD element and a key (step 8d-4): pressing it gives an emerald and fills the bar; letting go hides it.
    let bar = reg.hud("wave_bar").bar("minecraft:hud/experience_bar_progress").at(Anchor::BottomCenter, 0, -40).register();
    reg.key("wave")
        .name("Wave")
        .default_key("key.keyboard.g")
        .on_pressed(move |ctx| {
            ctx.give("minecraft:emerald", 1);
            ctx.hud().set(bar, 0.75);
        })
        .on_released(move |ctx| ctx.hud().hide(bar))
        .register();
    // A screen (step 8c-3): "polish" turns the input into as many emeralds in the output; the bar runs down.
    let polisher = reg
        .menu("polisher")
        .slot("input", 56, 35)
        .slot("output", 116, 35)
        .take_only()
        .player_inventory(8, 84)
        .shift_click("output", "player", Fill::Backward)
        .progress("progress", 79, 34, 24, 17, "minecraft:container/furnace/burn_progress")
        .max(60)
        .button("polish", 52, 60, 72, 20)
        .label("Polish")
        .on_button(|ctx, button| {
            if button == "polish" {
                let n = ctx.remove("input", 64);
                let left = ctx.insert("output", "minecraft:emerald", n);
                ctx.set_data("progress", 1000);
                ctx.tell_player(&format!("Polished {n}, {left} didn't fit."));
            }
        })
        .on_tick(|ctx| {
            let p = ctx.data("progress");
            if p > 0 {
                ctx.set_data("progress", p - 1);
            }
        })
        .register();
    let ring = reg.sound("ring").subtitle("Glow rings").range(12.0).register();
    let shine = reg.attribute("shine").default(1.0).range(0.0, 5.0).on_players().on("minecraft:pig", 3.0).name("Shine").register();
    reg.migrate_rename("old_shine", shine);
    reg.change_attribute("minecraft:max_health").range(1.0, 2048.0).on("minecraft:pig", 12.0).register();
    // An effect whose hooks answer in chat, one that works at once, and a potion of both (step 9g-4).
    let dizzy = reg
        .effect("dizzy")
        .harmful()
        .color(0x00_80_40)
        .particle("minecraft:happy_villager")
        .sound(ring)
        .changes(shine, Change::Add, 1.5)
        .on_start(|ctx| ctx.entity().tell(&format!("dizzy {} for {}", ctx.level(), ctx.ticks_left())))
        .every(3, |ctx| {
            ctx.entity().tell(&format!("still dizzy, {} left", ctx.ticks_left()));
            if ctx.ticks_left() < 95 {
                ctx.end();
            }
        })
        .on_end(|ctx| ctx.entity().tell(&format!("no longer dizzy ({})", ctx.level())))
        .register();
    reg.migrate_rename("old_dizzy", dizzy);
    let jolt = reg.effect("jolt").name("A Jolt").instant(|ctx| ctx.entity().hurt("minecraft:magic", ctx.level() as f32)).register();
    let _ = reg.potion("odd").effect(dizzy, 100, 2).effect(jolt, 1, 3).name("Oddness").register();
    // A mob (step 9i-1), and its code (9i-4): fed, it remembers how much, heals by it, and goes somewhere.
    let fed = reg.entity_data::<i32>("fed");
    let bug = reg
        .mob("glow_bug")
        .kind(MobKind::Monster)
        .size(0.5, 0.4)
        .health(6.0)
        .attack(1.0)
        .sounds(MobSounds::of("minecraft:endermite").hurt(ring))
        .goals(|g| g.float().melee(1.2).stroll(1.0).look_around())
        .targets(|t| t.who_hurt_me().nearest("minecraft:player"))
        .drops(Loot::new().item("minecraft:glowstone_dust").count(1..=2))
        .spawn_egg()
        .spawn(Spawn::in_biomes("#minecraft:is_forest").and_in("minecraft:plains").up_to(3).every(30).group(1..=2))
        .on_use(move |ctx| {
            let n = if ctx.held().is("minecraft:glowstone_dust") { ctx.take_held(2) } else { 0 };
            if n > 0 {
                fed.update(&ctx.me(), |f| *f.get_or_insert(0) += n);
            }
            n > 0
        })
        .on_tick(20, move |ctx| {
            if let Some(n) = fed.get(&ctx.me()) {
                ctx.me().heal(n as f32);
                if ctx.me().order().is_none() && ctx.me().target().is_none() {
                    ctx.me().walk_to(ctx.pos(), 1.0);
                }
            }
        })
        .register();
    reg.migrate_rename("old_bug", bug);
    let _ = reg.animal("glow_moth").food("minecraft:sugar").food("#minecraft:cow_food").goals(|g| g.like_a_cow()).register();
    let _ = reg.particle("glint").glows().rises().tint(0x123456).register();
    let block = reg
        .block("glow_block")
        .copy_of("minecraft:glowstone")
        .sounds(BlockSounds::of("minecraft:amethyst_block").step(ring).pitch(0.5))
        .looks_like("minecraft:sea_lantern")
        .strength(1.0)
        .mined_with(Tool::Pickaxe, Tier::Wood)
        .drops(Loot::new().when(correct_tool(), |l| l.item("hello_wasm:glow_dust").count(2..=4).fortune_uniform(1)))
        // Right-clicked with a stick: says so in chat, with what's around it (step 6d's hooks).
        .on_used(move |ctx| {
            if ctx.held().is("minecraft:emerald") {
                ctx.open_menu(polisher, "Polisher");
                return Used::Handled;
            }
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
    let dust = reg.item("glow_dust").copy_of("minecraft:glowstone_dust").name("Glow Dust").trim_material("hello_wasm:glow").plays("minecraft:cat").banner_patterns("minecraft:creeper").register();
    reg.migrate_rename("old_dust", dust);

    // A lamp chain (step 7a): a glow chain lamp next to a redstone block or a lit one lights two ticks later, so
    // a row of them lights one by one. A neighbour change asks for a tick (`schedule_tick`), the tick lights it
    // (`set_block`), and that change reaches the next lamp's `on_neighbor_changed`: the same mod again. One placed
    // next to power lights at once: the client predicts a placed redstone lamp lit, so waiting would flicker.
    // Lamps only light, they never go out: lit ones power each other.
    let chain = reg
        .block("glow_chain")
        .copy_of("minecraft:redstone_lamp")
        .looks_like("minecraft:redstone_lamp")
        .strength(0.3)
        .drops(Loot::itself())
        .on_placed(|ctx| {
            if !is_lit(&ctx.state()) && powered(|p| ctx.block_at(p), ctx.pos())
                && let Some(lit) = ctx.state().with("lit", "true")
            {
                ctx.world().set_block(ctx.pos(), lit);
            }
        })
        .on_neighbor_changed(|ctx| {
            if !is_lit(&ctx.state()) && powered(|p| ctx.block_at(p), ctx.pos()) {
                ctx.world().schedule_tick(ctx.pos(), 2);
            }
        })
        .on_scheduled_tick(|ctx| {
            if !is_lit(&ctx.state()) && powered(|p| ctx.block_at(p), ctx.pos())
                && let Some(lit) = ctx.state().with("lit", "true")
            {
                ctx.world().set_block(ctx.pos(), lit);
            }
        })
        // Now and then a lit one sheds a little glowstone dust (random ticks, `drop_items`).
        .on_random_tick(|ctx| {
            if is_lit(&ctx.state()) {
                let p = ctx.pos();
                ctx.world().drop_items(Pos { y: p.y + 1, ..p }, [("minecraft:glowstone_dust", 1)]);
                ctx.world().sound(p, "minecraft:block.bell.use").volume(0.5).pitch(2.0).kind(SoundKind::Records).play();
                ctx.world().particles(p, "minecraft:heart").at(0.5, 1.25, 0.5).send();
                ctx.world().particles(p, Particle::dust(0xFF0000, 1.0)).count(3).spread(0.5).speed(0.1).send();
                ctx.world().particles(p, Particle::block("minecraft:stone")).send();
                ctx.world().particles(p, "minecraft:dust").send(); // it takes a colour: an error in the log
                ctx.world().sound(p, "minecraft:block.bell.usd").play(); // no such sound: an error in the log
            }
        })
        .register();
    reg.block_item(chain);

    // Blocks that keep and work (step 9f-3), the same as Weld's own woven test blocks `mill` and `clock`, so a test can
    // run both forms side by side. The mill's neighbour and random tick hooks reach what it keeps too.
    // It first makes what its own kind of recipes says (9l-7), `data/hello_wasm/recipe/gunpowder.json`.
    let pressing = reg.recipe_kind("pressing").inputs(1..=1).number("seen", 1).register();
    let _ = reg
        .block("mill")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .slot("in")
        .slot("out")
        .take_only()
        .number("ticks", 1_000_000)
        .number("seen", 100)
        .on_block_tick(move |ctx| {
            ctx.set_data("ticks", ctx.data("ticks") + 1);
            ctx.set_data("seen", ctx.viewers());
            if let Some(r) = ctx.recipe_with_tool(pressing, &["in"], &ctx.item("out"))
                && r.results().len() == 1
                && ctx.craft(&r, "out")
            {
                ctx.set_data("seen", r.number("seen"));
                return;
            }
            if !ctx.convert("in", 2, "out", "minecraft:diamond", 1) {
                ctx.sleep();
            }
        })
        .on_neighbor_changed(|ctx| {
            ctx.kept().expect("it keeps something").insert("in", "minecraft:stone", 1);
        })
        .on_random_tick(|ctx| {
            let kept = ctx.kept().expect("it keeps something");
            kept.set_data("seen", kept.data("seen") + 1);
            kept.set_signal(Some(7));
        })
        .register();
    let _ = reg
        .block("clock")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_block_tick(|ctx| {
            let mut above = ctx.pos();
            above.y += 1;
            let next = if ctx.block_at(above).is("minecraft:gold_block") { "minecraft:iron_block" } else { "minecraft:gold_block" };
            ctx.world().set_block(above, State::of(next).expect("vanilla"));
            ctx.sleep_for(3);
        })
        .register();
    // Asks for a number it doesn't have.
    let _ = reg.block("broken").copy_of("minecraft:stone").drops(Loot::nothing()).slot("in").on_block_tick(|ctx| {
        ctx.set_data("nothing", 1);
    }).register();
    // Step 9f-4: the same as Weld's own `crate` and `depot`.
    let grid = reg
        .menu("crate")
        .slots("items", 8, 18, 9, 3)
        .player_inventory(8, 84)
        .shift_click("items", "player", Fill::Backward)
        .shift_click("player", "items", Fill::Forward)
        .button("stash", 60, 2, 40, 14)
        .on_button(|ctx, _| {
            ctx.put_held("items", 64);
        })
        .register();
    let kept = reg.block("crate").copy_of("minecraft:stone").drops(Loot::itself()).keeps(grid).number("charge", 100).keeps_items_when_broken().opens_in_hand().register();
    reg.block_item(kept);
    reg.keep_in("minecraft:fletching_table", grid);
    let charge = reg.item_data::<i32>("charge");
    let _ = reg
        .block("depot")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .slots("items", 4)
        .slot("out")
        .take_only()
        .slot("coal")
        .accepts("minecraft:coal")
        .number("heat", 10_000)
        .number("power", 100)
        .on_used(move |ctx| {
            let kept = ctx.kept().expect("it keeps something");
            // Values on items (step 9k-1): a slot's at once, the hand's after the hook.
            if ctx.held().is("minecraft:feather") {
                let had = charge.get(&kept.item("coal"));
                match had {
                    None => {
                        kept.insert_item("coal", Item::new("minecraft:coal").count(2).with(&charge, 1));
                    }
                    Some(3) => kept.remove_value("coal", &charge),
                    Some(n) => kept.set_value("coal", &charge, n + 1),
                }
                charge.set(&ctx.held(), had.unwrap_or(0) * 10);
                return Used::Handled;
            }
            let moved = if ctx.held().is("minecraft:stick") { ctx.give("items", 10) } else { ctx.put_held("items", 5) };
            let cooked = kept.cooked("smelting", "items").map_or(0, |c| c.ticks + c.count + c.item.len() as i32);
            kept.set_data("heat", 1000 * moved + cooked + kept.fuel_ticks("items") + kept.slots("items").len() as i32);
            kept.send_to_viewers("used", b"x");
            ctx.play_sound("minecraft:ui.button.click");
            Used::Handled
        })
        .on_block_tick(|ctx| {
            let (world, at) = (ctx.world(), ctx.pos());
            let above = Pos { y: at.y + 1, ..at };
            if world.number(above, "power").is_some() {
                world.move_items(above, at, None, 3);
                world.move_number(above, at, "power", 5);
            }
            ctx.sleep_for(4);
        })
        .register();
    let _ = reg.block("pedestal").copy_of("minecraft:stone").drops(Loot::nothing()).slot("item").slot("secret").slots("more", 2)
        .shows("item", 0.5, 1.0, 0.5).size(0.75).spins().shows("more.1", 0.25, 1.0, 0.5).flat().register();

    // Game events (step 7b). Glowstone and oak signs can't be broken (a kept sign keeps its text); a broken sea lantern leaves extra glowstone dust (an
    // after event changing the world); placing one is noted; joining gives a loaf of bread (it must stay in the
    // inventory); leaving leaves a little dust where the player stood.
    reg.on_block_break(|ev| {
        let state = ev.state();
        if ["minecraft:glowstone", "minecraft:oak_sign", "minecraft:oak_wall_sign"].iter().any(|b| state.is(b)) {
            ev.tell_player(&format!("hello_wasm keeps the {}.", state.block().trim_start_matches("minecraft:").replace('_', " ")));
            Verdict::Cancel
        } else {
            Verdict::Allow
        }
    });
    reg.on_block_broken(|ev| {
        if ev.state().is("minecraft:sea_lantern") {
            ev.world().drop_items(ev.pos(), [("minecraft:glowstone_dust", 2)]);
            // Step 9b: a sea lantern stacked on it is broken too, as the player (not again for that one).
            let above = Pos { x: ev.pos().x, y: ev.pos().y + 1, z: ev.pos().z };
            if !ev.by_mod() && ev.world().block_at(above).is("minecraft:sea_lantern") {
                ev.break_block_as_player(above);
            }
        }
    });
    // Step 9b's events: glowstone can't be used, chat lines with "secret" are dropped, a respawn after death
    // gives a loaf, and falls don't hurt.
    reg.on_block_use(|ev| {
        if ev.state().is_some_and(|s| s.is("minecraft:glowstone")) {
            ev.give("minecraft:bread", 5);
            UseVerdict::Cancel
        } else {
            UseVerdict::Pass
        }
    });
    reg.on_chat(|ev| if ev.message().contains("secret") { Verdict::Cancel } else { Verdict::Allow });
    reg.on_player_respawned(|ev| {
        if ev.after_death() {
            ev.give("minecraft:bread", 1);
        }
    });
    reg.on_entity_damage(|ev| {
        if ev.damage_type() == "minecraft:fall" {
            ev.set_amount(0.0);
        }
        Verdict::Allow
    });
    reg.on_block_placed(|ev| {
        if ev.state().is("minecraft:sea_lantern") {
            let p = ev.pos();
            ev.tell_player(&format!("A sea lantern at {} {} {}.", p.x, p.y, p.z));
        }
    });
    reg.on_player_joined(|ev| {
        ev.tell_player(&format!("Welcome, {}! hello_wasm gives you a loaf of bread.", ev.player_name()));
        ev.give("minecraft:bread", 1);
    });
    // Saved data (step 9c): visits per player, joins per world.
    let visits = reg.player_data::<u32>("visits");
    let joins = reg.world_data::<u32>("joins");
    // ...and block data (9c-2): a placed sea lantern is marked.
    let marked = reg.block_data::<bool>("marked");
    reg.on_block_placed(move |ev| {
        if ev.state().is("minecraft:sea_lantern") {
            marked.set(&ev.world(), ev.pos(), true);
        }
    });
    reg.on_player_joined(move |ev| {
        let n = visits.update(&ev.player_id(), |n| {
            *n.get_or_insert(0) += 1;
            n.unwrap_or(0)
        });
        joins.update(&ev.world(), |n| *n.get_or_insert(0) += 1);
        ev.tell_player(&format!("Visit {}.", n.unwrap_or(0)));
    });
    // Changing other blocks' drops (step 7d), in the late pass: emerald ore also drops an emerald shard, an
    // item registered right there (its handle is numbered after the ones from `register`).
    reg.blocks().with_tag("c:ores").each(|reg, ore| {
        if ore.name() == "emerald_ore" {
            let shard = reg.item("emerald_shard").copy_of("minecraft:emerald").looks_like("minecraft:emerald").name("Emerald Shard").register();
            reg.item_tag("c:gems", shard);
            // `current()` keeps vanilla's drops with vanilla's tool rule; the added shard needs it too.
            reg.change_drops(ore, Loot::current().when(correct_tool(), |l| l.item("hello_wasm:emerald_shard")));
        }
    });
    // The loot event: gravel always drops a glowstone dust too.
    reg.on_loot(|ev| {
        if ev.table() == "minecraft:blocks/gravel" {
            ev.add("minecraft:glowstone_dust", 1);
        }
    });
    reg.on_player_left(|ev| {
        ev.world().drop_items(ev.pos(), [("minecraft:glowstone_dust", 1)]);
    });

    // Step 9d: `/hello [name]` (the name may be left out; completions from code) and `/hello block <pos>`.
    // `/hello loud` needs `hello_wasm.loud` (9d-2), asked of the command and of the player by id.
    let loud = reg.permission("loud");
    reg.command("hello")
        .everyone()
        .then(literal("loud").executes(move |cmd| {
            let by_id = cmd.player_id().is_none_or(|id| loud.allows(&id));
            if !cmd.allowed(&loud) {
                return Err(cmd.fail(&format!("You may not shout (by id: {by_id}).")));
            }
            cmd.reply(&format!("HELLO! (by id: {by_id})"));
            Ok(1)
        }))
        .then(
            argument("name", Arg::word())
                .optional()
                .suggest_with(|s| vec!["world".to_owned(), s.player_name()])
                .executes(|cmd| {
                    let name = cmd.opt_string("name")?.unwrap_or_else(|| "world".to_owned());
                    cmd.reply(&format!("Hello, {name}!"));
                    Ok(1)
                }),
        )
        // `/hello shine <who>` (0.1.19): entities read and changed through the interface.
        .then(literal("shine").then(argument("who", Arg::entity()).executes(move |cmd| {
            let who = cmd.entity("who")?;
            let before = who.attribute(shine).unwrap_or(-1.0);
            who.change(shine, "more", Change::Add, 1.0);
            who.give_effect("minecraft:speed", 100, 2);
            who.hurt("minecraft:magic", 1.0);
            let speed = who.effect("minecraft:speed").map_or(0, |e| e.level);
            cmd.reply(&format!("shine {before}, speed {speed}"));
            Ok(1)
        })))
        .then(literal("dizzy").then(argument("who", Arg::entity()).executes(move |cmd| {
            let who = cmd.entity("who")?;
            who.give_effect(dizzy, 100, 2);
            who.give_effect(jolt, 1, 3);
            Ok(1)
        })))
        .then(literal("block").then(argument("at", Arg::pos()).executes(|cmd| {
            let at = cmd.pos("at")?;
            let block = cmd.source_world().block_at(at).block();
            cmd.reply(&format!("{} {} {} is {block}.", at.x, at.y, at.z));
            Ok(1)
        })))
        .register();
    // Last, as the tests call the handlers above by their numbers. An enchantment (a data file) with its behaviour here, and its old name (step 9g-5).
    reg.migrate_rename("old_echo", weld_mod::migrate::Entry::enchantment("echo"));
    reg.enchantment_code("hello_wasm:echo")
        .every(2, |ev, level| ev.tell_player(&format!("echo {level}")))
        .on_hit(|ev, level| ev.entity().heal(level as f32))
        .on_block_broken(|ev, level| ev.tell_player(&format!("echo broke {}", level)));
    reg.enchantment_code("minecraft:unbreaking").on_block_broken(|ev, level| ev.player().heal(level as f32));
    // What the world generates (step 9h-1): an ore by call, a feature from a file, and one less of vanilla's.
    reg.ore("tin").replaces("minecraft:stone", "minecraft:iron_ore").vein(4).one_in(2).between(0, 40).even().in_biomes("minecraft:plains").register();
    reg.generate("lamp_post", Step::VegetalDecoration, "minecraft:plains");
    reg.dont_generate("minecraft:ore_dirt", "minecraft:plains");
    // A biome (step 9j): in place of some plains and in caves, with a file that says more, and its old name.
    let meadow = reg
        .biome("tin_meadow")
        .copy_of("minecraft:plains")
        .instead_of("minecraft:plains", 0.25)
        .in_caves(0.1)
        .size(200)
        .snow()
        .grass(0x99aabb)
        .water(0x112233)
        .music("minecraft:music.creative")
        .particles("minecraft:ash", 0.01)
        .no_creatures()
        .creature("minecraft:sheep", 5, 1..=2)
        .generate("lamp_post", Step::VegetalDecoration)
        .dont_generate("minecraft:ore_coal_upper")
        .in_tag("minecraft:is_savanna")
        .surface_of("minecraft:desert")
        .ground("minecraft:snow_block", "minecraft:dirt", 2)
        .sea_floor("minecraft:gravel", "minecraft:clay", 1)
        .replaces("#minecraft:base_stone_overworld", "minecraft:calcite")
        .register();
    reg.migrate_rename("old_meadow", meadow);
    // A dimension (step 9j-4) with every word a package can say.
    reg.dimension("tin_isles")
        .land(Land::End)
        .biome("minecraft:end_highlands", 2)
        .everywhere()
        .size(300)
        .replaces("minecraft:end_stone", "minecraft:calcite")
        .sky(0x102030)
        .fog(0x405060)
        .light(0.2)
        .day()
        .clouds(true)
        .beds(true)
        .anchors(true)
        .water_evaporates()
        .scale(2.0)
        .no_structures()
        .portal(Portal::frame("minecraft:quartz_block").lit_with("minecraft:feather").color(0x80a0c0))
        .register();
    // A building of its own, which villages may have too, and which stands where a witch's hut would.
    reg.building("hut").in_biomes("minecraft:plains").every(40).sunk(1).register();
    reg.add_to_pool("minecraft:village/plains/houses", "hut", 1);
    reg.add_to_set("minecraft:swamp_huts", "hut", 1);
    reg.dont_generate_structure("minecraft:swamp_hut");
    // Other loot than blocks' (step 9h-2): a changed table, and one of its own.
    reg.change_loot("minecraft:chests/simple_dungeon", Loot::current().item("minecraft:stick").count(7));
    // Advancements (step 9h-4): given, asked about and taken in code, and told of.
    reg.on_advancement(|ev| {
        ev.give("minecraft:cookie", 1);
        if ev.name() == "minecraft:story/root" && !ev.player().has_advancement("minecraft:story/mine_stone") {
            ev.player().award("minecraft:story/mine_stone");
            ev.player().revoke("minecraft:story/root");
            ev.player().award_part("minecraft:story/smelt_iron", "iron");
        }
    });
    // Another dimension (step 9j-6).
    reg.on_dimension_changed(|ev| {
        if ev.from() != ev.to() {
            ev.give("minecraft:map", 2);
        }
    });
    // Values on items, and wear (step 9k-1).
    reg.on_item_use(move |ev| {
        if !ev.held().is("minecraft:clock") {
            return UseVerdict::Pass;
        }
        charge.update(&ev.held(), |c| *c = Some(c.unwrap_or(0) + 1));
        // Seen in the same call, by the other way to the same item too.
        let now = ev.player().held(Hand::Main).and_then(|held| charge.get(&held));
        ev.player().wear_out(Hand::Off, 3);
        ev.player().give(Item::new("minecraft:compass").with(&charge, now.unwrap_or(0) * 100));
        ev.world().drop_item(ev.pos(), Item::new("minecraft:stick").count(4).with(&charge, 7));
        UseVerdict::Pass
    });
    // An extra slot and something to wear in it (step 9k-4), with every word a package can say.
    reg.extra_slot("pouch").count(2).name("Pouch").icon("hello_wasm:gui/pouch").register();
    reg.item("band")
        .copy_of("minecraft:stick")
        .durability(20)
        .extra_slot("pouch", |w| {
            w.modifier("minecraft:luck", Change::Add, 1.0)
                .effect("minecraft:haste", 2)
                .only_one()
                .keeps_on_death()
                .on_tick(5, move |ctx| {
                    charge.update(&ctx.item(), |c| *c = Some(c.unwrap_or(0) + 1));
                    ctx.wear_out(2);
                })
                .on_put_on(|ctx| {
                    if ctx.is_on() && ctx.item().is("hello_wasm:band") {
                        ctx.player().give(Item::new("minecraft:apple").count(ctx.number() as i32 + 1));
                    }
                })
                .on_taken_off(|ctx| ctx.player().give(Item::new(if ctx.is_on() { "minecraft:dirt" } else { "minecraft:bread" })))
                .can_wear(|ctx| ctx.player().health().unwrap_or(0.0) > 10.0)
        })
        .register();
    reg.on_worn_changed(|ctx| {
        // Everything a player wears, and one more thing to do with it.
        let worn = ctx.player().worn_all().into_iter().filter(|w| ctx.player().worn(&w.slot).len() == 1).count();
        ctx.player().give(Item::new("minecraft:cookie").count(worn as i32 + 1));
        ctx.player().take_off(&ctx.slot(), ctx.number());
        if ctx.player().wears("minecraft:dirt") {
            ctx.player().wear_held(Hand::Main, "pouch");
            ctx.player().wear_new("pouch", Item::new("hello_wasm:band"));
            ctx.player().remove_worn("pouch", 1);
        }
    });

    // States and a shape of its own, with every call once in one of three blocks (0.1.19); the dial is placed only on a top, turned by where that was clicked.
    let carried = reg.carried("held");
    let search = reg.on_found(|ev| ev.tell_player(&format!("{} {:?} {:?}", ev.what(), ev.found_at(), ev.found())));
    let dial = reg
        .block("dial")
        .copy_of("minecraft:oak_planks")
        .faces_player()
        .state("side", &["west", "east"])
        .state_number("wear", 0..=2)
        .state_bool("folded")
        .waterlogged()
        .two_high()
        .stands_on_any()
        .shape(&[[2, 0, 2, 14, 8, 14]])
        .shape_when("folded", "true", &[[0.0, 0.0, 0.0, 16.0, 1.5, 16.0]])
        .shape_also_when("side", "east", &[[2, 8, 2, 4, 10, 4]])
        .placed_as(|ctx| {
            let free = ctx.block_at(ctx.pos()).is("minecraft:air") && !ctx.sneaking() && ctx.player_id().is_some();
            if ctx.face() == Face::Up && free { ctx.state().with("side", if ctx.spot()[0] < 0.5 { "west" } else { "east" }) } else { None }
        })
        .on_used(move |ctx| {
            let (player, held) = (ctx.player(), ctx.held());
            if held.is("minecraft:apple") {
                player.sit(ctx.pos(), 0.5);
            } else if player.sitting_on() == Some(ctx.pos()) {
                player.stand_up();
                player.set_respawn(ctx.pos());
            } else if held.is("minecraft:clock") {
                ask_and_change(&ctx.world(), &player, ctx.pos());
            } else if ["minecraft:chest", "minecraft:carrot", "minecraft:shears", "minecraft:diamond", "minecraft:compass"].contains(&held.item().as_str()) {
                carry_and_search(&carried, &search, &ctx.world(), &player, ctx.pos(), &held.item());
            } else if held.is("minecraft:dirt") {
                if player.is_sleeping() { player.stand_up() } else { player.sleep(ctx.pos()) }
            }
            if ctx.clicked_upper() { Used::Handled } else { Used::Pass }
        })
        .register();
    reg.migrate_state(dial, "side", "left", "west");
    reg.block("wire")
        .copy_of("minecraft:oak_planks")
        .no_collision()
        .see_through()
        .connects_to_itself()
        .connects_to("#minecraft:wool")
        .stands_on("minecraft:dirt")
        .shape(&[[7, 6, 7, 9, 8, 9]])
        .shape_per_connection(&[[7, 6, 0, 9, 8, 7]])
        .register();
    reg.block("bench")
        .copy_of("minecraft:oak_planks")
        .faces_player()
        .in_a_row()
        .hangs_on_walls()
        .register();
    // Sets (9l-4).
    let bricks = reg.block_set("tin_bricks").copy_of("minecraft:stone_bricks").mined_with(Tool::Pickaxe, Tier::Stone).stairs().wall().strength(2.5).register();
    let wood = reg.wood("tin").without(Piece::Button).tree("minecraft:birch").register();
    reg.block_tag("minecraft:enderman_holdable", bricks.block(Piece::Wall));
    reg.migrate_rename("old_tin", &wood);
    let _ = reg.block("tin_beam").copy_of("minecraft:oak_log").vanilla_behavior().drops(Loot::nothing()).strips_to("tin_post").grows_tree("minecraft:oak").register();
    let _ = reg.block("tin_post").copy_of("minecraft:oak_log").vanilla_behavior().drops(Loot::nothing()).register();
    more_events(reg);
    // Tools, armour and food (9l-8).
    let set = reg.gear_set("tin", Tier::Iron, "#minecraft:iron_tool_materials", &[Gear::Pickaxe, Gear::Boots], |gear, item| match gear {
        Gear::Pickaxe => item.tool_speed(7.0).attack(3.0, 1.5).also_tool(Tool::Shovel).enchantable(20),
        _ => item.protection(2.5).toughness(1.0).knockback_resistance(0.25),
    });
    assert!(set.item(Gear::Boots).is_some() && set.item(Gear::Axe).is_none());
    reg.item("tin_tea").copy_of("minecraft:stick").drunk().food(1, 0.5).always_edible().eaten_in(10).effect("minecraft:speed", 200, 2, 0.5).leaves("minecraft:glass_bottle").repaired_with("minecraft:stick").durability(3).register();
    reg.on_eaten(|ev| ev.player().tell(&format!("eaten {}", ev.item().is("minecraft:bread"))));
    // A crop with seeds of another name (9l-7).
    let sprout = reg.block("tin_sprout").copy_of("minecraft:wheat").crop(1).drops(Loot::nothing()).register();
    reg.item("tin_seeds").copy_of("minecraft:wheat_seeds").places(sprout).register();
    // Thrown, worn to glide with, ridden (9l-9).
    let thrown = |t: weld_mod::thrown::ThrowBuilder| t.speed(2.0).spread(0.0).gravity(0.0).damage(3.0).sound("minecraft:entity.arrow.shoot");
    let landed = |ev: &weld_mod::happenings::ProjectileHitEvent<'_>| {
        let (Some(by), Some(hit)) = (ev.by(), ev.entity()) else { return };
        by.tell(&format!("hit {} {} {}", hit.kind(), by.riding().is_some(), hit.riders().len()));
        if by.riding().is_none() {
            by.ride(&hit);
        } else {
            by.stand_up();
            by.throw_at(Item::new("hello_wasm:tin_dart"), &hit);
        }
    };
    reg.item("tin_dart").copy_of("minecraft:stick").throws(|t| thrown(t).on_hit(landed)).register();
    reg.item("tin_wings").copy_of("minecraft:stick").durability(9).extra_slot("pouch", |w| w.glides().drawn_on(BodyPart::Head, 0.0, 0.5, 0.0).drawn_scale(0.25).drawn_turned(0.0, 90.0, 0.0)).register();
    // Step 9m-1: a bag whose button gives one out, stows two and tells how many are left.
    let pouch = reg.menu("tin_pouch").slots("items", 8, 18, 9, 1).player_inventory(8, 50).shift_click("player", "items", Fill::Forward).button("work", 20, 40, 20, 10).on_button(|ctx, _| {
        ctx.give("items", 1);
        let player = ctx.player();
        player.stow(Item::new("minecraft:diamond").count(2));
        player.open_held(Hand::Off);
        player.open_worn("nowhere");
        player.tell(&format!("{} left, with {} in it", ctx.count("items"), ctx.item("items").kept().len()));
    }).register();
    reg.item("tin_pouch").copy_of("minecraft:stick").keeps(pouch).register();
    let _ = reg.animal("tin_steed").size(1.0, 1.2).rideable(1.5).seat(1.2, 0.3).seat(1.2, -0.5).flies_ridden().register();
}

/// More events (9l-6), each told to the players near. It only stops what no other test uses: a nether star, an endermite by command.
fn more_events(reg: &mut Registrar) {
    fn tell(world: &World, pos: Pos, what: &str) {
        for player in world.entities_near(pos, 24.0).players().list() {
            player.tell(what);
        }
    }
    reg.on_block_place(|ev| {
        let all = ev.positions().len();
        if ev.state().is("minecraft:dragon_egg") && ev.held().is("minecraft:dragon_egg") {
            ev.player().tell(&format!("place {all} {}", ev.pos().y));
            return Verdict::Cancel;
        }
        Verdict::Allow
    });
    reg.on_explosion(|ev| {
        let world = ev.world();
        ev.spare(ev.blocks().into_iter().filter(|p| world.block_at(*p).is("minecraft:sponge")));
        for player in ev.entities().iter().filter(|e| e.kind() == "minecraft:player") {
            ev.spare_entity(player);
        }
        tell(&world, ev.pos(), &format!("explosion {} {} {}", ev.power(), ev.source().is_some() || ev.by().is_some(), ev.by_mod()));
        Verdict::Allow
    });
    reg.on_entity_spawn(|ev| {
        if ev.entity().kind() == "minecraft:endermite" && ev.reason() == "command" {
            tell(&ev.world(), ev.pos(), "no endermites");
            return Verdict::Cancel;
        }
        Verdict::Allow
    });
    reg.on_entity_despawn(|ev| if ev.entity().custom_name().as_deref() == Some("Tin") { Verdict::Cancel } else { Verdict::Allow });
    reg.on_pickup(|ev| {
        if ev.item().is("minecraft:nether_star") {
            ev.entity().tell(&format!("pickup {} {}", ev.xp(), ev.thing().is_some()));
            return Verdict::Cancel;
        }
        Verdict::Allow
    });
    reg.on_item_dropped(|ev| {
        if ev.item().is("minecraft:nether_star") {
            ev.player().tell(&format!("dropped {}", ev.thing().is_some()));
        }
    });
    reg.on_crafted(|ev| {
        if ev.item().is("minecraft:nether_star") {
            ev.player().tell(&format!("crafted {}", ev.item().count()));
        }
    });
    reg.on_projectile_hit(|ev| {
        if ev.projectile().kind() == "minecraft:egg" {
            let (by, entity) = (ev.by().is_some(), ev.entity().map(|e| e.kind()));
            tell(&ev.world(), ev.projectile().pos(), &format!("hit {by} {entity:?} {:?}", ev.block().map(|(at, side)| (at.y, side))));
            return Verdict::Cancel;
        }
        Verdict::Allow
    });
    reg.on_sleep(|ev| {
        ev.player().tell(&format!("sleep {}", ev.pos().y));
        Verdict::Allow
    });
    reg.on_woke(|ev| ev.player().tell(&format!("woke {} {}", ev.pos().y, ev.slept_well())));
    reg.on_piston(|ev| {
        let world = ev.world();
        if ev.blocks().iter().any(|p| world.block_at(*p).is("minecraft:sponge")) {
            tell(&world, ev.pos(), &format!("piston {:?} {} {}", ev.direction(), ev.blocks().len(), ev.pushes()));
            return Verdict::Cancel;
        }
        Verdict::Allow
    });
    reg.on_fluid_flow(|ev| {
        if ev.world().block_at(Pos { y: ev.pos().y - 1, ..ev.pos() }).is("minecraft:sponge") {
            tell(&ev.world(), ev.pos(), &format!("{} {}", ev.state().block(), ev.pos().x - ev.from().x));
            return Verdict::Cancel;
        }
        Verdict::Allow
    })
    .across_chunks_only();
}

/// Every question to the world and its entities, and every change, once (9l-5). A wrong answer leaves the player's game mode as it was.
/// With something in hand: carries the block below, or a pig, or puts it down; rolls loot; searches.
fn carry_and_search(held: &ModCarried, search: &ModSearch, world: &World, player: &EntityView, pos: Pos, with: &str) {
    let beside = Pos { x: pos.x + 1, ..pos };
    match with {
        "minecraft:chest" => world.pick_up_block(beside, held, player),
        "minecraft:carrot" => world.entities_near(pos, 16.0).of("minecraft:pig").list()[0].pick_up(held, player),
        "minecraft:shears" => world.put_down(held, player, beside),
        "minecraft:diamond" => world.give_loot(&world.loot_table(beside).unwrap_or_default(), beside, player),
        _ => {
            let answers = (world.find_biome(search, "minecraft:no_such", pos, player), world.find_structure(search, "#minecraft:village", pos, player));
            player.tell(&format!("{:?} {answers:?}", held.what(player)));
        }
    }
}

fn ask_and_change(world: &World, player: &EntityView, pos: Pos) {
    let pigs = world.entities_near(pos, 16.0).of("minecraft:pig").list();
    let below = Pos { y: pos.y - 1, ..pos };
    let place = world.is_loaded(pos)
        && world.dimension().contains(':')
        && world.biome(pos).is_some()
        && world.ground(pos.x, pos.z).is_some_and(|y| y >= pos.y)
        && world.light(pos) >= world.block_light(pos)
        && (world.sees_sky(pos) || !world.sees_sky(pos))
        && world.block_at(below).in_tag("minecraft:mineable/shovel");
    let sky = (world.time(), world.day()) == (18_000, 0) && world.age() >= 0 && !world.is_day() && !world.is_raining() && !world.is_thundering();
    let who = pigs.len() == 2
        && world.entities_near(pos, 16.0).players().list().len() == 1
        && pigs[0].exact_pos().distance(player.exact_pos()) < pigs[1].exact_pos().distance(player.exact_pos())
        && pigs[0].custom_name().is_none()
        && !pigs[0].stays()
        && !pigs[0].is_on_fire();
    let me = player.game_mode() == Some(GameMode::Survival)
        && (player.food(), player.saturation(), player.xp_level()) == (Some(10), Some(0.0), Some(0))
        && player.count_items("minecraft:gold_ingot") == 10
        && player.pitch() == 90.0
        && player.yaw() == 0.0
        && player.looking().y < -0.99
        && player.eye_pos().y > player.exact_pos().y
        && player.velocity().length() < 1.0
        && !player.is_sneaking()
        && !player.is_sprinting()
        && (player.is_on_ground() || !player.is_on_ground())
        && matches!(player.looks_at(4.5), Some(LookedAt::Block { face: Face::Up, .. }));
    if place && sky && who && me {
        player.set_game_mode(GameMode::Adventure);
    } else {
        player.tell(&format!("{place} {sky} {who} {me}"));
    }
    player.feed(5, 6.0);
    player.give_xp(7);
    player.take_items("minecraft:gold_ingot", 2);
    pigs[0].push(0.0, 0.5, 0.0);
    pigs[0].set_on_fire(100);
    pigs[0].set_custom_name("Tin");
    pigs[0].set_stays(true);
    pigs[1].remove();
    world.set_time(1000);
    world.set_raining(true);
    world.set_thundering(true);
    world.grow(pos);
    world.explosion(Pos { y: pos.y + 60, ..pos }, 1.0).spares_blocks().fire().by(player).explode();
}

fn is_lit(state: &State) -> bool {
    state.property("lit").as_deref() == Some("true")
}

/// Whether a neighbour of `p` is a redstone block or a lit glow chain lamp.
fn powered(block_at: impl Fn(Pos) -> State, p: Pos) -> bool {
    let near = [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)];
    near.into_iter().map(|(x, y, z)| block_at(Pos { x: p.x + x, y: p.y + y, z: p.z + z })).any(|s| {
        s.is("minecraft:redstone_block") || (s.is("hello_wasm:glow_chain") && is_lit(&s))
    })
}

weld_mod::export!(register);
