# 9g. Registries I: sounds, particles, effects, attributes, potions, enchantments, damage types, trims

**Reviewed, ready to build** (2026-12-22): draft 4, the self-review and three review rounds folded in; round 3 found
it ready once its points were added, which they are. What a mod adds besides blocks and items. Four things are made by
a call (their behaviour is code, or the game needs them at startup), the rest are data files in vanilla's own format.
Both forms, one source. Built after 9f. Its place in the outline: `api.md` §6.

Facts about SteelMC are from `steel-work` (upstream `b28464f2a`, woven): `registry/` is `steel-registry/src`, other
paths are in `steel-core/src`; Weld's own files are in `mods/steel/weld_api/src`.

### What exists today

- **Two kinds of registry.** *Sent to every client at login* (`server/registry_cache.rs`): enchantments, damage types,
  trim patterns and materials, jukebox songs, instruments, banner patterns, painting variants, and their tags. A
  modded one reaches any client by itself, with its texts and textures from the mod's assets. *Built into the client*:
  sounds, particles, effects, attributes, potions. The server sends only their number, so **Weld Client must register
  the same ones in the same order**, as it does menus.
- **All are open until the freeze** and take a `'static` entry (`register`), so a leaked one works, as for blocks.
  Vanilla code names vanilla entries by their Rust statics.
- **Sounds**: `World::play_sound_at` and friends (`world/level_effects.rs`) take a registered sound or a
  `SoundEventHolder::Direct` (a name, which needs no registry entry). A block's sounds are a `SoundType`; the client
  plays most of them itself, from its own copy of the block.
- **Particles** (`registry/particle_type.rs`): a type plus a payload; 17 payload types (dust colour, block, item, ..).
  `World::send_particles`, and to one player.
