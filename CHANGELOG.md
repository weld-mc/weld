# Changelog

Each finished step gets a version (`MAJOR.MINOR.PATCH`: a phase is a minor version, a step a patch) and a section
here. Versions before 0.2.1 weren't tagged per step; their history is in git and in `docs/design/`.

## Next (branch `holiday`): Phase 2 step 10, performance

Design and measurements: `docs/design/step10.md`.
- **What Weld costs, measured against plain SteelMC**: `docs/performance.md`, with the programs to repeat it (`bench/compare.py`) and a check that nothing got slower (`bench/costs.py`).
- **And against Paper**, in the same place: `bench/compare.py` runs it too.
- **Packages start from a cache**: the server compiles each `.weld` once and keeps the result in `weld-cache/` beside `mods/`. The folder can be deleted at any
  time; never copy one from somebody else, as what's in it runs without the sandbox.
- **Calls into packages cost much less**, and a tick brings the block's position and state along instead of having the package ask. What a state is
  (its block and properties) is asked for once and kept. Packages built before run as they did; build yours again to get all of it.
- `entities_near` is about three times as fast, more with `.of(..)` or `.players()`.
- **A long wait is told**: a hook that waited longer than `tick_budget_ms` because its mod was busy elsewhere is in the log, at most once a minute.
- Fixed: reading what a creature holds, or its enchantments, inside a hook could stop the server for good if another thread was changing that creature's
  equipment while waiting for the same mod. Such a read now gives up after 20 ms, and the item is unknown.
- Fixed: a server with Weld API and no other woven mod didn't compile (since step 9l, never released). GitHub's check builds one now.
- Fixed: two woven mods that open the same private item (`[[widen]]`) broke the build. It's opened once, as far as either needs.
- `weld steel check` gives SteelMC's tests that are known to fail by chance another try, by name.

## Next (branch `holiday`): Phase 2 step 9m, bags, worn things seen, signs, vanilla blocks that keep

Design: `docs/design/step9m.md`.
- **Items that hold an inventory**: `reg.item("ruby_pouch").copy_of("minecraft:leather").keeps(menu)`: a right-click opens the screen, and what's in its
  slots and bars stays in the item wherever it goes; its tooltip lists it. With an `extra_slot` too, a sneaking right-click wears it.
- **Backpacks that can be put down**: a block that `keeps_items_when_broken` opens from the hand with `.opens_in_hand()`.
- `player.open_held(hand)`, `player.open_worn("back")` (from a key), `player.stow(item)` into the first bag with room, `held.kept()` for what's in one.
- **What's worn is seen**: `.extra_slot("back", |w| w.drawn_on(BodyPart::Torso, 0.0, -0.35, -0.2))` draws the item on its wearer for everyone, with
  `.drawn_scale(..)` and `.drawn_turned(..)`; `.drawn_as_wings("ruby_wings")` draws wings, folded and spread as an elytra's.
- **What's carried is seen**: a block or creature somebody carries is drawn before their chest, with both arms around it.
- **Signs**: `reg.wood(..)` also makes a sign and a hanging sign, both also on a wall, with vanilla's text, dyes, glow and wax; any set has them with
  `.sign()` and `.hanging_sign()`. The mod ships `textures/block/gemwood_sign.png`, `gemwood_hanging_sign.png` and the two items' pictures; the editing
  screen's (`textures/gui/signs/gemwood.png`, `textures/gui/hanging_signs/gemwood.png`) are the copied wood's unless it ships them too.
- **Vanilla blocks that keep something**: `reg.keep_in("minecraft:bookshelf", menu)` puts a mod's screen in a vanilla block, with its items saved, dropped and
  reached by hoppers. Taking the mod out asks about what's in them first.
- Example Gems: a Ruby Pouch, worn on the back and opened with O; the Ruby Crate opens in the hand; the Ruby Wings are seen; gemwood has signs; nine books fit in every bookshelf.

## Next (branch `holiday`): Phase 2 step 9l, what the top 100 mods still needed

Design: `docs/design/step9l.md`.
- **Blocks of any of vanilla's kinds**: `reg.block("ruby_door").copy_of("minecraft:oak_door").vanilla_behavior()` is a door for players with Weld Client
  too; so are stairs, slabs, walls, fences, buttons, leaves and flowers. Until now their game refused all but plain blocks, ores and lamps. A door's or a
  tall flower's item places both halves.
- Such a block is in the tags that say its kind (`fences`, `mob_interactable_doors`, `stairs`), so vanilla treats it as one; not in those that say what
  it's made of (`oak_logs`, `c:ores`).
- **States of a mod's own**: `.state("cushion", &["none", "red", "blue"])`, `.state_number("wear", 0..=3)`, `.state_bool("folded")`; `.faces_player()`,
  `.faces_all()`, `.axis()` turn it when it's placed. `ctx.world().set_block(pos, ctx.state().with("cushion", "red")?)` changes one.
- **Shapes**: `.shape(&[[2, 0, 2, 14, 8, 14]])` in sixteenths of a block, `.shape_when("folded", "true", ..)`, `.shape_also_when(..)`; they turn with the
  block. `.no_collision()`, `.see_through()`, `.waterlogged()`. Light, standing on it and suffocating follow from the shape.
- **Two blocks high**: `.two_high()` is placed, broken and dropped as one; hooks are about the lower half, `ctx.clicked_upper()` says which was clicked.
- **Joining**: `.connects_to_itself()`, `.connects_to("#minecraft:fences")` as a fence, `.in_a_row()` as a sofa.
- **Where it goes**: `.stands_on("#minecraft:dirt")`, `.stands_on_any()`, `.hangs_on_walls()`, or `.placed_as(|ctx| ..)` for a rule of the mod's own.
- A block that ships only models gets its blockstate file made: turned the way it faces, `<name>_lower` and `<name>_upper`, `<name>_side` where joined.
- **Saves**: a state or a word that's gone or new in an update loads as the usual one; `reg.migrate_state(chair, "cushion", "pink", "red")` for a new word.
- **Sitting**: `ctx.player().sit(ctx.pos(), 0.5)` in a chair's `on_used`. They look out of the chair's front; sneaking gets off, beside it, and so does
  taking the chair away. `.sitting_on()` says where they sit.
- **Sleeping** on any block of a mod: `ctx.player().sleep(ctx.pos())`, by the rules of a bed, but it's no home; `.set_respawn(pos)` makes one.
  `.is_sleeping()`, `.stand_up()`.
