# 9i. Entities: mobs of a mod's own

**Draft 3** (2026-12-23; the self-review and two review rounds folded in, see the end; round 2 found it ready for the
try-outs), written during the holiday; the choices marked *(Claude's)* are easy to change later and wait
for Sjims's look. A mod can add a creature: how big and strong it is, what it does, how it looks and moves, where it
appears, and code for what is special about it. Later in the step: things thrown. Both forms, one source. Built after
9h. Its place in the outline: `api.md` §6.

Facts about SteelMC are from `steel-work` (upstream `b28464f2a`, woven), `steel-core/src` unless said; Weld's own files
are in `mods/steel/weld_api/src`. "The game" is Minecraft 26.3's own classes, read with `javap`.

### What exists today

- **Types** (`steel-registry/src/entity_type.rs:305`): key, size, tracking range, category, a dozen flags. A registry
  that's open until the freeze and takes `'static` entries, as blocks do.
- **Making one**: a table with a row per type, filled in `init_entities` (`entity/registry.rs`) after the freeze:
  `factory` and `load_factory`, plain `fn`s that **get the type**. One `fn` can so serve all mods' mobs and look its
  description up by type. `/summon`, spawn eggs, spawners and loading all go through it (`entity/spawn.rs:115`).
- **A mob is a Rust type** with a field for each layer (`EntityBase`, `LivingEntityBase`, `MobBase`, its synced data) and
  the traits `Entity`, `LivingEntity`, `Mob`, `PathfinderMob`, and `Monster` or `AgeableMob` + `Animal`. The smallest,
  the endermite, is 350 lines (`entities/mobs/hostile/endermite.rs`), most of them the same for every mob.
- **Goals** (`entity/ai/goal/`, 30 kinds): float, melee, stroll, look at players, panic, breed, tempt, follow parent, avoid,
  targets, ... `Goal` is a trait of eight methods; a selector picks by priority and by what a goal controls (move,
  look, jump, target). Pathfinding and navigation work. **Goals run with both of the mob's selectors locked**
  (`mob/pathfinder.rs:153`): code called from one must not touch that mob's goals.
- **Ticking** (`entity/manager/mod.rs:1901`): one after another in their world's own tick, only in ticking chunks, from a list
  made at the start of the tick.
- **Saving** per entity: type by name, position and so on, and NBT written by `save_additional`. An unknown type is skipped by
  SteelMC, but **Weld already keeps the whole chunk on disk** then (`load.rs:82`).
- **SteelMC doesn't spawn mobs while playing.** Animals appear once, when a chunk is generated
  (`worldgen/spawn/mod.rs:41`), from a list per biome compiled in; spawners and eggs work. There's no `NaturalSpawner`: at
  night nothing comes. **Despawning far from players works, for everything that isn't an `Animal`** (`mob/mod.rs:742`, `:1297`):
  beyond 128 blocks at once, beyond 32 by chance.
- **Spawn eggs** find their mob in the item's `entity_data` component (`behavior/items/spawn_egg.rs:37`).
- **To players**: `CAddEntity` has the type's number (`entity/tracker/mod.rs:941`), then synced data by index. A type's number
  the client doesn't have is an error and a disconnect.
- **The game's side**: `EntityType.Builder`, a class per creature, a renderer per type (`EntityRenderers`, or Fabric's
  `EntityRendererRegistry`, whose module `fabric-rendering-v1` Weld Client has). Models are trees of parts with boxes
  (`PartDefinition`), animations keyframes per part (`AnimationDefinition`: position, rotation, scale; linear or
  Catmull-Rom). **Both can be built at runtime from data.**
- **Weld today**: events for damage, death and use, `EntityView`, `ctx.world().entity(id)`, attributes, effects,
  loot tables of any namespace (but a **death** looks only in `minecraft:entities/<path>`, `living_entity.rs:1433`), values kept per player, world, chunk and block. Starting attributes per type can
  be set (`change_attribute`, 9g-3).

### Options

**How a mod describes a mob**

| | How | For | Against |
|---|---|---|---|
| M1 | Woven mods write SteelMC's traits | everything SteelMC has | not for packages; 350 lines before anything special |
| M2 | **One Rust type of Weld's, filled in by a description** (`reg.mob("ruby_golem").size(..).goals(..)`), with hooks for code | short, the same in both forms, saved and synced by Weld | only what the description and hooks offer |
| M3 | Data files, as Bedrock's behaviour packs | no code | a format of our own, or Bedrock's with half of it missing |

**Chosen: M2.** M1 stays possible in woven mods. **Built as one Rust type**, not two as planned here: `as_animal` can be answered per mob
just as `as_monster` is *(Claude's)*. The plan was `ModMob` and `ModAnimal`
(ages, breeds). `ModMob` has the `Monster` and `Enemy` traits too, and answers `as_monster` and `as_enemy` from its
description: SteelMC asks those (`entity/entity/mod.rs:1739`), for where it likes to walk, leads and beds.

**How it looks**

| | How | For | Against |
|---|---|---|---|
| L1 | Look like a vanilla mob, with another texture | no model needed | the renderers want vanilla's own classes; poor choice of shapes |
| L2 | **Blockbench's Bedrock files** (`.geo.json`, `.animation.json`) | the most used mob format outside Mojang (GeckoLib's too), one free tool, model and animations as data | its formulas (Molang) need an interpreter; flipped axes |
| L3 | Java code in the client part | all of the game's freedom | client parts are WebAssembly in a sandbox and can't |

**Chosen: L2, read on the server**, which checks it at start and sends a plain list of parts and keyframes in the bundle. The
client only builds. A Molang formula in an animation is refused at first, naming the bone; numbers cover what Blockbench's
timeline makes. Boxes need "Box UV"; per-face UV is refused with those words.

**Code: goals or orders?** A goal written in a mod means closures called from inside SteelMC's selector, with the locks
above, up to every tick, for packages a sandbox call each. Instead **a mod gives orders** from its `on_tick`:
`me.walk_to(pos, 1.0)`, `me.attack(target)`, `me.stop()`. Two small goals of Weld's carry them out ("Orders" below).
Goals of a mod's own can come later on top (question 1).

### Chosen design

```rust
let golem = reg
    .mob("ruby_golem")
    .size(1.4, 2.7)
    .health(60.0).speed(0.25).attack(8.0).armor(4.0).attribute("minecraft:knockback_resistance", 0.8)
    .kind(MobKind::Creature)                       // or Monster: gone in Peaceful, likes the dark, no lead, despawns
    // .despawns(true)                             // otherwise as the kind: a creature stays
    .xp(5)
    .sounds(MobSounds::of("minecraft:iron_golem"))  // .hurt(..), .death(..), .step(..), .ambient(..)
    .goals(|g| g.float().orders().melee(1.0).stroll(0.6).look_at_players(6.0).look_around())
    .targets(|t| t.who_hurt_me().nearest("#example_gems:golem_hunts"))
    .drops(Loot::new().item("example_gems:ruby").count(1..=3))
    .spawn_egg()
    .spawns(Spawn::in_biomes("#minecraft:is_forest").up_to(2).every(120).in_new_chunks(1))
    .on_tick(20, |ctx| { /* ctx.me(): heal, walk_to, target, get, set, play */ })
    .on_use(|ctx| ..)                               // right-click: true when it did something
    .register();
ctx.world().spawn(&golem, pos);
```

- **The order of goals is their priority**; the lists are SteelMC's own goals with vanilla's settings. `melee` for a mob without
  `.attack` is an error at start. `who_hurt_me` doesn't call others: SteelMC's goal finds allies by Rust type
  (`hurt_by_target.rs:71`), which all mods' mobs share. `.who_hurt_me_or_mine()` is Weld's own goal and compares the entity type.
- **Animals**: `reg.animal("ruby_beetle").food("#example_gems:beetle_food")` adds babies, breeding (the child is of the same type) and
  following food; `.goals(|g| g.like_a_cow())` fills in the usual list.
- **`ctx.me()`** is an `EntityView` (9b) with more: `walk_to`, `look_at`, `attack`, `target()`, `stop`, `play("stomp")`, and
  values kept with it: `let anger = reg.entity_data::<u32>("anger")`, `anger.get(me)`, `anger.set(me, 3)`, as 9c's others.
- **Files**: `geo/ruby_golem.geo.json`, `animations/ruby_golem.animation.json` and `textures/entity/ruby_golem.png` under
  `assets/<mod>/`. Animations go by name: `idle`, `walk` (in step with the legs' swing), `attack`, `death`; any other
  one is for `play`; `play` on "idle", "walk" or "death" is refused in the log, as they go by themselves *(Claude's)*. With a `death` animation the mob doesn't tip over; it has the usual 20 ticks. Without a geo file the mob is a plain box of its size with the missing texture, and one warning.
- **The name** is `entity.<mod>.<name>` in the language file.

### The parts

**Server.** `mobs.rs` has `MobSpec` and `ModMob`, `mobs/animal.rs` `ModAnimal`; what both do is in functions they share. The specs
are in `Registered`, looked up by the type's address in the factory and kept as `&'static` in the entity. `tail` on
`EntityRegistry::new` registers the two `fn`s for each type (as `BlockEntityRegistry::new` has it for kept blocks; the
closure in `init_entities` can't be a target). Synced data: `EndermiteEntityData` (exactly a mob's) and `SquidEntityData`
(exactly an ageable mob's). Both types override `death_loot_table` with `<mod>:entities/<name>`, keeping a table set on the
mob itself, and `remove_when_far_away` with the kind's answer or `.despawns`. `ModAnimal` calls `custom_server_ai_step_animal` too.
What SteelMC doesn't ask `as_monster` for, `ModMob` answers by kind itself, as the endermite does: XP and loot rules, the
sound source, fall and swim sounds, `monster_ai_step`.

**Attributes**: SteelMC panics when one it needs is missing (`attribute.rs:353`; every path needs `follow_range`, every hit
`attack_damage`). So each mob has vanilla's whole list for a mob with vanilla's values, `attack_damage` too, and the described ones over it; the
client gets the same list. `.follow_range(32.0)` has a word of its own, as it also limits how far a mob finds its way.

**Hooks run outside the goals**: `on_tick` in `custom_server_ai_step`, after the selectors are done and unlocked. `on_use` in
`mob_interact`. Hurt and death are 9b's events; `.on_hurt` and `.on_death` on the mob are short for them, filtered. **Those two
run while the attacker's goals are locked** when a mob's `melee` did it, and what the hook asked for is carried out right after
it, still so. The rule: **nothing a mod can ask for may lock a mob's goals or targets.** Orders have a lock of their own; clearing goals
and leads aren't offered, nor asking whether it panics. The orders' lock is never held while calling SteelMC. A test asks for everything there is against the attacker.
For packages each is one call, as for kept blocks: at most one `on_tick` per mob in `every` ticks, spread by the
entity's number so that a hundred golems don't all think in the same tick.

**Orders** are two slots on the mob, behind a small lock of their own, not saved:
- **Where to go**: `walk_to(pos, speed)`, carried out by the `orders` goal at its place in the list; `look_at` goes with it. While a goal
  before it is busy the order waits, and being interrupted doesn't end it. It ends on arrival, when there's no way, or after 30 seconds of
  walking, by the world's clock (goals run every second tick). SteelMC's paths stop at `follow_range`, and one to an unreachable place is
  a partial one, so: **arrived** is by the distance to the place; at the end of a partial path it plans again while it came nearer; **no
  way** is when it didn't. In the air it waits. A new order has a new number, which the running goal notices.
  While it walks, goals after it in the list wait, `melee` too: put `orders` after `melee` for a mob that should rather fight.
  `look_at` alone claims only the head, so strolling goes on (a goal of its own beside `orders`).
  `me.order()` says `Waiting`, `Walking`, `Arrived`, `NoWay`, `TookTooLong` or `None`. A new one replaces it.
- **Whom to fight**: `attack(target)`, carried out by a goal of Weld's before all others in the target list, so `nearest` and
  `who_hurt_me` don't take over. It ends when the target is dead, gone or out of reach of `follow_range`, or with `stop()`. The hitting is
  `melee`'s; `attack` on a mob without it says so once in the log.
- `.orders()` missing from the goals while the mod gives a `walk_to` or `look_at`: the same, once in the log. Only mods' mobs take orders.
- `me.order()` is also `None` after `stop()`; `look_at` lasts two seconds *(Claude's)*.

**Spawning** (`mobs/spawning.rs`): Weld's own, **for mods' mobs only**, in numbers a person can picture instead of vanilla's
weights: those only mean something against vanilla's other mobs and caps, and SteelMC has neither while playing.
- `.up_to(2)`: no more than that many of this mob within 128 blocks of a player. `.every(120)`: for each player about every so many
  seconds a try, spread at random; without it 120 for a creature, 10 for a monster. `.group(1..=3)`: how many at once.
- A try tests up to 16 places and takes the first that fits, 24 to 96 blocks from that player (in a straight line, so none is gone at its
  next check), in a ticking chunk; the biome, the ground, room for its size, no player within 24 blocks, and for monsters darkness by
  vanilla's rule. A creature stands on the surface; a monster at any height, so in caves too. Finding none is fine; nothing loads a
  chunk. Two players near each other share what's there, as both count the same mobs.
- A monster more than 32 blocks away lives about 70 seconds (SteelMC's rule, vanilla's), so its `every` has to be short to get near
  `up_to`: the doc comment says so.
- It runs beside `flush_block_ticks` in `World::tick_game` (`world/mod.rs:613`): after the entities, before players are told. Not while the
  ticks are frozen. The mobs around are counted for all kinds in one pass, only in ticks with a try.
- `doMobSpawning` off, or Peaceful for monsters: none.
- A spawner block asks a rule per type, and allows all without one (`spawn_placements.rs:28`): the kind `Monster` gets the darkness rule there.
- `.in_new_chunks(1)`: with new land, that many groups in 100 chunks on average, by the seed. `after` the call of `spawn_original_mobs`
  (`worldgen/stages/spawn.rs:38`), with random numbers of its own: vanilla's animals stay where they were. The hook sees the region only
  shared, which is enough to add an entity. For a mob that despawns it's an error at start. It doesn't run with `doMobSpawning` off.

**Client** (Weld Client 0.1.15, bundle format 17): `WeldMob extends PathfinderMob` and `WeldAnimal extends Animal`, a type for each
mob, their starting attributes (the game takes them from a fixed map, `DefaultAttributes`; Weld Client
answers for its own there, `DefaultAttributesMixin`), and one renderer that builds the parts from the list. The entity numbers are compared as
the other registries' are. `play` is a message with the entity's number and the animation's, sent to who sees it.
A mob with `on_use` is marked so, as used blocks are (format 8): its class then answers a right-click with success, otherwise the
player's game goes on and also uses what's in the hand. As for blocks it answers `CONSUME`, so the arm swings once, and a marked mob takes the
click also when `on_use` says false. For an animal `on_use` comes before feeding, and true ends it there. `isFood` is answered from the item list or tag. Monsters can't be leashed there either.

`play` goes out after the tracker's own packets of that tick, so a mob made in the same tick is known by then. Who comes near later
doesn't see it.

**The egg** is an entry of its own kind in the list, with the mob's name: the client makes a real `SpawnEggItem` and fills in its own type. (As a
component it would be refused, `settings.rs:21`, and it has a number inside.) **The order on the client**: sounds, attributes, effects, entity
types with attributes and renderer, then blocks and items. The counts and number checks get entity types too.

**The model**: a bone named `head` turns to where the mob looks, without a word of code *(Claude's)*. Every bone is a part, its pivot made relative to its parent's (Bedrock's are absolute). A box with a rotation of its own
becomes a part of its own, as only parts can turn. Keyframes are linear or Catmull-Rom; Blockbench's `step` becomes two keys, and one with
different values before and after also; `bezier` is refused by name. An animation for a bone the model lacks would throw in the game, so
it's an error at the server's start.

**Players without Weld Client** (`require_companion = false`): their game doesn't know the number, so for the whole server the packet
would be wrong for them. A server with mods' mobs refuses to start with that setting, naming the mob *(Claude's; Sjims: players without
Weld Client aren't planned for)*.

### Execution context, failures

- Descriptions, geo and animation files are read at start on the main thread; all mistakes are told together.
- A mob's hooks run in its world's tick, on that world's worker, with nothing of the mob locked. A panic or trap in a package's hook
  switches off as `on_error` says, as elsewhere; the mob stays, with its goals.
- `ctx.world().spawn` is queued until the hook is done, as the other changes to the world.
- `me` may be gone when a queued change is carried out: it's looked up by its id again, as in 9g.

### Data lifecycle

| | What happens |
|---|---|
| A mod with mobs is taken out | the content list (`weld-content.toml`) has the types, so the server refuses to start until `weld remove`; that takes the entities out of the chunks, after a copy. New for it (`removal.rs:248` looks only inside
an entity): the entity's own type; passengers; what a player rides (`RootVehicle`); and the names inside data: a spawner's mobs,
`entity_data` on items (also a vanilla egg somebody gave another mob), `bees`; and the statistics, which count kills per type
(`player/mod.rs:1019`, `:1802`). An egg loses the component, a spawner that entry. **Who rides a removed mob and isn't removed itself stays**, at its own
place: today passengers go with what they ride (`convert.rs:572`) |
| It's taken out by hand all the same | the chunks with one stay on disk unchanged (`load.rs`) |
| An update drops or renames a mob | the same check; `reg.migrate_rename(..)`, which gives the registry the old name as a second key (as for other entries, 9g), so
everything that reads names finds it; the egg's item is renamed along |
| A mob's size, health or goals change | saved ones take the new description; health above the new most is cut. An attribute the world changed on one (a command, an effect, SteelMC's bonus at spawning) keeps the value it was saved with, as in vanilla |
| Kept values a mob no longer has | stay in its NBT unread, as 9c's |
| A child or a grown-up whose mod stops being an `animal` | the age in its NBT is ignored |

### Performance budget

| What | Budget |
|---|---|
| A mod's mob with a cow's goals, a tick | at most 1.1 times SteelMC's cow |
| A package's `on_tick`, empty | under 5 µs, once in `every` ticks |
| Mods' spawning, 10 players, 20 kinds | under 20 µs a tick on average, 1 ms in a tick with a try; nothing without mods' spawns |
| 100 golems on screen | Sjims's eyes; at most 2 ms a frame |

**Measured** (2026-12-24, Claude's own runs): a mod's animal takes 1.02 times a cow's tick (9.2 µs); a try at spawning 13 to 22 µs, so 20 kinds
of monster and 10 players come to about 22 µs a tick, a little over the 20, and creatures to 2 µs; a package's `on_tick` that reads one saved
value 5.7 µs (an empty one wasn't measured). A golem walked 60 blocks home in about 36 s. With a player in Creative
in the mountains, a killed golem was replaced by a new one after 5½ minutes, and there was one from then on. **Not measured:** an hour of monsters coming and going, and
100 golems on screen.

### Bugs we could cause, and the tests

| Bug | How it's prevented, and the test | Step |
|---|---|---|
| An entity number that differs between server and client: the wrong mob, or a disconnect | counts and names are compared at joining, as for blocks; test with a list in another order | 1 |
| Synced data under an index the client's class doesn't have | the classes are chosen to have the same layers; a test compares the indexes with the game's (a list taken from it) | 1 |
| A golem is gone when its player walks away | creatures stay; a test with a player at 200 blocks, for each kind and `.despawns` | 1 |
| A mod's `cow` drops beef, or a mod's mob nothing | its own table by its own namespace; test with both | 1 |
| One mod's mob hurt, all mods' mobs come | `who_hurt_me` calls nobody, `who_hurt_me_or_mine` only its type; test with two types | 1 |
| A creature treated as a monster | `as_monster` from the description; test of light, lead and XP | 1 |
| A mob that hunts players in Creative | SteelMC's `can_attack` stays in between; test | 1 |
| The model's boxes in the wrong place or turned wrong | a model with a turned box in a turned bone, compared with Blockbench's own picture | 2 |
| A bone that names a missing parent, a circle, or 10,000 boxes; an animation for a missing bone | checked at start; at most 512 parts, turned boxes counted | 2, 3 |
| Two animations on one bone | the later one adds to the first, as in vanilla; looked at in the game | 3 |
| A hook that asks for the mob's goals while they run hangs the world | the rule under "Hooks"; a test with every change there is, from `on_tick`, `on_use`, `on_hurt` and `on_death`, against itself and its attacker | 4 |
| `on_tick` that kills or removes its own mob | the rest of its tick checks `is_removed`; test | 4 |
| An order that never runs, or runs out while waiting | the clock runs only while walking; test with a target in between | 4 |
| Right-click also eats or throws what's in the hand | the mark on the client; tried in the game with food | 4 |
| A removed mod's mob in a boat, a spawner, an egg, under a player | each place is searched; a test for each | 5 |
| Taking out a golem deletes the named pig on its back | riders that stay move up; test | 5 |
| A missing attribute stops the server | the whole list for every mob; a test runs every goal on the barest mob there is | 1 |
| A walk that says it arrived halfway | by distance; a test over 60 blocks, one to an island, one begun in a jump | 4 |
| A spawner gives monsters in daylight | the rule for the type; test | 1 |
| Vanilla's animals move for the same seed | our pass has its own random numbers; the chunk tests with mods' spawns on | 6 |
| Mobs without end | `up_to` counts what's there; test with 1,000 rounds and a mob that wanders off | 6 |
| Spawning loads chunks, or puts one in a wall | only ticking chunks, and the room is tested; test | 6 |
| A baby grows up as another mod's mob, or two mods' animals breed | SteelMC compares the entity type (`animal.rs:163`); test with two types | 7 |
| Food that the client doesn't take for food | `isFood` from the same list; tried in the game | 7 |

### Build order

0. 🧪 **9i-0 Try-outs** (done along with the parts, but for the hour of monsters): `tail` on `EntityRegistry::new` with two types; the hook after `spawn_original_mobs` with its `&mut region`; a type
   built from data in the client, with attributes, an egg through the bundle, and a model with a turned box; a `walk_to` over 60 blocks; an
   hour of monsters coming and going, counted; what `on_tick` costs a package.
1. 🧪 **9i-1 Mobs on the server**: `reg.mob`, kinds, goals and targets, sounds, drops, the egg (its number in `entity_data` needs the types
   registered before the items on the client), saving; drawn as a plain box.
2. 🧪 **9i-2 Models**: the geo file, its checks, the renderer. Example Gems: a ruby golem that stands, walks, fights.
3. 🧪 **9i-3 Animations**: the file, the four names, `play`.
4. 🧪 **9i-4 Code**: `on_tick`, `on_use`, orders, kept values, `spawn`. The golem mends itself, takes a ruby, guards a place.
5. 🧪 **9i-5 Removal and renames**, in all the places. In a player's file the riders of a removed mount have nowhere else to be: the first
   becomes what the player rides *(Claude's)*. Items can be renamed too now, and a renamed block's item is.
6. 🧪 **9i-6 Spawning**: new chunks first, then while playing.
7. 🧪 **9i-7 Animals**: `reg.animal`. Example Gems: a ruby beetle.

Each: both forms, tests, Example Gems, docs, commit. **Things thrown** (`reg.projectile`) get a design of their own afterwards: another Rust
type, another client class.

### Changes to other documents when built

`api.md` §6 row 9i (its look-alikes are out: Sjims, no players without Weld Client), `removal.md` (entity types), the README's list, the
prelude's doc comments, `CHANGELOG`, `docs/holiday.md`.

### Open questions

1. **Goals written by a mod**? Recommended: later; orders cover what the example mods do.
2. **Should Weld also spawn vanilla's mobs** that SteelMC has (cows, blazes) while playing? Recommended: no, that's SteelMC's to do.
3. **Riding a mod's mob** (a mount, an aircraft)? The player's own game moves what they ride, so it needs movement code in the
   client. Recommended: a step of its own, after 9j.
4. **Bosses** (a health bar on top of the screen)? Recommended: later, with a design of its own.
5. **Swimming and flying mobs**? Every goal here is for walking. Recommended: after 9i, once the walking ones are tried.
6. **A vanilla mob's model with the mod's own picture**, without Blockbench? Many mods want just that. Recommended: after 9i-3.

### What the reviews changed

- **Self-review**: the hooks' place checked (after the goals, unlocked).
- **Round 1** (6.5 of 10; its main claims checked in the code, all held): creatures would have despawned; vanilla's spawn weights meant
  nothing without vanilla's mobs, now plain numbers; deaths looked for drops in vanilla's namespace; two hook places the
  weaver can't use; monster or not by the description; alerting called every mod's mobs; orders got two slots and rules; a rule
  about locks in `on_hurt`; client attributes and right-clicks; removal's hidden names; turned boxes; removal and models are steps of their own,
  things thrown went out.
- **Round 2** (8 of 10, nothing critical, its important claims checked): how long monsters live and what a try is; what arriving means
  when paths are cut off; the egg as its own kind; statistics and riders in removal; renames by the way there is; the whole attribute list;
  spawners and light. The lock rule held for every change a mod can ask for today. It advised try-outs instead of a third round.