- **Effects**: data in `registry/mob_effect/mod.rs` (category, colour, particle, attribute changes, a sound),
  behaviour in `behavior/mob_effect.rs` (`MobEffectBehavior`: tick, start, added; set per effect after the freeze).
  Entities tick them with no lock held (`living_entity.rs:1740`). **Nothing is called when one ends**; a "removed"
  change is queued for the clients (`living_base/mod.rs:1329, 1342`). "Started" is called on every application, also
  one that changes nothing (a beacon's), "added" only when it's new. An effect's attribute changes are saved with the
  entity.
- **Attributes** (`registry/attribute.rs`): `AttributeMap::new_for_entity` (`entity/attribute.rs:299`) gives an entity
  only the attributes in its type's generated list; one it lacks can't be read or changed.
- **Potions** (`registry/potion.rs`): a name and effects. There is **no brewing** in SteelMC.
- **Enchantments** (`registry/enchantment/`): SteelMC's build turns vanilla's files into Rust (`EnchantmentEffects`,
  31 parts). There's no reader at runtime. Supported items must be a tag. Its network form comes from `effects_nbt:
  fn() -> NbtCompound` and always names the text `enchantment.<ns>.<name>` (`mod.rs:69`). Pieces SteelMC doesn't do:
  `tick`, `location_changed` and `hit_block` are only noted as present, some conditions and effects are `Unsupported`,
  and which effects run depends on where: `play_sound` works after a piercing attack but does nothing in
  `post_attack`, `damage_entity` the other way round (`enchantment_helper.rs:653-804`). The enchanting table and the
  anvil work, and go through the registry and its tags.
- **Damage types** (`registry/damage_type.rs`): five fields. Death texts are `death.attack.<message_id>`. Code makes
  damage with `hurt_server(world, source, amount)`.
- **Trims, songs, instruments, paintings, banner patterns**: each value has a reader for its own format
  (`FromNbtTag`). **SteelMC has no smithing table menu**, so players can't put a trim on armor yet, and no paintings
  or goat horns (their registries are there, nothing uses them).
- **Saved names SteelMC doesn't know**: an unknown effect or attribute is skipped; an unknown *enchantment* on an item
  makes the component unreadable (`enchantments.rs:158`), **and one unreadable component loses the whole item**
  (`patch_persistence.rs`); an unknown attribute, potion or trim on an item does the same. Weld's load path
  (`load.rs`) only looks at item names, and the content list and removal know only blocks and items.
- **Weld today**: `Held::enchantment` reads a level. `EntityView` (events) can only look. Recipe results take two
  components; `api.md` 9a leaves the rest to this step.

### Options

**What is a call, what is a file**

| | How | For | Against |
|---|---|---|---|
| R1 | All by call | one way to do it | enchantments and trims have a file format that every guide and generator makes |
| R2 | All as files, with a format of Weld's own for effects and sounds | no code | an effect's behaviour is code; a new format to learn |
| R3 | **As in the outline: a call for what vanilla has in code, a file where vanilla has a file** | what a Fabric developer expects; one place for each | two ways in one step |

**Chosen: R3.** Never both for the same thing.

**Sounds: registered or by name.** `Direct` would need nothing in Weld Client, but block sounds, an effect's sound and
items' sounds need a registered one. **Chosen: registered**; one kind of sound for the mod.

### Chosen design: the four calls

```rust
let hum = reg.sound("polish_hum").register();                     // assets/<mod>/sounds/polish_hum.ogg
let sparkle = reg.particle("ruby_sparkle").glows().rises().lasts(20).register();
let luck = reg.attribute("gem_luck").default(0.0).range(0.0, 10.0).on_players().register();
let sight = reg.effect("ruby_sight").beneficial().color(0xE0_11_5F)
    .changes(luck, Change::Add, 1.0)                              // per level
    .every(20, |ctx| {                                            // while it lasts
        ctx.world().particles(ctx.pos(), sparkle).count(5).spread(0.5).send();
    })
    .register();
```

**Files Weld makes, so a developer doesn't have to.** `sounds.json` for sounds whose `.ogg` has the same name (several
with `_1`, `_2`: one is picked at random); `particles/<name>.json` the same way from `textures/particle/<name>.png` or
`<name>_0.png`, `_1`, ..; the English text from `.name("Ruby Sight")`, or from the id, as for blocks. A file in the
mod's assets wins. A sound or particle without a file, or an effect without `textures/mob_effect/<name>.png`, is a
warning at the start that names the path, as for HUD sprites.

| Builder | Its words |
|---|---|
| `reg.sound(name)` | `.subtitle(text)`, `.range(blocks)` (a fixed range) |
| `reg.particle(name)` | `.size(0.2)`, `.lasts(ticks)`, `.rises()`, `.falls()`, `.glows()` (full light), `.fades()`, `.tint(rgb)`, `.collides()`, `.always_shown()` |
| `reg.change_attribute(name)` | a vanilla one's `.range(min, max)` (review 1: AttributeFix, which lifts armor's and health's limits) and `.on(entity type, value)`, what that type starts with (review 2: SteelMC never uses a vanilla attribute's own default). Two mods changing one range: the widest, noted in the log; two values for one type: a clash |
| `reg.attribute(name)` | `.default(v)`, `.range(min, max)`, `.on_players()`, `.on(entity type, value)`, `.on_all()`, `.name(text)` |
| `reg.effect(name)` | `.beneficial()`, `.harmful()`, `.neutral()`, `.color(rgb)`, `.particle(p)`, `.sound(s)`, `.changes(attribute, how, amount)`, `.every(ticks, hook)`, `.on_start(hook)`, `.on_end(hook)`, `.instant(hook)`, `.name(text)` |
| `reg.potion(name)` | `.effect(e, ticks, level)` (several), `.name(text)`; bottles, splash, lingering and arrows come by themselves, with their four texts. In the game it's called `<mod>.<name>`, since the client's text key has no room for a mod (review 2) |

- **Names**: wherever one of these is asked for, the handle or a name fits: `sight`, `"example_gems:ruby_sight"`,
  `"minecraft:speed"`. Names of other mods' things are looked up when everything has registered; a wrong one is a
  registration error with the nearest known name.
- **Levels count from 1**, as players see them. SteelMC's amplifier (from 0) stays inside.
- Particles draw their own picture without a payload. Vanilla's with one: `Particle::dust(rgb, size)`,
  `::block(state)`, `::item(name)`, `::colored(name, rgb)`.
- **`EffectContext`**: `world()`, `entity()`, `pos()`, `level()`, `ticks_left()`, `end()`.
- **Start, every, end come from one place (review 2).** Each living entity gets a list of the modded effects its mods
  were told about, with their levels (a `[[field]]`). A `head` hook on `LivingEntity::tick_mob_effects` (one function
  for players and mobs, called with no lock held) compares it with the effects it has: a new one gets `.on_start`, one
  that's gone `.on_end` with its last level, the rest `.every` when it's due. So the order is always right, an end
  comes once however it ended (time, milk, `/effect clear`, a mod), and a beacon renewing an effect doesn't start it
  again. A dead entity counts as having none: `.on_end` once, then nothing. Cleared and given again within one tick is
  neither an end nor a start.
  - Loaded from the save, or kept through the End's portal: the list is filled without a call (after
    `load_mob_effects`, `restore_player_mob_effects` and `respawn_restore.rs`'s own giving). Leaving the game or
    unloading isn't an end. Two cases around death (review 3): someone who rejoins while dead gets an empty list,
    checked at their first tick, and a respawn before the next tick first ends the old player's list.
  - A mob that turns into another (a drowning zombie) is a new entity: `.on_start` there, no `.on_end` for the old
    one.
  - `.instant` runs at once, through SteelMC's behaviour; an effect that is `.instant` has no other hooks.

- **Giving an attribute** (review 1): `new_for_entity` tells a `tail` hook only its result, so a `head` hook keeps the
  entity type for it (thread-local, as `drops` does), and `[[widen]]` opens the two private fields.
- Block sounds: `.sounds(BlockSounds { break_, step, place, hit, fall })` on the block builder, each a sound; the ones
  left out stay the copied block's. In the bundle too, since the client plays them. Woven mods' `.sound(SoundType)`
  stays; the bundle's five sounds come from what the block has in the end, whichever call set it (today it changes
  only the server's; review 2).
- Items: `.modifier(attribute, how, amount, slot)`, `.trim_material(name)`, `.plays(song)` (a music disc) and
  `.banner_patterns(tag)` on the item builder, sent as components as 8a's.

**Using them** (every context with a world or an entity, both forms):

| Call | What it does |
|---|---|
| `world.sound(pos, s)` then `.volume(v)`, `.pitch(p)`, `.kind(SoundKind::Blocks)`, `.play()` | for everyone near |
| `world.particles(pos, p)` then `.count(n)`, `.spread(d)`, `.speed(v)`, `.send()` | the same |
| `ctx.play_sound(s)` where there's a player | only that player hears it |
| `world.entity(id)`: an `Entity` | by the id events already give; none when it isn't loaded. `ctx.player()` is the player's |
| `entity.effect(e)`, `.attribute(a)`, `.health()` | the effect's level and ticks left; the value |
| `entity.give_effect(e, ticks, level)`, `.end_effect(e)`, `.heal(n)`, `.hurt(damage type, amount)`, `.hurt_by(id, ..)` | after the hook |
| `entity.change(a, name, how, amount)`, `.unchange(a, name)` | an attribute change of the mod's own, by name; kept over a restart unless `.until_reload()` |

Changes are queued with the world's (`writes.rs`) and done after the hook in their order: an effect or damage can call
other hooks, and no mod is called from inside one. World changes, damage and effects count together towards the chain
limit there is today (`MAX_NESTING`, 64). An event's `EntityView` becomes such an `Entity`.

**Keeping attribute changes (review 3).** SteelMC saves a mob's attributes but **not a player's** (`player_data.rs`
has none). So a player's lasting changes are kept in 9c's data per player, and put back in a `tail` hook on
`restore_player_mob_effects`, which runs before the health is set, or extra hearts would be cut off at each login.
They're saved under names with Weld's mark, `weld:<mod>/<name>`, and an effect's as `weld:<mod>/effect/<name>`, so a
load can tell a mod's change from a datapack's without keeping a list.

### Chosen design: the data files

Under `data/<mod>/` in vanilla's 26.3 format, on 9a's reader (load conditions, all mistakes listed, the file's path):

| Folder | Becomes | Notes |
|---|---|---|
| `enchantment/` | an enchantment | below |
| `damage_type/` | a damage type | a text for `death.attack.<message_id>` missing in the mod's language file is a warning |
| `trim_pattern/`, `trim_material/` | trims | with 9a's smithing recipes; no smithing table menu upstream, so for now through recipe results, loot and `/give` |
| `jukebox_song/`, `banner_pattern/` | the same; SteelMC has no loom menu yet, so patterns come on banners from recipes, loot and `/give` | not in the outline, in no later step, and SteelMC has their readers: a small addition (question 2). Paintings and goat horns wait until SteelMC has them (review 1) |

- Read **after every mod registered** (they name sounds, effects and attributes) and **before the tags** (which name
  them), so in `data_and_late_pass` ahead of `read_tags`. Order: mods as loaded, files by path, so numbers are the
  same on each start.
- JSON becomes NBT and goes through SteelMC's own reader where it has one. An unknown field is an error.
- **A file for a vanilla name** (`data/minecraft/enchantment/sharpness.json`) replaces it in its place (enchantments
  have no `replace`, and `register` would add a second one: Weld swaps the slot in `enchantments_by_id`, opened with
  `[[widen]]`), two mods doing so is a clash that names both, as for recipes. For damage types it's refused: SteelMC's
  code uses its own statics, so the server wouldn't notice. SteelMC compares entries by address (`macros.rs:45`), so
  code that compares with a static wouldn't know the replaced entry either; for enchantments and attributes there's no
  such place today (review 3), which a test on the source keeps so.

**Enchantments.** Weld gets its own reader of the effects (`data/enchantments.rs`), making SteelMC's
`EnchantmentEffects` from the file with the shapes of its build code.

- `supported_items`, `primary_items` and `exclusive_set` may be a tag, one name or a list; for the last two Weld makes
  a tag of its own (`<mod>:weld/<enchantment>/supported_items`) in 9a's tag graph.
- What clients get is **the file itself** as NBT, put in by a `tail` hook on `RegistryCache::build_registry_packets`,
  which replaces the entry's data (review 1: `to_nbt_tag` is on `&Enchantment`, which the weaver can't reach). So
  tooltips are right and the description can be any text. Its numbers become the kinds the client expects, by the
  rules of SteelMC's build code (`build/enchantments/nbt.rs`).
- **A piece SteelMC doesn't do is refused by name**, as in 9a: better than an enchantment that silently does nothing.
  That's `tick`, `location_changed` and `hit_block`, an `Unsupported` condition, effect or tag of effects, and **an
  effect in a place where SteelMC doesn't run it**. For attacks Weld asks SteelMC's own two functions
  (`entity_effect_is_supported`, `post_piercing_entity_effect_is_supported`, opened with `[[widen]]`), since it
  depends on the values too: a sideways push does nothing (review 2); for the other parts a small table. Conditions
  too (review 3): `random_chance` works in `post_attack` but never in the parts read through `requirements_state`,
  `match_tool` in none of them, so the table holds (part, condition) as well. Vanilla has such files itself
  (`soul_speed`); replacing one of those is refused too. The message points to:
- **Behaviour in code**: `reg.enchantment_code("example_gems:vein")` with `.every(ticks, hook)`, `.on_hit(hook)`,
  `.on_block_broken(hook)`: called for a **player** that wears or holds it in one of its slots, with `ctx.level()`.
  These are 9b's events with the check done, so nothing new in SteelMC; for every mob it would need a look at its
  equipment each tick (review 1). (An enchantment without effects plus `held().enchantment(..)` in an event, as today,
  still works.)
- How to get one: vanilla's tags (`minecraft:in_enchanting_table`, `tradeable`, `on_random_loot`) as 9a tag files.

**Recipe results** take any component SteelMC has, several at once: the JSON goes through its own component reader
(`enchantments`, `attribute_modifiers`, `trim`, `custom_name`, `potion_contents`, ..). The stew's and the potion's
special readers go.

**Names on items: the rule for every component (review 1).** Before anything in this step can put a mod's name on an
item, the load path, the content list and the removal learn these names (built first, in 9g-3). One table says where
they are:

| Component | A removed name |
|---|---|
| `enchantments`, `stored_enchantments`, `attribute_modifiers`, `banner_patterns`, `suspicious_stew_effects`, `potion_contents`' own effects; the effects given or taken by `consumable` and `death_protection` | that one entry goes |
| `damage_resistant`, `blocks_attacks`' damage types, `provides_banner_patterns`, and any other list of names or a tag | the name goes from the list; an empty one goes as the item rule in `removal.md` says |
| `trim`, `provides_trim_material`, `jukebox_playable`, `damage_type`, `potion_contents`' potion, every sound | the component goes back to the item's own |
| a placed banner's `patterns` (in the block entity, not an item; review 2) | that one layer goes |

`can_break` and `can_place_on` may hold conditions on components: to check when building. A safety net under it: a
stack the removal touched must still read (`convert.rs` checks that already), and a test walks through *all* of
SteelMC's components for one that names a registry and isn't in the table.

**Renamed names (review 2).** An old name becomes a second key in the registry's own lookup (`effects_by_key` and the
like, opened with `[[widen]]`), pointing at the same entry, so every reader finds it, at no cost. Only
`ItemEnchantments` keeps the saved text itself; a `tail` hook on its reader puts the new name in (with both names on
one item, the higher level stays). An old name that is still registered is refused, as for blocks (review 3).

### What Weld Client needs

| Part | Weld Client | Bundle format |
|---|---|---|
| sounds, block sounds | registers the sounds; a block's own `SoundType` | 12 |
| particles, and the particle of a modded effect | registers simple types; one `WeldParticle` drawn from the bundle's settings, given to the game through Fabric's particle module (a part of Fabric API it doesn't use yet) or a mixin; review 2 | 13 |
| attributes, also changed vanilla ones (the client limits values too); effects, potions | registers them: category, colour, attribute changes (tooltips), a potion's name and effects; a changed range through a mixin on `RangedAttribute` | 14, 15 |
| data files | nothing: sent by the server at login. Textures and texts from the bundle's assets | |

For each registry the bundle gives vanilla's count and the ids in order; Weld Client refuses the bundle when its own
count differs (another mod added some first), as for menus (bug M1). Attributes of modded kind aren't sent as values:
the client has no use for them. A trim shows on worn armor from the mod's textures; the item's icon doesn't show it,
since the game's own item models list only vanilla's materials (documented).

A server with `require_companion = false` is as with modded blocks today: a player without Weld Client gets numbers
their game doesn't know. Sounds go to them by name (`Direct`); effects and particles of a mod aren't sent to them, and
the swirl around someone with a modded effect is vanilla's coloured one (it's sent to everyone near; review 1). A
modded potion is as a modded item is for them today.

**WIT** (`weld:api@0.1.19`): `sound-builder`, `particle-builder`, `attribute-builder`, `effect-builder`,
`potion-builder`, `enchantment-code` resources in `registrar`; `change-attribute` and `migrate-entry` (a kind, the old
name, the new); on `block-builder` `sounds`, on `item-builder` `modifier`, `trim-material`, `plays` and
`banner-patterns`; `play-sound` on every context with a player; in `hooks` a resource `particle` (its kinds are
constructors, so more can be added), a resource `entity`, on `%world` `sound`, `particles`, `entity`;
`effect-context`; exports `call-effect(hook, ctx)`, `call-enchantment(hook, ctx)`. Data files of packages come from
their `data/`, as 9a's.

### Execution context, failures

| Where | Thread, locks | A failure |
|---|---|---|
| Registering, reading files | main, before the freeze | a registration error with the others; the start stops |
| `.every`, `.on_start`, `.on_end` | the world's tick thread, at the start of the entity's effect tick; no entity lock held | the mod's failure rule. The effect stays, without behaviour, and runs out |
| `.instant` | where the effect is given: the world's tick, a packet, or another hook's queued changes; no entity lock held | the same |
| Queued changes | after the hook, no mod lock | an entity that's gone: nothing. Damage or an effect may call other hooks, each entered normally; at the chain limit it stops with a warning (two mods that answer damage with damage) |
| Playing a sound or particles | any hook; packets only | none |
| Attribute reads | the entity's attribute lock, briefly, never held while entering a mod | none for an attribute the entity lacks |

### Data lifecycle

| Change | What happens |
|---|---|
| An effect or attribute goes with its mod | on an entity SteelMC skips unknown ones when loading: gone, nothing else lost. On items: the table above |
| An effect goes, its mod stays | its attribute changes would stay forever (they're saved). The load takes off every `weld:<mod>/effect/..` and gives those of the effects the entity has now, so a renamed effect or a new amount is right too (reviews 1, 3) |
| An enchantment, trim, song, banner pattern or potion goes | today the item would be lost. **The content list gets these names** (`entries`, by registry); the load path notes unknown ones as it does items, so a chunk stays on disk; the removal follows the table above |
| One is renamed | `reg.migrate_rename` as for blocks, with the new handle (review 1: not a second name for it); data files: `reg.migrate_rename("old_name", Entry::enchantment("new_name"))`. The old name is read as the new one, in items and entities |
| An enchantment's max level drops | items keep theirs, as in vanilla |
| A mod is added | nothing saved changes; numbers shift, but saves use names, and the bundle brings the client along |
| An attribute gets another default | entities get it when loaded, except where it was changed once: then its base value is saved with the entity |
| An attribute change stays after its mod goes, on a vanilla attribute | it would last forever. The load takes off every `weld:<mod>/..` of a mod that isn't installed (review 2: not every unknown name, which may be a datapack's; review 3: the content list can't tell, a removed mod is no longer in it), after the effects and before the health is read (`living_entity.rs:286`), so health fits the right maximum |

### Performance budget

- An entity without modded effects: two flag reads a tick (its list is empty; its effects didn't change: a flag of
  Weld's own, set in `mark_effects_dirty`, since SteelMC clears its own when it sends them). An effect with
  `.every(20)`: one entry into the mod a second per entity, under 2 µs. 1,000 entities: about 0.1 ms a tick.
- Attributes: about 80 bytes per registered attribute per living entity (SteelMC's list has a place for each): 10
  modded attributes and 10,000 mobs are 8 MB.
- Reading 100 enchantment files: under 20 ms at start.

### Bugs we could cause, and the tests

| # | Bug | Consequence | Test | Step |
|---|---|---|---|---|
| G1 | A number differs between server and client | wrong sound, or a disconnect at the first effect | the count and id check in the bundle, JUnit and unit, per registry | 9g-1 to 4 |
| G2 | A made `sounds.json` replaces the mod's own entries | silent sounds | unit: both together; the mod's wins per sound | 9g-1 |
| G3 | The client and the server both play a block sound | heard twice | in game: break, place, walk; alone and with a friend | 9g-1 |
| G4 | An effect hook is entered with a lock held (an entity's), or from inside a mod | the server hangs, or the hook is skipped | unit: an effect given in a damage handler of the same mod; one that ends itself; an effect that hurts; an `.on_end` that removes its entity | 9g-4 |
| G5 | `.on_end` runs twice, or not | a leftover change | unit: time, milk, `/effect clear`, death (and what still runs on the death screen), a higher level replacing it, a weaker one coming back under it, cleared and given again in a tick; dying and rejoining dead, respawning at once; not on leaving, loading, or the End's portal | 9g-4 |
| G6 | A modded attribute is missing on an entity made elsewhere (loaded, respawned) | reads as none | unit: spawn, load, respawn, change of dimension | 9g-3 |
| G7 | Damage answered with damage forever | the server stops answering | unit: two handlers that hit back, and a chain of damage and block changes mixed: both stop | 9g-3 |
| G15 | An effect's or a mod's attribute changes stay after it's gone | a player with extra hearts forever | unit: save with it, load without the effect, without the mod, with the effect renamed; a mob and a player | 9g-3, 9g-4 |
| G17 | A player's attribute changes are lost, or their health is cut at login | hearts lost at each login | unit: 30 health with a change to the maximum: leave and join, change of domain, death, the End's portal | 9g-3 |
| G16 | An old name isn't found, or stays on the item | an enchantment that does nothing after an update | unit: each kind renamed, on an item, an entity and a banner: read, saved, new name inside | 9g-3 to 6, each with its kind |
| G8 | Weld reads an enchantment file differently from SteelMC | wrong strength | unit: **all 43 vanilla files through Weld's reader equal SteelMC's own entries** (with the refusal off), and their NBT too | 9g-5 |
| G9 | A piece that does nothing is accepted | an enchantment that doesn't work | unit: one file per refused piece and per (part, effect) pair, each (part, condition) pair, a sideways push, an empty sound list | 9g-5 |
| G10 | A made tag is missing or empty | it fits no item | unit: tag, one name, a list; an unknown item is an error | 9g-5 |
| G11 | An item loses more than the removed name, or a chunk with one won't load | lost items | unit: one item per component in the table and a placed banner, in a chest, a shulker box, a player's inventory; removal, and starting without the mod; the walk through all components | 9g-3 |
| G12 | A replaced vanilla enchantment works by half | some code uses the static | unit: `sharpness` at another strength: damage and tooltip | 9g-5 |
| G13 | A data entry the client can't read | nobody can join | unit: NBT of every vanilla entry equals SteelMC's; in game: join with one of each | 9g-5, 9g-6 |
| G14 | A component on a recipe result has another hash than the client's | the crafted item flickers | unit: against SteelMC's generated results; in game: craft and shift-click | 9g-6 |

### Build order

1. **9g-1: sounds** (WIT 0.1.19 begins, bundle 12): the builder, made `sounds.json`, playing, block sounds. *In game*:
   the polisher hums; the ruby block has its own step.
2. **9g-2: particles** (bundle 13). *In game*: sparkles while polishing.
3. **9g-3: `Entity`, attributes, and names on items** (content list, load path, removal; bundle 14). *In game*: `/gems
   luck` shows it; an item that changes it; more hearts than vanilla's limit; remove the mod: the item stays.
4. **9g-4: effects and potions** (bundle 15). *In game*: using a polished ruby gives Ruby Sight: a sparkle and a line
   above the hotbar with the distance to the nearest ruby ore; it ends with milk; a potion of it.
5. **9g-5: enchantments and damage types.** *In game*: "Gem Finder" from the enchanting table gives more rubies; dying
   to a polisher says so.
6. **9g-6: trims, songs, banner patterns, recipe results.** *In game*: armor with a ruby trim from a recipe; a ruby
   disc in a jukebox. Then the release.

### As built: 9g-1, sounds

- As designed: `reg.sound`, `world.sound(..).play()`, `ctx.play_sound`, `.sounds(BlockSounds::..)`, the made `sounds.json`
  (a mod's own entries win) and the start's warnings: no file, not Ogg Vorbis, stereo (it sounds the same from
  everywhere).
- **A block's sounds are looked up when the block registers**, not at the end, as SteelMC makes the block with them.
  Another mod's sound needs that mod first (`after` in `mod.toml`); the error says so.
- **`require_companion = false`**: a mod's sound played by a mod goes by its name to everyone. A **block's own** sounds
  are played by SteelMC by number, so those aren't covered yet: a block with a mod's sounds can disconnect a player
  without Weld Client.
- An unknown name while playing is an error in the log with the nearest name, and nothing plays; the mod stays on.

### As built: 9g-2, particles

- As designed. The picture is drawn at the size the mod gives in blocks; `<name>_0.png`, `<name>_1.png`, .. are frames
  shown one after another over its time. `.lasts(n)` is n ticks to a fifth more, so a burst doesn't vanish at once.
- **`.at(x, y, z)`** (new): the place in the block, from its corner as `.shows` has it. Without it, particles at a solid
  block start in its middle, where nobody sees them.
- **`Particle::of_block(name, block)`** (new) for vanilla's others that show a block (`falling_dust`, `block_marker`, ..);
  blocks are given by name, in their default state. Those that need a target or a delay (`vibration`, `trail`,
  `shriek`, `sculk_charge`, the geysers') are refused by name for now.
- What a vanilla particle takes with it is checked against SteelMC's own type (one field opened with `[[widen]]`), so a
  wrong one is an error in the log and not a crash.
- A particle without a picture shows vanilla's plain dot, with a warning at the start. At most 1,000 per call.
- **Weld Client uses a mixin** on the game's list of particles, not Fabric's particle module: one small class instead of
  another dependency.
- **WIT**: a `variant` for what vanilla's take, not a resource. New kinds need a new function then, but both sides stay
  much smaller.

### Changes to other documents when built

`api.md` §6's 9g row links here, 9a's "9g adds more" is done; `removal.md` gets the names on items; `client.md`
formats 12 to
15. The smithing table and loom menus, brewing, paintings and goat horns go on §5's list of what waits for SteelMC.
    Easy Magic, named in §6 for 9g, changes the enchanting table itself, which no step has: it goes on 9l's list.

### Open questions

1. **An enchantment file with a piece SteelMC doesn't do: refuse it, or load it with a warning?** Refusing stops the
   server and names the piece; loading gives an enchantment that partly does nothing. Recommended: **refuse**, as for
   loot in 9a.
2. **Music discs and banner patterns too?** They aren't in the plan's outline, but no later step has them and the work
   is small. Recommended: **yes, in 9g-6**. (Patterns only from recipes, loot and `/give` till SteelMC has a loom;
   paintings and goat horns wait: SteelMC has neither.)
3. **Trims now, though players can't use a smithing table yet?** They'd work through recipes, loot and `/give`, and
   normally the day SteelMC gets the menu. Recommended: **yes**; building the smithing table ourselves isn't.
4. **Potions: a call in 9g without brewing?** Mods can give, sell or loot them; brewing waits for SteelMC.
   Recommended: **yes**.

### As built: 9g-3, attributes, entities a mod can act on, and names on items

- `ctx.player()` is on every event and hook with a player; a command's is `source_player()`, since `player("who")` is
  the argument. `world.entity(id)` finds one again later. A lent entity is the same type as a found one.
- A change to an entity from inside a hook waits until the hook is done, as writes to the world do, so two handlers that
  hurt back can't go round for ever (G7).
- `change(..)` lasts: a player's are kept in Weld's own saved data (`weld:attribute_changes`), another entity's in
  SteelMC's. `change_until_reload(..)` doesn't last.
- **Names on items** are one table (`insert/steel_registry_names.rs`) that the load path, the scan and the conversion all
  walk. It differs from the plan in three places. A **sound** goes as a field where SteelMC has a default for it
  (`consumable`, `equippable`, `blocks_attacks`, the weapons), so the rest of the component stays; `break_sound` and a
  spelled-out `instrument` go whole. An `attribute_modifiers` list left empty **stays**, as "none", or the item's own
  would come back. A condition in `can_break` or `can_place_on` that asks for a removed name goes, since it can't hold.
- The load path notes names where SteelMC reads components and banner layers (`DataComponentPatch`, `DataComponentMap`,
  `BannerPatternLayers`), so what a block entity stores for its item is covered too.
- `reg.migrate_rename("old", handle)` takes a block, an attribute or a sound. The other kinds get it with their step.
- A mod's saved attribute changes go with its other data, when the removal is told to delete that.
- **Limit:** a `#tag` on an item that only a removed mod made isn't looked at.
- The test that walks SteelMC's components has the ones that name nothing in a list: a new component in SteelMC fails it.

### As built: 9g-4, effects and potions

- As designed: one list per entity, compared at the head of its effect tick. The flag that says "something changed" is
  Weld's own, set where SteelMC marks its effects (`mark_effects_dirty`).
- **What an effect names is looked up when it registers** (attributes, sound, particle; for a potion its effects), as for
  blocks' sounds: another mod's needs that mod first, and the error says so.
- The first `.every(n)` comes n ticks after the start, or after a load. It isn't saved how far it was.
- An effect's changes are called `weld:<mod>/effect/<name>`, with `.1`, `.2` for a second and third, since two on one
  attribute would replace each other. A mod's own `change` can't have a name that begins with `effect/`.
- **Coming back to life without a respawn** (a mod that sets the health of someone dead): what they still have starts
  again.
- **`give_effect` with one that works at once** works once, whatever its ticks. Until now, `give_effect("minecraft:
  instant_health", 20, 1)` healed twenty times.
- **Items as `/give` writes them** wherever a mod gives or drops one: `ctx.give("minecraft:potion[potion_contents=..]", 1)`,
  read by SteelMC's own parser. `ModPotion` has `.bottle()`, `.splash()`, `.lingering()` and `.arrow()` for it.
- New on every entity: `tell` and `show_above_hotbar`.
- With `require_companion = false` an effect's own modded particle becomes vanilla's coloured swirls. It's decided at the
  start, so changing the setting needs a restart for that part.
- A discarded or unloaded entity gets no `.on_end`; nor does a mob that turns into another.
- `bundle_format` takes a list of (format, needed) now, instead of thirteen yes-or-nos in a row.

### As built: 9g-5, enchantments and damage types

- As designed: files in vanilla's format, read into SteelMC's own entries, all of vanilla's compared in a test. A part, a
  condition or an effect SteelMC doesn't run is refused by name.
- **The code's hooks are the events a mod already has**, with "does this player have it, and at what level" asked first,
  instead of a list per player that is worked out again when equipment changes. One less thing to keep right; the cost is
  one look at the slots per `.every`, hit or broken block. So `.on_hit(|ev, level|)` gets the damage event itself, and
  packages need no `call-enchantment`.
  - `.on_hit` counts hits by hand (attack, mace, spear), not shots or what a mod deals, so it can `hurt` without
    starting itself again.
  - `.on_block_broken` runs after the block broke: a tool that broke with that very block isn't counted.
  - Only players: a zombie with the enchantment gets what its file says, not the code.
- `EntityView::enchantment(name)`: the highest level on what anyone wears or holds, in the slots it works in.
- Code for an enchantment that doesn't exist stops the start, naming the file it looked for.
- Renames of file entries wait until the files are read: `reg.migrate_rename("old", Entry::enchantment("new"))`.
- Weld Client needs nothing new: enchantments and damage types go to every client at login.

### As built: 9g-6, trims, songs, banner patterns, recipe results

- As designed, plus **a default for every field**: `{}` in `data/<mod>/trim_material/ruby.json` is a whole trim material. Its
  picture is `textures/palettes/trim/ruby.png` (8 by 1 pixels, light to dark), its text "Ruby Material". A trim pattern's are
  `textures/trims/entity/humanoid/<name>.png` and `humanoid_leggings/<name>.png`, drawn in greys; the `.mcmeta` beside them,
  which makes the game colour them, is Weld's. A missing picture is a warning that names the path.
- **A music disc needs only its sound**: `reg.item("ruby_disc").copy_of("minecraft:music_disc_cat").plays(tune)`. Weld makes
  the song: its length from the `.ogg`, its text from the name, a comparator signal of 15.
- **An item may name such a file while it registers.** The files are read after every mod registered, but SteelMC's items
  can't change later, so the one an item names is read at that moment. It can't have load conditions then.
- **Files with vanilla's names are refused** for these four kinds, against the design: SteelMC's items hold its own
  entries, so a replaced song would be sent to clients but not played by the server.
- **Recipe results and loot's `set_components`** (new; loot had none) take any component a saved item can have, `!name` to
  take one away. SteelMC's readers look names up in `REGISTRY`, which isn't there yet while mods register: a hook in its
  `deref` hands them the registry being filled, on that thread only (`while_filling`). Afterwards it costs nothing: `deref`
  makes that check anyway. A wrong value is refused with the component's name, not what's wrong inside: SteelMC's readers
  don't say.
- Bundle format 16: the three components on items. The entries themselves go to every client at login.
- A trimmed item's icon stays untrimmed, as the design says.