- **Sets**: `reg.block_set("ruby_bricks").copy_of("minecraft:stone_bricks").mined_with(..).stairs().slab().wall().register()` adds each block with its
  item, drops, recipes (the stonecutter's too), tags and looks, from one picture. Also `.fence()`, `.fence_gate()`, `.door()`, `.trapdoor()`,
  `.button()`, `.pressure_plate()`. `bricks.block(Piece::Stairs)` and `.item(..)` give one of them. A file of the mod's own wins over a made one.
- **A whole kind of wood**: `reg.wood("gemwood").planks_like("minecraft:cherry_planks").register()`: 15 blocks from log to sapling. An axe strips the logs,
  leaves drop saplings and sticks, and the sapling grows into a tree of the wood's own (or `.tree("ruby_tree")`, a feature file).
- On any block: `.strips_to("stripped_ruby_log")` for an axe, `.grows_tree("ruby_tree")` for a sapling. (SteelMC's own saplings don't grow yet.)
- The start of the log says what each set made, how many block states each mod takes and how many are left, and which pictures are missing.
- What can't be copied is refused at the start: blocks with a block entity, pots, candle cakes, stems, amethyst buds and infested blocks.
- **Asking the world**: `ctx.world().time()`, `.is_day()`, `.is_raining()`, `.light(pos)`, `.biome(pos)`, `.ground(x, z)`, `.dimension()`;
  `.entities_near(pos, 8.0).of("#minecraft:undead").list()`, nearest first. `State::in_tag("minecraft:logs")`.
- **Changing it**: `.explosion(pos, 3.0).spares_blocks().by(&player).explode()`, `.grow(pos)` as bone meal, `.set_time(1000)`, `.set_raining(true)`.
- **Asking entities and players**: where exactly, how fast, where they look (`player.looks_at(5.0)`: a block and its side, or an entity), sneaking, on fire,
  names; food, levels, game mode, `count_items("#minecraft:logs")`. **Changing them**: `.push(0.0, 0.5, 0.0)`, `.set_on_fire(60)`, `.set_custom_name(..)`,
  `.remove()`, `.set_stays(true)`, `.feed(..)`, `.give_xp(..)`, `.take_items("minecraft:gold_ingot", 4)`, `.set_game_mode(..)`.
- **Searches**: `let search = reg.on_found(|ev| ..)`, then `ctx.world().find_biome(&search, "#minecraft:is_ocean", pos, &player)` or `.find_structure(..)`.
  The server goes on meanwhile; the answer comes as an event.
- **Loot for each player**: `ctx.world().loot_table(pos)` of a chest nobody opened, `.give_loot(table, pos, &player)` rolls it for one.
- **Carrying**: `let held = reg.carried("held")`, then `ctx.world().pick_up_block(pos, &held, &player)`, `entity.pick_up(&held, &player)` and `.put_down(..)`: a
  chest with all in it, or a creature. It's saved with the player, and put down where they die.
- **More events.** Asked before, where `Verdict::Cancel` stops it: `on_block_place` (`ev.positions()`: both halves), `on_explosion` (`ev.blocks()`,
  `ev.spare(..)`, `ev.entities()`, `ev.spare_entity(..)`), `on_entity_spawn` (`ev.reason()`: an egg, a spawner, a command, breeding ..),
  `on_entity_despawn`, `on_pickup` (items, arrows, experience; by mobs too), `on_projectile_hit`, `on_sleep`, `on_piston` (`ev.blocks()`), `on_fluid_flow`.
  Told after: `on_item_dropped`, `on_crafted`, `on_woke`. `.across_chunks_only()` on pistons and fluids for land that belongs to someone.
- `ev.open_menu(menu, "Title")` in `on_block_use` opens a mod's screen in place of a vanilla block's.
- What such a handler changes in the world is done when the tick ends; an explosion that causes another can't go on for ever (16 in a tick).
- **Kinds of recipes of a mod's own**: `reg.recipe_kind("polishing").inputs(1..=2).number("time", 100).register()`, its recipes files in
  `data/<mod>/recipe/` with `"type": "<mod>:polishing"`: ingredients by item, tag or amount, results with a chance, a tool that isn't used up. Other
  mods add to it or change it. A machine asks `ctx.recipe(polishing, &["input"])` and makes it with `ctx.craft(&recipe, "output")`; a slot
  `.accepts_recipe(polishing)` takes only what some recipe uses.
- **Crops**: `reg.block("ruby_sprout").copy_of("minecraft:wheat").crop(3)` grows as wheat does, bone meal and all; `.grows("age")` for a block with states of
  its own. `reg.item("ruby_seeds").places(sprout)`: an item that places a block with another name.
- **Tools and armour**: `reg.item("ruby_pickaxe").gear(Gear::Pickaxe, Tier::Diamond).made_of("example_gems:ruby")` is vanilla's of that tier with a recipe,
  tags, repair and model made; `.tool_speed(9.0)`, `.attack(8.0, 1.6)`, `.also_tool(Tool::Shovel)`, `.protection(4.0)`, `.toughness(3.0)`,
  `.knockback_resistance(0.1)`, `.enchantable(18)`, `.worn_texture("ruby")`. `reg.gear_set("ruby", Tier::Diamond, "example_gems:ruby", &Gear::ALL, ..)` is
  all nine at once.
- **Food**: `.always_edible()`, `.eaten_in(20)`, `.drunk()`, `.effect("minecraft:regeneration", 100, 2, 1.0)`, `.leaves("minecraft:bowl")`; `reg.on_eaten(..)`.
- **Things thrown**: `reg.item("ruby_dart").copy_of("minecraft:snowball").throws(|t| t.speed(2.2).damage(4.0).on_hit(|ev| ..))`; players see the item fly.
  Any entity throws one from code: `mob.throw_at(Item::new("example_gems:ruby_dart"), &target)`.
- **Gliding**: `.extra_slot("back", |w| w.glides())` lets its wearer glide as with an elytra.
- **Riding** a mod's mob: `.rideable(1.0)` is steered by who clicks it, `.seat(up, forward)` says where they sit (several for passengers),
  `.flies_ridden()` flies. `player.ride(&mob)`, `.riding()`, `.riders()`, and `.stand_up()` to get off.
- **An item needs only its picture**, `textures/item/<name>.png`: its model is made when the mod ships none, as tools' and armour's already was.
- **Weld Client** 0.1.15 (bundle format 20) is needed where a mod has any of these.
- Example Gems: a **ruby door**, a **ruby bloom**, a **ruby chair** (a click with wool lays a cushion on it), a **ruby lamp post**, a **ruby rail** and a **ruby bedroll**; **ruby bricks** with stairs, slab and wall, and
  **gemwood**, a kind of wood; a **ruby staff**, **ruby gloves** that carry chests and creatures, and a **ruby compass** that finds a village; ruby blocks
  shield what touches them from explosions, and pistons can't move them.

## Next (branch `holiday`): Phase 2 step 9k, values on things and extra slots

Design: `docs/design/step9k.md`.
- **Values on items**: `let mined = reg.item_data::<u32>("mined")`, then `mined.update(&ev.tool(), |n| *n = Some(n.unwrap_or(0) + 1))`. Any type
  `serde` can write. They go where the item goes: chests, the ground, other players. For what a player uses, holds or mines with, and for the
  items in a block or on a screen: `ctx.set_value("wand", &charge, 100)`. At most 2 KB each. The players' games see them.
- **Items made with values**: `Item::new("example_gems:wand").count(2).with(&charge, 100)`, for `ev.player().give(..)`, `world.drop_item(pos, ..)` and
  `ctx.insert_item("slot", ..)`.
- `ev.player().held(Hand::Main)`: the item in anyone's hand, with its values and enchantments. `ev.player().wear_out(Hand::Main, 1)` wears it as use does.
- **Values on creatures**: `let mood = reg.entity_data::<String>("mood")`, `mood.set(&ev.entity(), ..)`, for every mob, vanilla's too, and for players.
- **A removed mod's values** are taken out of a save as its items are, wherever they are, so the items stack with others again.
- **Extra slots** to wear things in: `reg.item("ruby_ring")..extra_slot("ring", |w| w)`. Eight names mean the same to every mod: `head`, `necklace`, `back`,
  `belt`, `hands`, `ring`, `feet`, `charm`; `reg.extra_slot("ring").count(2).register()` for more than one, or for a slot of the mod's own. Other items go in
  by the tag `weld:worn/ring`. One item in a slot, at most 27 slots.
- What's worn drops at death as armour does, unless `keepInventory` is on or the item is worn with `.keeps_on_death()`.
- **The server's owner** decides how many there are: `[extra_slots]` in `config/weld/weld_api.toml`, 0 for none. What was in a slot that's gone goes back to
  its player, with a line in chat. `/weld worn` shows what you wear, `/weld worn of <player>` what others do, `.. clear` empties it (operators).
- **What worn things do**: `.extra_slot("ring", |w| w.modifier("minecraft:max_health", Change::Add, 4.0).effect("minecraft:night_vision", 1))`, for as long as
  it's on; two rings count twice, an effect once. `.on_tick(20, |ctx| ..)`, `.on_put_on(..)`, `.on_taken_off(..)`, `.only_one()`, `.can_wear(|ctx| ..)`.
  `ctx.player()`, `ctx.item()` with its values, `ctx.wear_out(1)`. `reg.on_worn_changed(..)` hears of everyone's.
- **Asking and changing**: `ev.player().wears("example_gems:ruby_ring")`, `.worn("ring")`, `.worn_all()`; `.wear_new("ring", item)`, `.wear_held(hand, "ring")`,
  `.take_off("ring", 0)`, `.remove_worn("ring", 0)`.
- **Getting them on**: a right-click with the item, or the extra slots' screen: a small button by your picture in the inventory, or a key of your choice
  (Options, Controls, Inventory: "Extra slots"). What an item does when worn is in its tooltip.
- `ctx.open_menu(menu, "Title")` in a key's hook opens one of the mod's screens.
- **Fixed**: returning from the End filled up health that came from a mod's lasting change for free.
- **Weld Client** 0.1.15 (bundle format 18) is needed on servers with extra slots.
- Example Gems: a **ruby ring** (two hearts each, on two fingers), the Ruby Charm in a charm slot too, and the ruby pickaxe tells how many blocks it mined.
- **A player's Weld file that can't be read refuses the join**, as SteelMC's own does. Until now it counted as empty and was then lost.
- WebAssembly mods: the same calls (`weld:api@0.1.19`).

## Next (branch `holiday`): Phase 2 step 9j, biomes and dimensions

Design: `docs/design/step9j.md`. Nothing new in Weld Client; players without it see the biomes too.
- **Biomes**: `reg.biome("ruby_grove").copy_of("minecraft:forest").instead_of("#minecraft:is_forest", 0.1).grass(0xb04060).register()`: like a vanilla
  biome, and what differs. In land made from then on. Colours of the sky, fog, water, grass and leaves, rain, snow, music, a steady sound,
  particles in the air.
- **Where**: `.instead_of(biome or #tag, share)` takes a share of a vanilla biome's places, in patches of about `.size(400)` blocks;
  `.in_caves(share)` lies in the overworld's caves. All other land stays as it was for a seed, strongholds too.
- **What's there**: `.generate(feature, step)` and `.dont_generate(..)`, `.creature("minecraft:cow", 20, 2..=4)` and `.no_creatures()`,
  `.no_structures()`, `.in_tag(..)`. It has the copied biome's tags, features, animals and structures otherwise. Ores, buildings and mobs
  find it by name: `.in_biomes("example_gems:ruby_caves")`.
- **What it's made of**: `.ground("ruby_moss", "minecraft:dirt", 3)` (a block of the first, three of the second), `.sea_floor(..)`,
  `.replaces("minecraft:stone", "ruby_stone")` (or a `#tag`), `.surface_of("minecraft:desert")` for the ground of another vanilla biome.
- **A file** says more, field by field, in vanilla's format: `data/<mod>/worldgen/biome/<name>.json`.
- **A removed mod's biomes** become the vanilla ones they were copies of. `reg.migrate_rename("old_grove", grove)` for a renamed one.
- `/weld locate biome <name or #tag>` finds the nearest, for operators (SteelMC's `/locate` knows structures only).
- **Dimensions**: `reg.dimension("ruby_depths").land(Land::Overworld).biome("ruby_grove", 3).biome("minecraft:dark_forest", 1).night().register()`:
  the overworld's, the Nether's or the End's land, with hills of its own. `.replaces("minecraft:stone", ..)` everywhere in it, `.sky(..)`, `.fog(..)`,
  `.light(..)`, `.day()`, `.night()`, `.no_sky()`, `.clouds(..)`, `.beds(..)`, `.anchors(..)`, `.water_evaporates()`, `.scale(..)`, `.no_structures()`.
  Its world is made by itself in the default domain; a `worlds.toml` that lists it decides instead (`generator = "example_gems:ruby_depths"`).
- **Going there**: `/weld go <dimension>` for operators; in code `player.send(depths, pos)` or `player.send_to_ground(depths, x, z)`, for any entity.
  `.in_caves_of("ruby_depths", 0.6)` puts a biome in its caves.
- **Portals**: `.portal(Portal::frame("ruby_block").lit_with("ruby").color(0xd02040))` on a dimension. A frame as the Nether's, 2 to 21 wide and
  3 to 21 high inside, lit by using the item in it. Going through and waiting are as in the Nether's; on the other side one of the same blocks is
  found or built, and the way back leads to the overworld. The swirl comes in the mod's colour by itself.
- `reg.on_dimension_changed(|ev| ..)`: a player is in another dimension, `ev.from()` and `ev.to()`.
- **A dimension whose mod is gone** doesn't stop the start: its world stays on the disk, unloaded, and is there again when the mod is. Who was in
  it starts in the overworld, and a copy of their file is kept in `backups/`. `reg.migrate_rename("old_depths", depths)` for a renamed one.
  `weld steel world delete <saves> <dimension>` and `reset <saves> <dimension> [--new-seed]` take its land away, to `backups/`.
- `.if_there()` after `.biome(..)` or `.replaces(..)` in a dimension: another mod's, which may be missing.
- Example Gems: **Ruby Depths**, a red night over groves and dark forests on granite, behind a portal of ruby blocks lit with a ruby. A **ruby grove** in a tenth of the forests, on packed mud, and **ruby caves** of tuff with red water and much more ruby ore.
- WebAssembly mods: the same calls (`weld:api@0.1.19`).

## Next (branch `holiday`): Phase 2 step 9i, mobs of a mod's own

Design: `docs/design/step9i.md`. Needs Weld Client 0.1.15 on servers with mods' mobs (bundle format 17).
- **Mobs**: `reg.mob("ruby_golem").size(1.4, 2.7).health(60.0).attack(8.0).sounds(MobSounds::of("minecraft:iron_golem"))
  .goals(|g| g.float().melee(1.0).stroll(0.6).look_around()).targets(|t| t.who_hurt_me()).drops(..).register()`. `/summon` makes one,
  and it's saved with the world. A creature or a monster (`.kind(MobKind::Monster)`: not in Peaceful, no lead, goes away far from players).
- `.spawn_egg()` adds its egg to the mod's creative tab.
- **Models from Blockbench**: export a Bedrock model to `assets/<mod>/geo/<name>.geo.json`, its picture to `textures/entity/<name>.png`,
  and that's how it looks; no code. It's checked at start, every mistake named with its bone. A bone called `head` turns to where the mob
  looks. Box UV only. Without a model it's a plain box of its size. An egg with a picture (`textures/item/<name>_spawn_egg.png`) needs
  nothing else.
- **Animations from Blockbench** for them: `assets/<mod>/animations/<name>.animation.json`. "idle", "walk", "attack" and "death" play by
  themselves; any other when the mod says so, `entity.play("shiver")`, until `entity.stop_playing(..)` for one that loops. Linear, smooth
  and step keyframes; formulas are refused at start, by name.
- **Code for mobs**: `.on_tick(100, |ctx| ctx.me().heal(1.0))`, `.on_use(|ctx| ..)` for a right-click (`ctx.held()`, `ctx.take_held(1)`),
  `.on_hurt(..)` and `.on_death(..)`.
- **Orders**: `me.walk_to(pos, 1.0)` and `me.look_at(id)` with `.orders()` in its goals, `me.attack(id)`, `me.stop()`; `me.order()` says how
  the walk goes (`Walking`, `Arrived`, `NoWay`, ..), `me.target()` whom it fights.
- **Values kept with a mob**: `let home = reg.entity_data::<(i32, i32, i32)>("home")`, `home.set(&ctx.me(), ..)`, saved with it.
- **Mobs that appear by themselves**: `.spawn(Spawn::in_biomes("#minecraft:is_mountain").up_to(2).every(120).group(1..=3))` while playing, near
  players; `.in_new_chunks(2.0)` with new land, about so many groups in 100 chunks. Creatures under the open sky, monsters in the dark. For
  mods' mobs only; vanilla's animals stay where they were for a seed.
- **Animals**: `reg.animal("ruby_beetle").food("#example_gems:beetle_food").goals(|g| g.like_a_cow())` has young, is bred with its food and
  follows it. The young are the same model at half its size. In code: `ctx.me().is_baby()`, `set_baby(true)`. Example Gems has a ruby
  beetle, in forests.
- `ctx.world().spawn(golem, pos)` in any hook: a new mob, a mod's or vanilla's.
- Example Gems: a **ruby golem**, which guards the place where it was made, mends itself slowly, and at once with a ruby. A few live in the
  mountains.
- **Every player needs Weld Client** on a server with mods' mobs: `require_companion = false` stops the start, naming the mob.
- **A removed mod's mobs** are taken out of a save as its blocks are: in chunks, spawners, hives, spawn eggs, under players, and in the
  counts of kills. Who rode one stays, where it was.
- `reg.migrate_rename("old_golem", golem)` for a mob (its egg goes along), and for an item. **Fixed**: a renamed block's item in a chest or a
  hand counted as removed; it's renamed too now.
- WebAssembly mods: the same calls (`weld:api@0.1.19`).

## Next (branch `holiday`): Phase 2 step 9h, what the world generates

Design: `docs/design/step9h.md`. Nothing new in Weld Client.
- **Ores**: `reg.ore("ruby_ore").replaces("#minecraft:stone_ore_replaceables", "ruby_ore").vein(5).per_chunk(6)
  .between(-48, 32).register()`, with `.one_in(chunks)`, `.even()`, `.hidden(chance)` and `.in_biomes(..)`. In new chunks.
- **Features** in vanilla's format: `data/<mod>/worldgen/feature/`, `placed_feature/` and `processor_list/`, every kind
  SteelMC has. `reg.generate("ruby_geode", Step::LocalModifications, "#minecraft:is_overworld")` puts one in biomes,
  `reg.dont_generate("minecraft:ore_diamond", ..)` takes one away. A file with vanilla's name replaces vanilla's.
- **Vanilla's features stay where they were** for a seed: a mod's come after them.
- What would stop the server while it makes some far chunk (an empty list, a tag that doesn't exist, a loop, ..) is an
  error at start, all of them at once.
- **Loot of every kind**: `data/<mod>/loot_table/<any path>.json` is a table for chests, mobs, fishing, gifts and the rest,
  in vanilla's format; under vanilla's name it replaces vanilla's. The functions chests use are read too (`enchant_randomly`,
  `enchant_with_levels`, `set_enchantments`, `set_damage`, `set_potion`, `set_name`, ..), a biome or dimension as a condition, and what kind
  of damage killed a mob. A condition that can't work in that kind of table is an error at start.
- `reg.change_loot("minecraft:chests/village/village_weaponsmith", Loot::current().chance(0.5, |l| l.item("example_gems:ruby")))`
  adds to a table (or replaces it) without a file; mods' changes add up. `ctx.world().drop_loot(pos, table)` drops one roll.
- **Buildings**: save one with a structure block, put it in `data/<mod>/structure/`, and
  `reg.building("ruby_shrine").in_biomes("#minecraft:is_forest").every(24).register()` lets the world generate it, with `.underground(..)`,
  `.sunk(..)` and `.processors(..)`. Chests in it are filled from their loot table. Files saved by older versions work.
- `reg.add_to_pool("minecraft:village/plains/houses", "gem_stall", 3)` adds a house to vanilla's villages (mods' houses add up),
  `reg.add_to_set(..)` a whole structure to a set, and `reg.dont_generate_structure("minecraft:mansion")` takes one out.
- **Structures in vanilla's format**: `worldgen/structure/` (jigsaw ones), `template_pool/` and `structure_set/`, with everything they
  name checked at start. A changed biome tag (`#minecraft:has_structure/village_plains`) works for vanilla's structures too.
- What a removed mod had planned in chunks that aren't finished is left out, where SteelMC would stop.
- **Advancements** in vanilla's format: `data/<mod>/advancement/first_ruby.json`, shown in the game's own screen, with
  rewards. Earned by `inventory_changed`, `location` (a biome, dimension or structure), `placed_block`,
  `player_killed_entity`, `entity_killed_player`, `consume_item`, `recipe_crafted`, `changed_dimension`, `slept_in_bed`
  and `tick`; `impossible` for the ones only code gives.
- `player.award("example_gems:ruby_miner")`, `.award_part(..)`, `.revoke(..)`, `.has_advancement(..)`, and `reg.on_advancement(|ev| ..)`
  when a player completes one. A removed mod's progress is kept for when it returns.
- The weaver: `[[insert]]` can copy a file of the server's (`copy`, `rename`), and a hook's target can be a `static` set up by
  a `LazyLock`.
- WebAssembly mods: WIT `weld:api@0.1.19`; `weld-mod` gains the same calls.
- Example Gems: **ruby ore generates**, about six small veins in each chunk; rubies in village weaponsmiths' chests and now and
  then on a blaze; `/gems treasure`; a **ruby shrine** in forests and a **gem stall** in plains villages;
  the advancements "First Ruby", "Shrine Finder", "Ruby Miner", "Sweet Tooth" and "Sharper Than Iron".

## Next (branch `holiday`): Phase 2 step 9g, sounds, particles, effects and more

Design: `docs/design/step9g.md` (with its "As built" notes). Needs Weld Client 0.1.11 on servers with a mod's sounds or
particles (bundle formats 12 and 13), 0.1.12 for attributes (14), 0.1.13 for
effects and potions (15), 0.1.14 for music discs and trim materials (16).
- **Sounds**: put `hum.ogg` in the mod's `sounds` folder, then `reg.sound("hum").register()`. Weld writes the `sounds.json`,
  picks between `hum_1`, `hum_2`, .. and warns about a file that's missing, stereo or not Ogg Vorbis. Play one with
  `ctx.world().sound(pos, hum).volume(0.5).play()`, or for one player with `ctx.play_sound(hum)`.
- **A block's own sounds**: `.sounds(BlockSounds::of("minecraft:amethyst_block").step(chime))`.
- **Particles**: put `ruby_sparkle.png` in `textures/particle`, then `reg.particle("ruby_sparkle").glows().rises().fades()
  .register()`, and `ctx.world().particles(pos, sparkle).at(0.5, 1.2, 0.5).count(5).spread(0.2).send()`. Vanilla's work by
  name, with colours, blocks and items through `Particle::dust`, `::block`, `::item` and `::colored`.
- **Attributes**: `reg.attribute("gem_luck").range(0.0, 10.0).on_players().register()`, read with
  `ctx.player().attribute(gem_luck)`. `reg.change_attribute("minecraft:max_health").range(1.0, 4096.0)` changes vanilla's
  ranges and what a kind of entity starts with, and `.modifier(..)` on an item changes them for whoever wears it.
- **Entities a mod can act on**: `ctx.player()` and `world.entity(id)` give one to read, `heal`, `hurt`, `give_effect` and
  `change` (more hearts that last over a restart and a death).
- **Effects**: `reg.effect("ruby_sight").beneficial().color(0xE0115F).every(20, |ctx| ..).register()`, with `.on_start`,
  `.on_end` (once, however it ended), `.instant`, `.changes(attribute, how, amount)` per level, a sound and a particle.
  Its picture is `textures/mob_effect/ruby_sight.png`.
- **Potions**: `reg.potion("ruby_sight").effect(sight, 3600, 1).register()` gives the bottle, the splash and lingering one
  and the arrow. `ctx.give(&potion.bottle(), 1)`: wherever a mod gives or drops an item, it can now be written as `/give`
  takes it, components and all.
- **Enchantments and damage types** are data files in vanilla's format: `data/<mod>/enchantment/gem_finder.json` and
  `data/<mod>/damage_type/polisher.json`; a file with vanilla's name replaces vanilla's. A part SteelMC doesn't do yet is
  refused, and named. What no file can say goes in code: `reg.enchantment_code("example_gems:gem_finder")
  .on_block_broken(|ev, level| ..)`, with `.on_hit` and `.every`. `entity.enchantment("minecraft:looting")` reads a level.
- **Music discs, armor trims and banner patterns**: `reg.item("ruby_disc").copy_of("minecraft:music_disc_cat").plays(tune)`
  is a whole disc. `.trim_material("example_gems:ruby")` and `.banner_patterns(..)` name files that may be `{}`:
  `data/<mod>/trim_material`, `trim_pattern`, `banner_pattern` and `jukebox_song`.
- **Recipe results take any component** (a trim, enchantments, a name, ..), several at once, and so does `set_components`
  in loot tables.
- `entity.tell(..)` and `entity.show_above_hotbar(..)` talk to a player.
- **Names on items**: a chunk with an item that names a missing mod's attribute, sound, enchantment and so on stays on
  disk, and taking the mod out removes just that name from the item. Before, SteelMC dropped the whole item.
- `migrate_rename` takes attributes, effects, potions, sounds, enchantments and damage types as well as blocks.
- WebAssembly mods: WIT `weld:api@0.1.19`; `weld-mod` gains the same calls.
- Example Gems: the polisher hums and sparkles, walking on ruby blocks chimes, a **Ruby Charm** (new) in the off hand gives
  luck and hearts, and `/gems luck` and `/gems hearts` show and set them; using a polished ruby gives **Ruby Sight** (new), which
  also comes as a potion. **Gem Finder** (new), from the enchanting table on a pickaxe, gives a ruby more per level, and
  standing on a polisher hurts. A **Ruby Disc** (new), iron armor with a ruby trim, and a banner with a gem on it.

## Next (branch `holiday`): Phase 2 step 9f, blocks that hold items and work

Design: `docs/design/step9f.md` (with its "As built" notes). Needs Weld Client 0.1.8 on servers with a block that keeps
something (bundle format 9), 0.1.9 for grids and crates (10), 0.1.10 for shown items (11).
- **A block keeps its screen's items**: `.keeps(menu)` on a block, and `.slot`, `.slots`, `.number` for what no screen
  shows. They stay when the screen closes and over a restart, everyone who looks sees the same, and they drop when the
  block is broken. The screen opens by itself when the block is used, and pistons can't move the block.
- **It works on its own**: `.on_block_tick`, with `ctx.sleep()` and `sleep_for(n)` so that an idle machine costs next to
  nothing; `convert` (take and make, both or neither), `cooked` and `fuel_ticks` (the server's recipes and fuels),
  `set_signal` for comparators, `viewers()`.
- **Every other hook of the block reaches it** through `ctx.kept()`; `put_held` and `give` move real stacks between a
  player's hand and the block, enchantments and all.
- **Between blocks**: `world.move_items` (chests, furnaces and other mods' blocks too, by the rules hoppers have),
  `move_number` and `number` for energy and the like.
- **`.keeps_items_when_broken()`**: a shulker box of your own.
- **`.slots("items", 8, 18, 9, 3)`**: a grid in one call, on screens too; shift-clicks fill it as a chest.
- **`.shows("input", 0.5, 1.0, 0.5)`**, with `.size`, `.flat` and `.spins`: the item lies on the block, for everyone to
  see.
- **`ctx.send_to_viewers(..)`**: a message to the client parts of whoever has the block's screen open.
- **Loot files** read `copy_components`, `copy_state` and `location_check` (blocks): 1,200 of vanilla's 1,201 block tables.
- Taking a mod out also finds blocks that merely stopped keeping things, and says how many items they hold.
- A mod's hooks no longer run while a container or an inventory is locked, so two players can't make the server wait for
  itself; what a screen's hook asks of the world happens right after it.
- WebAssembly mods: WIT `weld:api@0.1.18`; `weld-mod` gains the same calls.
- Example Gems: the Ruby Polisher works while its screen is closed, shows its rubies on top, keeps its name, and takes
  rubies from a **Ruby Crate** (new) beside it.

## 0.2.20 (2026-12-22): Phase 2 step 9e, settings

Design: `docs/design/step9e.md` (with its "As built" notes for 9e-1 to 9e-4). No Weld Client change.
- Mods **declare settings in code**: `reg.setting("sense_radius", 8).range(1, 16).help("..").register()` gives a
  handle to `get()` in any hook. A setting is a number, `bool`, text, list, map or a struct with serde's derives.
- Weld **makes and keeps the file**, `config/weld/<mod>.toml`: each setting under its help, limits and default. New
  settings are added; the admin's comments, order and other keys stay. A misspelled name gets a warning with the
  nearest one.
- **`/weld config <mod> <setting> set <value>`** (ops only) changes one while the server runs, and `/reload` reads
  files edited by hand: all of a mod's changes go in, or none. `.on_change(..)` runs the mod's code after a change. A
  setting a mod read while registering waits for the next start, and the command says so.
- **`.synced()`** sends a setting to the mod's client part, at join and after every change:
  `ctx.setting::<bool>("polish_sparkle")` and `c.on_setting(..)` in `weld-client-mod`.
- **Weld's own settings** (`weld_api.toml`) work the same, so the install message, `on_mod_failure` and the time limits
  change live.
- **Changed: a mistake in a settings file stops the start**, listing every mistake with its line. Before, one typo in
  `weld_api.toml` gave every setting its default. The time limits have a smallest and largest value now
  (`tick_limit_ms`: 50 to 600,000).
- Message channels starting with `weld:` are Weld's own; mods can't use them.
- Woven mods that don't use the API keep `config.toml` and `weld::config`.
- WebAssembly mods: WIT `weld:api@0.1.17`; `weld-mod` gains the same settings.
- Example Gems: `sense_radius`, `vein_size`, `polish_ticks` and `polish_sparkle`.

## 0.2.19 (2026-12-22): Phase 2 step 9d, commands and permissions

Design: `docs/design/api.md` 9d (with its "As built" notes for 9d-1 and 9d-2). Needs Weld Client 0.1.7 when a mod's
block has `on_used` (bundle format 8).
- Mods **add commands**: `reg.command("gems")` with literals, arguments of every kind SteelMC has (but the
  permission ones), aliases, an optional last argument, and completions from a list or from code. They sit in
  SteelMC's own command tree, so tab completion, `/execute` and the console work as for a built-in. A name that's
  taken is reachable as `/<mod>:<name>`, with a warning at start.
- Commands are **for ops unless the mod says `.everyone()`**: `<mod>.command.<name>` in `/perms` or `groups.toml`,
  and `.needs_permission()` gives a sub-command its own.
- A command's `Err` is its red reply, not a mod failure; one that makes too many changes makes none.
- Mods **declare permissions of their own** with `reg.permission("vein_mine")` and ask them in any hook that has a
  player (`ev.allowed(&vein)`), or of any player by id. World and domain rules count, and `/perms` suggests them.
- `player_id()` on `on_used` and screen hooks.
- Fixed: right-clicking a mod's block with a block in hand played that block's place sound; shift-clicking out of a
  screen with a backward route filled the inventory before the hotbar.
- WebAssembly mods: WIT `weld:api@0.1.16`; `weld-mod` gains the same commands and permissions.
- Example Gems: `/gems` (or `/rubies`), `/gems reset <player>`, and vein mining needs `example_gems.vein_mine`
  (allowed unless denied).

## 0.2.18 (2026-12-21): Phase 2 step 9c, saved data

Design: `docs/design/api.md` 9c (with its "As built" notes for 9c-1 to 9c-3). No Weld Client change.
- Mods **keep values across restarts**, per player (per domain), world, server (per domain), chunk and block:
  `reg.player_data::<T>("key")` (and `world_data`, `server_data`, `chunk_data`, `block_data`) give a handle with
  `get`, `set`, `update` and `remove`; values are serde types, stored as JSON. Changes join the hook's queue, so
  a hook that fails or a cancelled use leaves nothing half-done.
- Stored **beside SteelMC's files**, never inside them: `<uuid>.weld` next to each player file, `weld.bin` and
  `weld_server.bin` in a world's `data/`, and `<world>/weld/r.<x>.<z>.weld` per region for chunks and blocks
  (written on the five-minute autosave and at shutdown).
- **Block data goes with its block**: dropped when the block there becomes another block.
- **A removed mod's data is kept** for when it comes back. The removal question gets a third answer, `all`, that
  deletes it too, and `remove_mod_data = true` in `config/weld/weld_api.toml` does that without asking; both back
  the files up first. `weld steel world forget <saves folder> <mod>` deletes the data of a mod that left nothing
  else, and `weld steel world check` lists each mod's data and keys no mod declares any more.
- The save tools (`world check`, `world forget`) work from the server folder, so they see its package mods and
  settings: before, `check` called packages removed and their chunks unloadable.
- WebAssembly mods: WIT `weld:api@0.1.15`; `weld-mod` gains the same five handles.
- Example Gems: your mined ruby count and the server's, told when you join; each polisher counts what it polished.

## 0.2.17 (2026-12-20): Phase 2 step 9b, events II: using, damage and death, ticks, respawn, chat, the server

Design: `docs/design/api.md` 9b (with its "As built" notes for 9b-1 and 9b-2). No Weld Client change.
- **Damage and death** of any living entity, players included: `on_entity_damage` (cancel, or `set_amount`;
  `/kill` and the void aren't asked), `on_entity_damaged` after a hit lands, `on_entity_death` (once; not for a
  totem save). An `EntityView` reads the entity's type, id, position, health, held items and player name.
- **The server**: `on_server_tick`, `on_server_started` (once, before any join) and `on_server_stopping` (before
  the final save), on the main loop with every world idle; they reach any world and the online players.
- **Players**: `on_item_use`, `on_block_use` and `on_entity_use` (`UseVerdict`: pass, cancel, handled; a cancel
  drops every mod's changes from that use and resyncs the client), `on_chat` (a cancel drops the line),
  `on_player_tick`, `on_player_respawned` (`after_death`).
- **Breaking blocks as a player**: `break_block_as_player(pos)` queues a break that runs at the player's next tick
  with their tool, drops, events and protection, checked again then; `by_mod()` tells a mod its own breaks.
- The weaver hooks trait default methods (`Trait::method`).
- WebAssembly mods: WIT `weld:api@0.1.14`, every new event in both forms.
- Example Gems: a ruby in the off hand halves fall damage, a death message with your position, log lines at start
  and stop, and the **ruby pickaxe**, which mines a whole ruby vein.

## 0.2.16 (2026-12-20): Phase 2 step 9a, data files I: tags, recipes, block loot tables

Design: `docs/design/api.md` 9a (with its "As built" notes for 9a-1 to 9a-3). No Weld Client change.
- Mods ship **data files** in Fabric's layout, `data/<namespace>/...`: woven mods have them embedded by the weave,
  packages carry them (and may be data only: `mod.wasm` is optional from `weld_api = "0.1.13"`). Fabric and
  NeoForge **load conditions** are read; an unknown condition counts as met, with a warning, as in Fabric.
- **Tags** resolve through one graph: vanilla's files, the server's lists, Fabric's conventional `c:` tags
  (shipped with weld_api, Apache-2.0) and mods' files and calls, so an entry reaches every tag that includes its
  tag. Every vanilla tag in all 22 registries still equals SteelMC's.
- **Recipes**: `data/<ns>/recipe/*.json` of every vanilla kind add recipes, replace them (another namespace's
  id), or remove them (conditions not met). All 1,763 vanilla recipe files read exactly as SteelMC compiled them
  (brewing files, which SteelMC doesn't load from data, are refused by name); two mods replacing one recipe is an
  error naming both.
- **Block loot tables**: `data/<mod>/loot_table/blocks/<b>.json` is the mod's block's drops; another namespace's
  overrides that block's table. Run by an interpreter that mirrors SteelMC's loot compiler: all 1,154 vanilla
  block tables Weld reads give the same drops and random draws as the compiled ones (1.16 million runs); the 47
  others use features SteelMC can't run yet and are refused by name. Vanilla's tool rule applies, `Loot::like`
  follows overrides, predicate files are read, and conflicting overrides and `change_drops` are errors.
- WebAssembly mods: WIT `weld:api@0.1.13` (a version bump, no new functions).
- Vanilla's data files are embedded by steel-core's build script, not the weave (fixes CI on a fresh checkout).
- Example Gems: its ore tags, a **ruby block** with recipes both ways, smelting and blasting the ore, and its
  drops, all as data files.

## 0.2.15 (2026-12-20): Phase 2 step 8f, client code

Design: `docs/design/client.md` 8f (with its "As built" notes). Needs Weld Client 0.1.6 (bundle format 7) on
servers whose mods have client parts.
- A mod's **client part**: `[client] crate = "client"` (and an optional `source` link) in `mod.toml` names a crate
  written against the new `weld-client-mod` (WIT `weld:client@0.1.0`). It runs in the player's game, sandboxed in
  Weld Client, only after the player says yes: it draws on the mod's HUD and over its screens, reacts to its
  keys, screens, ticks and messages, reads a snapshot of the player, and sends messages back.
- `weld mod build` and the weave build it for `wasm32-unknown-unknown` and check it (only Weld Client's imports,
  one capped memory, no start function, size and function limits, the world's exports); the server checks it
  again and sends it in the bundle (format 7: `weld/code/<mod>.wasm` and a `code` list).
- Messages between a mod's parts: `ctx.send_to_client(channel, bytes)` and `ctx.has_client_code()` on every
  context with a player and a mod, `reg.on_client_message(channel, |ctx, bytes| ..)`. Incoming `weld:mod`
  messages are read strictly (under 32,767 bytes, 16 per player per tick) and run in the player's tick; a part
  Weld Client switched off (`weld:code_off`) sends nothing more.
- WebAssembly mods have the same API (WIT `weld:api@0.1.12`: `send-to-client` and `has-client-code` on those
  contexts, `on-client-message`, `message-context`, `call-client-message`); `weld-mod` gains the `messages` module.
- CI installs the `wasm32-unknown-unknown` target.
- Example Gems: the **Ruby Polisher sparkles** over its output slot when a ruby is done, for players who run its
  client part.

## 0.2.14 (2026-12-19): Phase 2 step 8d, HUD elements and keys

Design: `docs/design/client.md` 8d (with its "As built" notes). Needs Weld Client 0.1.5 (bundle format 6) on
servers whose mods have HUD elements or keys.
- `reg.hud("bar").bar(sprite)` / `.text(max_chars)` / `.icon(sprite)`, placed with `.at(Anchor, x, y)`. Any hook
  with a player sets them for that player: `ctx.hud().set(bar, 0.4)`, `set_text`, `show`, `hide`. The server
  keeps each player's values, sends only changes, and sends them again when the player rejoins.
- `reg.key("sense").name(..).default_key("key.keyboard.k")` with `on_pressed`, `on_released` and
  `on_held(every, ..)` (every so many ticks while held). Weld Client sends held states; the server ignores
  repeats, runs one change per key per tick, and releases held keys at death and when the player leaves.
- Bundle format 6: the HUD elements and keys in the content list. A mod's HUD sprite that it doesn't ship stops
  the server at start.
- WebAssembly mods have the same API (WIT `weld:api@0.1.11`: `hud-builder`, `key-builder`, `key-context`,
  `set-hud` on every context with a player, `call-key`); `weld-mod` gains the `hud` and `keys` modules.
- Example Gems: **ruby sense**: hold K to see how many ruby ores are within 8 blocks, with a bar that fills the
  closer the nearest one is.

## 0.2.13 (2026-12-19): Phase 2 step 8c, mod screens described by data

Design: `docs/design/client.md` 8c (with its "As built" notes). Needs Weld Client 0.1.4 (bundle format 5) on servers
whose mods have screens.
- `reg.menu("polisher")` describes a screen: slots (`accepts`, `accepts_tag`, `take_only`), the player's
  inventory, shift-click routes with the inventory/hotbar fallback, progress bars, buttons, `reach_from_block`.
  Positions follow vanilla's (where the item is drawn). Mistakes in a layout stop the server with the mod named.
- `on_button` (a press runs at the screen's next tick, or before the items go back if it closes first) and
  `on_tick`, with a `MenuContext`: `item`, `count`, `remove`, `insert`, `move_items` (all or nothing),
  `data`/`set_data`, `tell_player`, `world`. `ctx.open_menu(menu, title)` from a block's `on_used` opens it, only
  for players whose Weld Client finished the handshake. Everything in a screen goes back to the player on close.
- A screen closes when its block is gone, its player walks away, or its mod is switched off.
- Bundle format 5: the screens' layouts and vanilla's menu type count in the content list.
- WebAssembly mods have the same API (WIT `weld:api@0.1.9`: `menu-builder`, `menu-context`, `open-menu`,
  `call-menu-button`, `call-menu-tick`); `weld-mod` gains the `menus` module.
- Example Gems: a **Ruby Polisher**: a ruby in, press Polish, the arrow fills over 3 seconds, a polished ruby out.
- The fake client gains `ready_joins`, and `plain_client` accepts any bundle format.

## 0.2.12 (2026-12-19): Phase 2 step 8b, a creative tab per mod

Design: `docs/design/client.md` 8b. Needs Weld Client 0.1.3 (bundle format 4) on servers whose mods have items.
- Every mod with items gets a **creative tab** for players with Weld Client: named after the mod (`name` in
  `mod.toml`, else its id), its first item on the tab, all its items (block items too) in registration order.
- `reg.creative_tab().icon("ruby").name("Gems")` changes the icon (one of the mod's items or any other) and the
  name, in both forms (WIT `weld:api@0.1.8`: `creative-tab-icon`, `creative-tab-name`). A wrong icon, or a tab on
  a mod with no items, stops the server with the mod named.
- Bundle format 4: the content list's `tabs`; without tabs the content list is as before.
- Weld writes each mod's name for the server (`NAMES`, next to `VERSIONS`); packages keep theirs.
- Example Gems: a "Gems" tab with a ruby on it.

## 0.2.11 (2026-12-19): Phase 2 step 8a, item settings and block light players' clients know

Design: `docs/design/client.md` (all of step 8; 8a is built). Needs Weld Client 0.1.2 when a mod uses it.
- **Item settings**, both forms (WIT `weld:api@0.1.7`): `stack_size`, `durability`, `food`, `fire_resistant`.
  Vanilla's rules are checked at start with the mod and item named (no durability on a stacking item, stacks 1 to
  99, a real saturation).
- **Block light**, both forms: `light(level)` for every state and `light_when(property, value, level)`, checked
  against the copied block's properties; the server's light lookups use it (a hook in steel-registry).
- **Bundle format 3**: per item, the values of the components its settings changed (vanilla's network form,
  base64), and per block its light rules. Only a server whose mods use these sends format 3; others still send
  format 2, byte for byte as before. The values are encoded at start, so a failure stops the start.
- Example Gems: rubies stack to 16 and survive lava, the ruby lamp glows at 6 while dark, and a new Ruby Candy
  (sugar that can be eaten).

## 0.2.10 (2026-12-19): Phase 2 step 7f, removing a mod's content from a world

Design: `docs/design/removal.md`. Before, a world played with a mod that's gone couldn't start; now the start can
take its content out safely.
- **At start**, when the save's content list names blocks or items this server doesn't have any more (a mod
  removed, or one that no longer makes something), Weld scans the world, says what and where, and follows
  **`missing_mods`** in `config/weld/weld_api.toml`: `"ask"` (the default: asks on the console, `yes` removes,
  `no` stops with nothing changed), `"remove"`, or `"stop"`. A lost block property still always stops.
- **The removal**: removed blocks become air (block entities on them go); removed items go wherever they are:
  chests, shulker boxes and bundles inside them, item frames, item entities, entities' equipment, players'
  inventories and ender chests (and SteelMC's `.old` copies), stats; pickaxes keep their `can_break` without the
  removed block. Each affected file is converted beside its original (`.weld-new`), verified from disk (nothing
  removed left, counts add up, edited items still load, untouched parts byte for byte), backed up to
  `backups/weld-removed-<date>-<time>/` (hard links where possible) and swapped in.
- **Crash safe**: a mark (`weld-removal.toml`) lets the next start finish or undo a removal stopped at any step;
  if the mod was re-added meanwhile it asks first. Free space is checked per drive before anything is written.
- **A save lock** (`weld.lock`): a second server on the same save, or a `weld steel world` tool while the server
  runs, is refused.
- Content only in world folders the server doesn't load stays listed as pending (one log line, no question) and
  is removed once that folder is configured again.
- **`weld steel world check`** also lists where content this server no longer has is saved.
- `[[widen]]` takes `visibility = "crate"` (`pub(crate)` instead of `pub`).
- New dependency in Weld API: `fs4` (free disk space).
- Measured: the scan reads about 50,000 chunks a second (16,461 chunks of the test world in 0.33 s).

## 0.2.9 (2026-12-18): Phase 2 step 7e, Ore Pieces

- **The `ore_pieces` example mod** (`mode = "api"`, both forms): an ore mined with a pickaxe one tier too low
  drops a piece of its metal instead of nothing (gold ore with a stone pickaxe, a gold piece); right tier: as
  vanilla. Every ore tagged `c:ores`, vanilla's and any mod's; pieces are per metal (deepslate and plain ores
  share one). Coal and nether gold and quartz ores get none (nothing below wood). Placeholder textures.
- **`ItemBuilder::model(key)`**, both forms: the model an item is drawn with; the bundle writes its item
  definition unless the mod ships one. Items made in a loop get a look without a file each.
- **Changes to drops apply in the mods' load order** also when one mod's come from a late `each` and another's
  straight from `register` (before, the late ones always came last).
- A changed vanilla block keeps its behaviour's type name, so Flint's list of what SteelMC implements doesn't
  grow with every changed ore.
- Example Gems tags its ruby ore `c:ores`, so Ore Pieces gives it a ruby piece; its gold-nugget demo from 0.2.8
  is gone (Ore Pieces shows the same).
- WIT `weld:api@0.1.6`: `item-builder.model`.

## 0.2.8 (2026-12-18): Phase 2 step 7d, changing other blocks' drops

- **`reg.change_drops(block, loot)`**, both forms: changes the drops of a block the mod doesn't own (vanilla's or
  another mod's). `Loot::current()` is its drops as they stand (vanilla's keep vanilla's tool rule). Changes
  apply in load order; two mods replacing a block's drops without `current()` stop the server, naming both.
- **`reg.blocks().with_tag(..).each(|reg, block| ..)`**, both forms: runs over every block (vanilla and every
  mod's) after all mods have registered, so mods loaded later get the rule too; it may register items and
  change drops. `OtherBlock` gives `key`, `name` and `tier`.
- **Changed vanilla blocks get Weld's adapter**: their declared drops decide, everything else is their own.
- **The wrong-tool gap closed**: a block with declared drops mined with the wrong tool gives no mined stat, no
  hunger and no experience, and its `player_destroy` doesn't run, as vanilla.
- WIT `weld:api@0.1.5`: `change-drops`, `blocks-each`, `other-block`, `call-each`.
- Tests that load packages run one at a time (old builds of `hello_wasm` share its id, so parallel tests could
  call into the wrong instance and switch the mod off).
- Test mods: gold ore drops a gold nugget with a stone pickaxe (example_gems); emerald ore also drops an
  emerald shard (hello_wasm, registered in its `each`).

## 0.2.7 (2026-12-18): Phase 2 step 7c, the loot generated event

- **`on_loot`**, both forms: every loot roll (block drops, chests, mobs, fishing, brushing...) and every mod's
  declared drops, by table id (`minecraft:chests/simple_dungeon`, `<mod>:blocks/<name>`). Handlers add, remove and
  recount items; untouched stacks keep their components. Chance comes from the roll's random source (a seed of
  it for packages). A handler over 1 ms gets a warning.
- **Injections:** `fn_args_mut = true` lends the function's arguments `&mut`.
- WIT `weld:api@0.1.4`: `loot-event`, `on-loot` and `call-loot`.

## 0.2.6 (2026-12-18): Phase 2 step 7b, batched random ticks and game events

- **Game events**, both forms: `on_block_break` (before; `Verdict::Cancel` stops it, later mods aren't asked, and
  the player's client gets the block back, with a sign's text), `on_block_broken`, `on_block_placed`,
  `on_player_joined` (once the player is fully in the world: `give` items that stay) and `on_player_left`. After
  events can change the world; handlers run in load order, each seeing the earlier ones' changes.
- **Batched random ticks:** a package's random ticks are gathered and run once a world tick, one call per mod,
  just before the tick's changes go to players. About 1.2 µs a random tick instead of 2.4 (100 a tick).
  Packages built for 0.1.2 still run, one call per tick.
- **WIT `weld:api@0.1.3`:** `call-random-ticks`, the event resources, `on-block-break` and the others, and their
  exports.
- **Design:** step 10, Performance, the last of Phase 2, with a backlog of ideas gathered as they come up.

## 0.2.5 (2026-12-12): Phase 2 step 7a, world writes and reacting hooks

- **Hooks change the world:** `ctx.world()` on `on_used` and the new hooks gives `set_block`, `schedule_tick` and
  `drop_items` (and `block_at`); `State::of(block)` and `state.with(property, value)` make states. Changes are
  queued while the hook runs and applied when it returns (after the base for `on_used` with `Pass`); a hook that
  fails applies none, and queueing more than 4,096 in one call is a failure.
- **Four reacting hooks**, run after the block's base behaviour with its state as the base left it: `on_placed`,
  `on_neighbor_changed`, `on_scheduled_tick`, `on_random_tick` (which makes the block randomly ticking).
- **Chains are bounded the vanilla way:** changes applied inside a `set_block` carry its remaining update limit on,
  and nest at most 64 deep through mods; past that the rest of the chain is dropped with one warning. No mod fails.
- **WIT `weld:api@0.1.2`** with all of the above for WebAssembly mods; packages built for 0.1.0 and 0.1.1 still load.
- **Measured:** a WebAssembly reacting hook costs about 2.2 µs a call (a native one 0.17 µs), so a mod block that
  fills the world and randomly ticks is expensive; numbers in `docs/design/events.md` part B. A package's hook
  exports are looked up once, not on every call.
- **Weld's injections:** `fn_args` and `call_args` on `before`/`after` hand the hook the function's or the call's
  arguments (plain names and literals lent in place); `head` and `tail` work on methods taking `self: &Arc<Self>`.
- **Design:** step 7's design (`docs/design/events.md`, four review rounds and an injection spike), removing a mod
  as a startup question (cross-cutting §3), and step 9, the full API.

## 0.2.4 (2026-12-12): the weld-dev build profile

- **`weld-dev`:** Weld adds a `[profile.weld-dev]` to the work copy's workspace `Cargo.toml` (release without LTO,
  256 code units, incremental, `opt-level = 1`). `weld <server> cargo build --profile weld-dev` rebuilds SteelMC
  after a woven mod change in about 40 s instead of 12 min (first build 7.5 min); the server lands in
  `target/weld-dev/` and plays fine for testing. Release builds stay for finished mods.

## 0.2.3 (2026-12-12): Phase 2 step 6e, the ruby mod in both forms

- **`mode = "api"` for woven mods:** a mod written against `weld_mod` only is marked so in its `mod.toml`; the same
  folder is woven or built as a package (`weld mod build`). Weld refuses the mode for a mod with `init`,
  injections, inserts or crates.
- **`example_gems` (the ruby mod) on `weld_mod`**, one source for both forms.
- **Parity tests in `weld steel test`:** api-mode mods are built as packages too; a test checks the package
  registers the same content list and migrations as the woven form, and the mod's Flint tests run a second time
  with the package loaded instead (`WELD_PACKAGE_INSTEAD`, a test setting). Checked in game with the package form.
- **Roadmap:** a weld-dev build setting, mod bridges (low priority) and worldgen datapacks (later.md).

## 0.2.2 (2026-12-12): Phase 2 step 6d, WebAssembly mods at parity

- **WIT `weld:api@0.1.1`:** `mined-with`, `vanilla-behavior` and `drops(Loot)` for WebAssembly mods; packages built
  for 0.1.0 still load.
- **Instances stay alive** after `register`, for the hooks.
- **Hooks in WebAssembly mods:** `on_used` and `on_drops`, with the same names as woven mods, through the same lock,
  marker and time limits; a mod's output goes to the log line by line.
- **Bundle format 2:** each block's breaking and sliding settings reach Weld Client (no more ghost blocks when a
  block's hardness or tool rule differs from its `copy_of`). Needs Weld Client 0.1.1.
- **Names by translation key:** modded items are named `item.<mod>.<name>` / `block.<mod>.<name>`, as in vanilla,
  with `.name()` as the fallback text, so chat and hovers show the same name.
- **Time limits stop a WebAssembly mod mid-call:** each call's deadline is what's left of the mod's
  `tick_limit_ms` in this tick, on a clock that follows real time; any failure drops the mod's instance.
- **`ModState` in WebAssembly mods:** the same file as woven mods' (`weld_mod::state`, in the prelude).
- **`"stop"` tells players why** in their disconnect screen; `"disable"` tells ops in chat and again when they join.
- **New settings reach old config files:** at startup Weld adds the settings a mod's `config/weld/<id>.toml` lacks,
  with their comments, keeping the admin's values.
- Test package `failing_wasm` (a hook that never returns, one that panics). Tested in game with Weld Client 0.1.1:
  hooks, `ModState`, ghost-block fix, bundle cleanup, both failure modes.

## 0.2.1 (2026-12-12): Phase 2 step 6c, behaviours for woven mods

Everything in Phase 2 up to here: `weld steel check`, `[[insert]]` and the `weld_api` mod, registration and save
safety, Weld Client and "require the companion", WebAssembly mods loading from `mods/` (6a, 6b), and now 6c:

- **Declared drops:** `.drops(Loot)` with presets (`Loot::ore`, `itself`, `silk_touch_only`, `nothing`, `like`),
  conditions (`correct_tool`, `silk_touch`, `enchantment`, `tool_tier`, ...), counts, Fortune and explosions,
  checked against vanilla's own tables over 300 seeds.
- **Mining tiers:** `.mined_with(Tool, Tier)`: the wrong tool mines slowly and drops nothing and no experience, as
  vanilla.
- **`.vanilla_behavior()`:** a copy gets the copied block's own behaviour, generated from SteelMC's build script;
  a warning names the blocks that act only partly as vanilla (and why). Blocks with block entities are refused.
- **Hooks:** `.on_used(..)` and `.on_drops(..)` as closures. One call into a mod at a time, never a mod from inside
  a hook, and time limits (a warning over 20 ms a tick; a failure over 1 s in a tick or 100 ticks in a row over
  budget). `ModState<T>` for a mod's own state.
- **Failures:** `on_mod_failure = "stop"` (the default: everyone is told, the world is saved, the server stops) or
  `"disable"` (that mod is switched off; ops are told, also when they join). Woven mods keep SteelMC's
  `panic = "abort"`.
- **Weld:** `[[delegate]]` (an impl generated from a trait, passing every method on), `[[insert]] build = true`
  (a module next to a crate's build script).
