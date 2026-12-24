# Step 9l: the check against the list, and its gaps

**Draft 2** (2026-12-24; one round of two reviews folded in, see the end), written during the holiday; the choices marked *(Claude's)* are easy to change later and wait
for Sjims's look. The finish line of step 9 (`api.md` §1): the server side of the top 100 Fabric mods that need the server could be written against `weld_api`.
The list was fetched again on 2026-12-24; it's the one of 12-20 with a few places changed at the end.

Facts about SteelMC are from `steel-work` (upstream `b28464f2a`, woven): `reg/` is `steel-registry/src`, other files are in `steel-core/src`. What
the mods do is from knowing them, not from reading their source. Weld's own files are in `mods/steel/weld_api/src`, Weld Client's in `weld-client`.

## 1. The list

**Yes**: everything it does on the server has a call today. **Mostly**: its main thing works, the gap named is missing. **No**: the gap is its main thing.
**Out**: engine changes, Java libraries and mods that only change the client (`api.md` §1).

| Mods | Today | Missing (gap) |
|---|---|---|
| VeinMiner, VeinMiner Enchantment, FallingTree, Leaves Be Gone, RightClickHarvest, NetherPortalFix | Yes | |
| AttributeFix, Curios, Trinkets, Accessories, Cardinal Components | Yes | |
| Dungeons and Taverns, Towns and Towers, Trek, Repurposed Structures, YUNG's (8 of 10), Lithostitched | Mostly | structures that are code (monuments, the End island) stay as they are |
| Nature's Compass, Explorer's Compass | No | **W** find a biome or structure from code |
| Let Me Despawn | No | **W** let a mob forget that it stays |
| Carry On | No | **W** pick up a block or a creature with all it has |
| Open Parties and Claims | Mostly | **V** placing, explosions, pistons, fluids across a border |
| Lootr, Visual Workbench, Easy Anvils, Easy Magic, Polymorph | Mostly | **V** a mod's screen in place of a vanilla block's; **W** loot rolled for one player |
| Waystones | Mostly | **B** a two-high block |
| Handcrafted, Another Furniture, Amendments, Supplementaries, MmmMmmMmmMmm, Comforts | No | **F**, **B**, **S** sitting, sleeping |
| Chipped | No | **F**; its thousands of blocks need more states than the 29,800 left in 65,536 |
| Traveler's Backpack, Sophisticated Core, Tom's Storage | Mostly | **B**; an item that holds an inventory (**I**) |
| Farmer's Delight, Vinery | Mostly | **B** crops, **R** recipe kinds |
| Biomes O' Plenty, Deeper and Darker, BetterEnd, BetterNether, TerraBlender | Mostly | **F** wood sets, trees that grow; **A** armour and tools; signs and boats |
| Terralith, Tectonic | No | the shape of land: compiled into SteelMC (blocked) |
| Artifacts, Elytra Slot | Mostly | **P** gliding from a slot |
| Better Combat, playerAnimator, EnhancedVisuals, Watut, Ping Wheel | Mostly | **W** what a player looks at; player animations are Weld Client's (later) |
| Cobblemon, Mega Showdown | Mostly | **T** thrown things, **S** riding |
| Immersive Aircraft | No | **S** vehicles |
| Exposure; Steam 'n' Rails; Dynamic Trees | No | pictures from the client; moving blocks; growing by code (later) |
| Smarter Farmers | No | villagers (blocked) |
| Yeetus Experimentus, e4mc, C2ME, ServerCore, Very Many Players, 24 libraries | Out | |

**Blocked** (listed, not worked around): the shape of land; villagers and trading; most vanilla mobs; screens SteelMC lacks (brewing, stonecutter, smithing, loom); animals
made with new land (on worker threads, where no mod's code runs); lightning; fire that spreads; Create's moving contraptions.
**Later**: signs and boats of a wood, an item that holds an inventory, player animations, the camera, worn things on the body, climates.

## 2. F: vanilla's kinds of blocks

**Until now**: on the server `copy_of("minecraft:stone_stairs").vanilla_behavior()` acts as any vanilla block does. But Weld Client knew four classes and refused the rest, so
no mod had stairs, a door or a flower.

**The client** (`BlockCopies`) makes a block of the copied block's own class: the constructor whose every parameter has exactly one field of that type in the copied block, the most parameters
first. `BlockCopiesTest` makes every vanilla block again and compares class, fields, states, shapes, light and sound: **1,022 come out the same**. What can't be made is refused at the server's start (`block_kinds.rs`):
- those with a block entity (chests, signs, banners);
- those tied to one other block: amethyst buds, stems, candle cakes; and pots and infested blocks, whose constructor puts them in a table in place of vanilla's.
- A door's constructor sets its own sound: the mod's is put back afterwards. Grass, ferns and most leaves are coloured by a table by block: the copy gets the copied one's colours. Render layers come from the picture in 26.3.
- Blocks that show items (9f-6) stay plain blocks, ores and lamps.
- Format 19 when a mod copies a class older Weld Clients don't know.

**The item**: doors and tall flowers get the item that places two halves, on both sides. A torch's copy stands, it can't hang: the item that ties two blocks is later.

**Tags**: `vanilla_behavior()` puts the block and its item in the copied one's tags **that say its kind** (`KIND_TAGS`: `fences`, `walls`, `doors`, `mob_interactable_doors`, `leaves`, `logs`, `climbable`, `stairs`, ...). Never those that say what it's
made of (`oak_logs`, `diamond_ores`, `c:..`), or ruby logs would make oak planks. *(Claude's)*

**Sets** *(9l-4)*:
```rust
let bricks = reg.block_set("ruby_bricks").copy_of("minecraft:stone_bricks").mined_with(Tool::Pickaxe, Tier::Stone).stairs().slab().wall().register();
let wood = reg.wood("ruby").planks_like("minecraft:cherry_planks").register();      // log, wood, both stripped, planks, leaves, sapling, stairs, slab, fence, gate, door, trapdoor, button, plate
reg.item_tag("example_gems:pretty", bricks.item(Piece::Stairs));  reg.migrate_rename("old_bricks", &bricks);
```
Each piece is a block with its item: settings of the set, vanilla's behaviour of its kind (stone's or wood's), drops as vanilla's kind drops (`Loot::like`), its kind's tags, crafting recipes, and models from the set's texture (`.side_texture(..)` where top and side differ).
Names as in vanilla: `bricks` and `tiles` lose the `s`, `_planks` goes (`ruby_stairs`). The mod's own file wins over each; `.no_recipes()`. A line at start lists what was made.
A wood's log is stripped by an axe (`.strips_to(..)`, also on any block: vanilla's axe names blocks, `block_transformer.rs`), its sapling grows a tree by Weld, as SteelMC's saplings don't: `.tree("example_gems:ruby_tree")`, a feature file.

**Built in 9l-4** *(Claude's)*: both builders send one list of pieces (`set_model.rs`), and the server makes ordinary blocks of it (`block_set.rs`); the made files go in the bundle, where a mod's own of the same path wins.
- A piece copies vanilla's of the same family (`stone_brick_stairs`), but never rusting copper, which would become vanilla's. Without one it copies stone's or oak's, with the set's hardness and sounds. `_block` goes from a name too (`ruby_block`, `ruby_stairs`).
- A wood is mined by an axe (leaves by a hoe) with no tool needed, as vanilla's. Its logs are in `<mod>:<wood>_logs`, from which planks are crafted. Its leaves aren't tinted.
- Without `.tree(..)` Weld makes `<wood>_tree`, shaped as an oak; `reg.generate(..)` can have it grow in the world through a placed feature.
- A set with a wall and a trapdoor has the trapdoor from the stonecutter alone: both have the same shape in the crafting grid.
- `.strips_to` and `.grows_tree` work on any block. A tree grows by SteelMC's own code for its mangrove, which tries it out first: where there's no room nothing changes. Four saplings together don't make a big tree yet, and no wood burns down: SteelMC's fire doesn't spread, vanilla's wood included.

## 3. B: states and shapes of a mod's own

```rust
reg.block("chair").copy_of("minecraft:oak_planks")
    .faces_player()                               // `facing`: the block's front to who places it, as a furnace
    .state("cushion", &["none", "red", "blue"])   // words, the first is the usual one
    .state_number("wear", 0..=3)
    .state_bool("folded")                         // usually false
    .waterlogged()
    .shape(&[[2, 0, 2, 14, 8, 14], [2, 8, 12, 14, 16, 14]])          // boxes in sixteenths, facing north; turned by itself
    .shape_when("folded", "true", &[[2, 0, 6, 14, 16, 10]])          // instead; the last that fits wins, as `light_when`
    .shape_also_when("cushion", "red", &[[3, 8, 3, 13, 9, 12]])      // as well
    .register();
ctx.world().set_block(pos, ctx.state().with("cushion", "red").unwrap());
```
- `.faces_all()` (six directions, as a dispenser), `.axis()` (as a log), `.no_collision()` (you walk through it and can still click it), `.two_high()` (`half`: `lower`, `upper`; placed, broken and dropped as one).
- **Connecting**: `.connects_to_itself()` or `.connects_to("#example_gems:tables")` gives `north`, `east`, `south`, `west`, kept right by both sides as a fence does; `.in_a_row()` gives `part`: `single`, `left`, `middle`, `right` along its facing (sofas, curtains).
- **Where it stands**: `.stands_on("#minecraft:dirt")` or `.stands_on_any()` (a solid top), `.hangs_on_walls()`: not placed elsewhere, and it breaks with its drops when that goes.
- `.placed_as(|ctx| Option<State>)` for a rule of its own (the face, where on it, who; `None`: not here). Otherwise the usual state with facing, axis, half and water set.
- `ctx.pos()` in every hook of a two-high block is the lower half, where its data and items are; `ctx.clicked_upper()` in `on_used`. A half gone takes the other with it.
- A block with states of its own starts from a plain block and has no `vanilla_behavior()`. Names vanilla uses (`shape`, `facing`, `open`..) come only from their own calls, or are vanilla's kind (`lit`, `open`, `powered` as `state_bool`, `level`, `age` as
  `state_number`): SteelMC looks properties up by name, and takes anything with `shape` for stairs.
- `blockstates/<name>.json` names the model per state. Without one Weld makes it: the one model turned by `facing` or `axis`, `<name>_lower` and `<name>_upper`, `<name>_side` per connection.
- States: over 256 a block is a warning, over 1,024 refused; ~29,800 are left for all mods (16-bit ids). `/weld` and the start log say how many each mod uses.

**Server**. `properties` is a leaked list, sorted by name (vanilla sorts, SteelMC takes the list as given): vanilla's own statics where the name is vanilla's, `WordProperty` for others. Value orders are vanilla's (`north, south, west, east`; `true, false`), so the usual state has an offset: `default_state_offset`.
Shapes are `fn(u16)` (`reg/blocks/mod.rs:29`), which can't hold a table: a `[[field]]` on `Block` (`default = "None"`, the type in `steel-registry`), read first in the six getters, their only readers. **Worked out per state from the shape**, as nothing else does it:
light let through, not suffocating, not conducting, support, and `fluid_state` for `waterlogged` (else it holds no water). A whole cube stays as its copy.
**Client**: `states` and `shapes` on a block; `WeldBlock extends Block` with a `WordProperty extends Property<String>`, `SimpleWaterloggedBlock` where asked. Places ahead of the server for all but `placed_as`. A block that shows items is a `WeldBlock` too.
**Saves**: today a property or word that's gone or new makes a chunk unloadable (`chunk.rs:705`, `load.rs:90`). For states a mod's block has by `.state*`, connecting and facing, what's unknown or missing loads as the usual value, one line in the log per block; `reg.migrate_state(block, "cushion", "red", "crimson")` for a renamed word. `content.rs`'s start check then names them as a note, not a problem.

**Built in 9l-2** *(Claude's choices where the above left them open)*: hooks run for the lower half only, also for neighbours and entities on it; the upper half drops, ticks and keeps nothing. Only `.placed_as` waits for the server's answer in the client; the rest is placed ahead as a vanilla block.
`own_states/client.json` holds every state of the test blocks in the server's order with its light; the client's `OwnBlockTest` makes the same blocks and must number them the same (bug L1). Connecting counts four states a side, so `.connects_to*` with two or three `.state`s soon reaches the
limit: 1,024 is refused by name, with the number.

## 4. S: sitting, riding

- `ctx.player().sit(pos, 0.5)`: on a seat nobody sees (`block_display`, which any client knows), one per block; sneaking gets off, and Weld puts the player beside it (SteelMC doesn't, `dismount_helper.rs:26`). It goes when they leave, die, or the block goes; one found without a rider goes at once. `on_used` of a
  chair is one line. `ctx.player().sleep(pos)` for a sleeping bag, by the rules of a bed.

**Built in 9l-3** *(Claude's)*: `sit`, `sleep`, `stand_up`, `set_respawn`, and `sitting_on`, `is_sleeping` to ask (`seats.rs`). The seat's block is in its tag, so a seat is known again after a restart. A player who leaves sitting comes back sitting: SteelMC keeps what they ride with
them, as vanilla does a minecart. Who sits on a block with `.faces_player()` is turned to its front once. `sleep` needs a mod's block, never sets the spawn point, and lies on top of the block's shape; the bed's reach and "obstructed" aren't asked. Weld Client turns a sleeper's head to the block's front.

- A mob: `.rideable()`, `.steered(speed)`, `.seats(2)`, `.flies()`: SteelMC takes the rider's moves (`player/movement/mod.rs:490`, the pig is the example); `ModMob` and `WeldMob` need the same speeds. Vehicles without a mind afterwards.

## 5. W: asking the world, and changing more of it

On `world()`: `time()`, `is_day()`, `is_raining()`, `is_thundering()`, `light(pos)`, `sees_sky(pos)`, `biome(pos) -> Option<String>`, `ground(x, z) -> Option<i32>`, `is_loaded(pos)`, `dimension()`; `State::in_tag("minecraft:logs")` (a `#` in front is fine, also on `Held`).
- `entities_near(pos, radius)`: at most 128 blocks; `.of("minecraft:zombie")`, `.of("#..")`, `.players()`, then `.list()`, nearest first, at most 256, chosen on the server.
- `explode(pos, power)` with `.fire()`, `.spares_blocks()`, `.by(entity)`: power up to 32; `grow(pos)` as bone meal; `set_time(..)`, `set_raining(..)`.
- **Searches** take seconds, so the answer is an event declared once: `let found = reg.on_found(|ev| ..)`, then `world.find_biome(found, "#minecraft:is_ocean", from, radius, player_id) -> bool` and `find_structure(..)`: `ev.what()`, `ev.pos()`, `ev.player()`. Biomes on a worker thread; structures by a search of Weld's own, ticked,
  as SteelMC's is tied to a command and loads chunks. One at a time per player, eight per mod waiting; gone when the player leaves.
- **Loot for one player**: `world.loot_table(pos) -> Option<String>` of an unopened chest, without rolling it; `world.roll_loot(table, pos, player) -> Vec<Item>`.
- **Picking up**: `let carried = reg.carried("held")`; `world.pick_up_block(pos, &carried, player)`, `entity.pick_up(&carried, player)`, `world.put_down(&carried, player, pos)`, `carried.what(player)`. The whole block entity or creature moves in one step when the hook's changes are applied, only if it's still there and nothing is carried;
  so nothing doubles. Saved with the player; put down where they die.

On an entity: `exact_pos()`, `velocity()`, `push(x, y, z)`, `yaw()`, `pitch()`, `looks_at(range)` (a block with its face, or an entity), `is_sneaking()`, `is_sprinting()`, `is_on_ground()`, `set_on_fire(ticks)`, `custom_name()`, `set_custom_name(..)`, `remove()`, `stays()`, `set_stays(bool)` (whether it goes when nobody's near).
On a player: `game_mode()`, `set_game_mode(..)`, `food()`, `feed(food, saturation)`, `xp_level()`, `give_xp(n)`, `count_items("..")`, `take_items("..", n)` (a name or `#tag`). Fractions come as `Vec3`.

**Built in 9l-5** *(Claude's)*: `asking.rs`, `searches.rs`, `carried.rs`; what changes the world is queued, as all of a hook's changes.
- An explosion ends in `.explode()`. One by a creature breaks nothing where `mobGriefing` is off. `set_time` only goes forward, to the next such time, so `day()` never goes back; a thunderstorm isn't day, as for vanilla. Players in spectator mode aren't listed.
- Searches go as far as `/locate` does, without a radius of the mod's, and take the player's view rather than an id. `ev.found_at()` and `ev.found()`, as `ev.pos()` is the player's place, as in every event of a player.
- **`give_loot` instead of `roll_loot`**: no mod's hook runs inside another's, so loot rolled in a hook would miss what other mods add in `on_loot`. It's rolled after the hook, and goes to the player. A chest screen with loot for each player can come with 9l-10 if a mod needs it.
- Reading a chest's loot table waits at most 20 ms for its lock, on a thread of its own; then it's `None`.
- Carried: a block with its block entity, stored components and what mods keep for it (`block_data`); a creature with its id. It's in the player's saved data as NBT, at most 1 MB. Not: what can't be broken, liquids, doors, beds, a piston that's out, players. A double chest's half becomes a single one. With `keepInventory` it stays with who dies.
- A server that crashes between saving the player and the land can have a thing twice or not at all, as with items in vanilla.
- Weld Client doesn't show what someone carries; a mod can with its client part.

## 6. V: more events

| Call | When | Returns |
|---|---|---|
| `on_block_place` | before a player's block is placed; `positions()`: both halves | `Verdict` |
| `on_block_use` with `ev.open_menu(menu, title)` | today's event: a mod's screen in place of a vanilla block's | `UseVerdict::Handled` |
| `on_explosion` | the blocks are chosen, nothing happened yet; `blocks()`, `spare(list)`, `entities()`, `spare_entity(id)` | `Verdict` |
| `on_entity_spawn` | before one comes from an egg, a spawner, a command, breeding or Weld's spawning; `reason()` | `Verdict` |
| `on_entity_despawn` | before a mob goes because nobody's near | `Verdict` |
| `on_pickup` | before a player, or a mob, picks up an item, an arrow or experience | `Verdict` |
| `on_item_dropped`, `on_crafted` | after | |
| `on_projectile_hit` | before something thrown hits; cancelled, it flies on | `Verdict` |
| `on_sleep`, `on_woke` | before a player lies down, after | `Verdict` |
| `on_piston` | before one moves; `blocks()`, `direction()`. A refused pull leaves the block, the arm comes back | `Verdict` |
| `on_fluid_flow` | before water or lava enters a block; `from()`, `pos()` | `Verdict` |

As all before-events: the first `Cancel` ends the round, later mods aren't asked; the world can't be changed, telling players is allowed. What mods `spare` adds up. After a refused placement both blocks and the hand's slot are sent again.
`.across_chunks_only()` on `on_piston` and `on_fluid_flow` for claims: asked only when a chunk's border is crossed.
**Floods**: besides the 4,096 changes a call and 64 levels, a budget for a whole chain of events: 16 explosions, 256 spawns, 4,096 drops, said once in the log. `ev.by_mod()` as for breaks.

**Built in 9l-6** (`happenings.rs`; one resource, one export for a package). Different from the table, all *(Claude's)*:

- A handler *may* change the world; it's done when the tick ends (`happenings::settle`), so nothing changes in the middle of an explosion or a piston's push.
  What's told after (`on_item_dropped`, `on_crafted`, `on_woke`) is told then too: no inventory is locked any more.
- The flood budget is for a tick, not a chain: a chain goes over ticks now. 16 explosions, 256 creatures, 4,096 drops asked for by these handlers.
- `on_entity_spawn` is about mobs only (items, arrows and orbs come by the thousand), not those that come with a chunk or are put down again.
- A refused `on_projectile_hit` at an entity puts the projectile behind it. At a block it can't fly on: it's gone; an arrow sticks, and the block (a target, a
  bell, a pot) doesn't notice.
- A refused item can be asked about again after half a second, or somebody standing on it would ask 20 times a second.
- `on_crafted` tells of the crafting grid and furnaces, where SteelMC counts what was made; not of the stonecutter, smithing table or anvil.
- Mobs that go because the world is peaceful aren't asked about.

## 7. R: kinds of recipes

```rust
let polishing = reg.recipe_kind("polishing").inputs(1..=2).results(1..=2).number("time", 100).register();
if let Some(r) = ctx.recipe(polishing, &["input", "sand"]) { ctx.craft(&r, "output"); }
```
`data/<mod>/recipe/polished_ruby.json`: `{ "type": "example_gems:polishing", "ingredients": ["example_gems:ruby", "#minecraft:sand"], "results": [{ "id": "example_gems:polished_ruby", "chance": 0.5 }], "time": 60 }`. Other mods add theirs to the same kind.
- As shapeless, one of each; `.in_order()` where slots differ; `"tool"`: an item that's needed and not used up (`.with_tool(&held)`), `"container"` (a bowl), `"experience"`.
- `ctx.craft(&r, "output") -> bool`: takes one of each, leaves buckets, rolls chances, all or nothing. A slot `.accepts_recipe(polishing)` takes only what some recipe uses, by hand, shift-click and hopper.
- Kept by Weld, not in SteelMC's registry. A kind nobody has is a mistake at start, naming the file, unless its `load_conditions` say so.

**Built in 9l-7** (`recipe_kinds.rs`, `recipe_model.rs`, `crops.rs`). Different from above, all *(Claude's)*:

- An ingredient may have an amount: `{ "id": "minecraft:iron_nugget", "count": 9 }`. Of several recipes that fit, the one that takes the most wins; one with a
  tool comes before one without.
- A recipe's own numbers are the kind's (`.number("time", 100)`): `recipe.number("time")`; a file with another field is a mistake that names the file.
- `ctx.recipe_with_tool(kind, &["input"], &ctx.held())` finds those that need a tool too. The mod wears the tool down itself.
- Every kind makes an item tag, `<mod>:recipe_kinds/<name>`, of what its recipes take; `.accepts_recipe` is that tag, so Weld Client needs nothing new.
- Results are rolled when it's made; there must be room for all of them, or whether it's made would tell the roll.
- **Crops** (`.crop(last)`, `.grows("age")`, `.places(block)`): the design had none, and farming mods are among the hundred. Growth is wheat's: by farmland,
  water and what's planted around it, at light 9 or more.

## 8. A: tools, armour, food

```rust
reg.item("ruby_pickaxe").tool(Tool::Pickaxe, Tier::Diamond).tool_speed(9.0).attack(5.0, 1.2).durability(1800).repaired_with("example_gems:ruby")
reg.item("ruby_sword").sword(Tier::Diamond)
reg.item("ruby_helmet").armor(Armor::Helmet, 3.0).toughness(2.0).worn_texture("ruby").durability(400)
reg.item("ruby_pie").food(6, 0.8).always_edible().eaten_in(40).effect("minecraft:regeneration", 200, 1, 0.5).leaves("minecraft:bowl").on_eaten(|ctx| ..)
```
All components in 26.3, and SteelMC reads them (`equippable`, `attribute_modifiers`, `use_remainder`, `repairable`, `block_transformer`): stripping, tilling and paths go by the item's component, so a copied axe works. Weld may send ten components today (`settings.rs`, `Settings.java`): both lists grow, format 20.
`worn_texture("ruby")`: `assets/<mod>/equipment/ruby.json`, made by Weld when only the pictures are there. `reg.armor_set("ruby", ..)`, `reg.tool_set("ruby", ..)` once single ones work.

**Built in 9l-8** (`gear.rs`, `gear_model.rs`). Different from above, all *(Claude's)*:

- One word, `.gear(Gear::Pickaxe, Tier::Diamond)`, for tools, swords and armour, in place of `.tool`, `.sword` and `.armor`: it says which of vanilla's items it
  starts from, so everything else (sounds, enchanting, what it can't mine) is right by itself. Armour of `Tier::Wood` is leather's, of `Tier::Stone` chainmail's.
- `.made_of(material)`: recipe and repair in one; `gear_set` makes several at once, with `worn_texture` by the set's name, in place of `armor_set` and `tool_set`.
- `.attack(8.0, 1.6)` is what the tooltip says, not what's added to a player's own.
- `.also_tool(Tool::Shovel)` wasn't in the design: many mods have a tool that does the work of two.
- `reg.on_eaten(..)` is for all items (vanilla's too), an event of 9l-6; there's no `.on_eaten` on an item.
- Not made: how a trimmed piece looks as an item (the mod writes its item file for that), spears, animal armour.

## 9. P, T: gliding, things thrown

- `.glides()` on a worn slot: SteelMC and the game both ask `equippable` per vanilla slot (`living_entity.rs:2376`): a hook on both sides.
- `reg.projectile("ruby_dart").looks_like_item().speed(1.5).gravity(0.03).on_hit(|ctx| ..)`; `player.throw(dart)`, `reg.item(..).throws(dart)`: SteelMC's base (`entity/projectile/`), a new entity type in Weld Client drawn as an item.

**Built in 9l-9** (`thrown.rs`, `throw_model.rs`, `ride.rs`, `worn_code.rs`). Different from above, all *(Claude's)*:

- `.throws(|t| t.speed(2.2).damage(4.0).on_hit(|ev| ..))` on the item itself, in place of `reg.projectile(..)`: what flies is vanilla's snowball with the mod's
  item in it. Every game draws it as that item, it's saved with it, and without its mod it's a snowball. So there's no new kind of entity.
- `entity.throw(item)` and `entity.throw_at(item, &target)`: a mob's shot, aimed higher the farther the target is.
- `.glides()` on a worn slot is told to the player's game by one byte when it changes (`weld:worn`): their game starts the glide. The wings aren't drawn on the
  body yet.
- **Riding wasn't in this design, and many of the top mods have it**: `.rideable(speed)`, `.seat(up, forward)`, `.flies_ridden()` on a mob; `entity.ride(&other)`,
  `.riding()`, `.riders()`; `.stand_up()` gets off too. The rider's own game moves the mob, as a horse, so it's smooth however far the server is.
- Not made: a saddle's slot (a mod's `on_use` can ask for one), jumping with a ridden mob, boats and carts of a mod's own.

## 10. For packages
Everything above in both forms. What decides or reacts is a handler by number, as today (`on_found`, `placed_as`, new events); lists cross once (`blocks`, `spare`, `entities_near().list()`); `Vec3` is a record of three `f64`. `weld:api@0.1.19`, unreleased, so nothing breaks.

## 11. What a save holds
| | Kept | Mod updated | Mod gone |
|---|---|---|---|
| Set pieces, blocks with states | as other blocks | unknown words load as the usual | as other blocks (removal, `migrate_rename`) |
| Seats | never | | |
| What's carried | in the player's Weld file, whole | by the store's name | the removal tool puts a vanilla block or creature down; a mod's goes |
| Recipe kinds | nothing | | a mod that has recipes for it stops the start, unless `load_conditions` |

## 12. Budgets

| What | Budget | Measured (9l-10, `happening_timing`, `recipe_timing`) |
|---|---|---|
| A shape read of a vanilla block | one test of a pointer | not measured |
| An event nobody listens to | 5 ns | 5 ns |
| `on_fluid_flow`, `on_piston`, `on_pickup` with one woven listener | 200 ns; a package 3 µs | **275 ns; a package 5.2 µs**, over chunk borders only unless it asks for all |
| `entities_near` with 100 around | 20 µs woven | **41 µs** |
| A recipe asked, of 200 | 5 µs | 1.3 µs (30 before the search started from the rarest item); 16 when all 200 share every item |

The two missed ones are left for step 10 (performance): neither runs often.

## 13. Bugs to expect

| # | Bug | Guard |
|---|---|---|
| L1 | The client's states in another order than the server's: every block after it is wrong | count and ids compared at join as today; a test with the same block and a written-down order on both sides, first thing in 9l-2 |
| L2 | A vanilla class whose fields fool the client | the test over all vanilla blocks |
| L3 | A door of a mod breaks to nothing, or drops twice | tests of each piece: place, break both halves, wrong tool, creative, explosion |
| L4 | A shape bigger than the block | refused beyond 24 sixteenths, as fences reach |
| L5 | A refused placement leaves a ghost block or a wrong count | sent again; looked at in the game |
| L6 | An event asked with a lock held | before `inventory.lock()`, after an explosion's list is made; `on_crafted` queued |
| L7 | A mod's event calls itself without end, or in a fan | the chain's budget |
| L8 | A search goes on while the server stops | dropped with the server |
| L9 | A creature or chest picked up twice is doubled | one step at apply, in one store |
| L10 | A property of a mod makes SteelMC take it for vanilla's block and panic | reserved names |
| L11 | A seat stays in a save | never saved; swept |

## 14. Steps

1. **9l-1 Vanilla's kinds of blocks** (F).
2. **9l-2 States and shapes**, connecting, where it stands, two high (B).
3. **9l-3 Sitting and sleeping** (S).
4. **9l-4 Sets and wood**, saplings, stripping.
5. **9l-5 Asking the world** (W).
6. **9l-6 More events** (V).
7. **9l-7 Recipe kinds** (R), and crops (`reg.item("tomato_seeds").places(tomatoes)`, `.grows(..)`).
8. **9l-8 Tools, armour, food** (A).
9. **9l-9 Riding, things thrown, gliding**, as far as time goes.
10. **9l-10 The list again**: each mod marked done or blocked.

Each: both forms, tests, an example in Example Gems, docs, commit.

### The list again (9l-10)

The table of §1, after 9l-1 to 9l-9. "Yes": all it does on the server has a call; the mods themselves aren't written, so a detail may still turn up.

| Mods | Now | Still missing |
|---|---|---|
| Nature's Compass, Explorer's Compass | Yes | |
| Let Me Despawn | Yes | |
| Carry On | Yes | the carried thing isn't drawn in the arms |
| Open Parties and Claims | Yes | the map's colours are the client's |
| Lootr | Yes | |
| Visual Workbench, Easy Anvils, Easy Magic, Polymorph | Mostly | a click on a vanilla block opens a mod's screen (`on_block_use`, `open_menu`), but it isn't kept in that block |
| Waystones | Yes | |
| Handcrafted, Another Furniture, Comforts | Yes | |
| Amendments, Supplementaries, MmmMmmMmmMmm | Mostly | cloth, ropes and a dummy that wobbles are drawn by the client |
| Chipped | Mostly | its kinds of blocks work; all of them at once don't fit in 65,536 states |
| Traveler's Backpack, Sophisticated Core, Tom's Storage | Mostly | an item that holds an inventory |
| Farmer's Delight, Vinery | Yes | |
| Biomes O' Plenty, Deeper and Darker, BetterEnd, BetterNether, TerraBlender | Mostly | signs and boats of a wood |
| Terralith, Tectonic | No | the shape of land (blocked) |
| Artifacts, Elytra Slot | Yes | the wings aren't drawn on the body |
| Better Combat, playerAnimator, EnhancedVisuals, Watut, Ping Wheel | Mostly | player animations |
| Cobblemon, Mega Showdown | Yes | its battle's camera |
| Immersive Aircraft | Mostly | a mob without goals that's flown is one; it turns and drifts as a creature, not as a plane |
| Exposure; Steam 'n' Rails; Dynamic Trees | No | pictures from the client; moving blocks; growing by code |
| Smarter Farmers | No | villagers (blocked) |

So what's left that isn't blocked, the most wanted first: **an item that holds an inventory**, **worn and carried things drawn on the body**, **a mod's screen kept in a
vanilla block**, **signs and boats**, **player animations**.

### Open questions *(answered by Claude for now)*

1. Does a copied block join the tags of what it copies? *Only those that say its kind.*
2. Do sets make recipes by themselves? *Yes; the mod's file wins, `.no_recipes()` for none.*
3. An item that holds an inventory (backpacks)? *After 9l; a design of its own, as 9f's.*
4. Vehicles without a mind? *After mobs that can be ridden.*
5. An unknown state loads as the usual one, rather than stopping the start? *Yes: a chair without its cushion beats a world that doesn't start.*

### Review rounds

**Round 1** (two fresh reviewers: facts, and the interface): 55 findings, nearly all folded in. The largest: a changed word would have made chunks unloadable; copied tags would have turned ruby logs into oak planks; `on_spawn` and `/locate`'s path weren't there; pistons refused late leave a head;
picking up as drafted could double a chest; saplings don't grow in SteelMC; nothing lets light through a chair; connecting blocks and where a block stands were missing.
