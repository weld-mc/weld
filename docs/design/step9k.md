# 9k. Extra slots, and values on things

**Draft 3** (2026-12-24; a self-review and two rounds by fresh reviewers folded in, see the end), written during the
holiday; the choices marked *(Claude's)* are easy to change later and wait for Sjims's look. Two things mods build on elsewhere: **slots to wear
more** (rings, amulets, belts: Curios, Trinkets, Accessories) and **values kept on an item or a creature** (Cardinal
Components). Both forms, one source. After 9j. Its place in the outline: `api.md` §6.

Facts about SteelMC are from `steel-work/steel-core/src` (upstream `b28464f2a`, woven); Weld's own files are in
`mods/steel/weld_api/src`.

### What exists today

- **A player's own items** are 43 slots (`player/player_inventory/core.rs:60`). Their number is fixed in the game too.
- **What worn things do**: once a tick SteelMC compares the equipment with last tick's and swaps attribute modifiers
  (`living_entity.rs:2174`), per `EquipmentSlot`, a closed list.
- **Death**: `die` drops `inventory.take_death_drops()` unless `keepInventory` or a spectator (`player/mod.rs:1005`). Curse of
  Vanishing's items go. A respawn makes a **new** `Player` with a new attribute map (`lifecycle/respawn_restore.rs:59`).
- **Loading**: effects, then health, **then** the inventory is cleared and filled (`player_data.rs:477`), at a join twice
  (`server/player_admission.rs:281`). Coming back from the End sets the health **before** Weld's hook (`respawn_restore.rs:102`).
- **Players are saved** when they leave, change domain, or the server stops, from a snapshot taken once they're detached.
- **Curse of Binding**: asked by the armour slot when taking (`inventory/slots/armor_slot.rs:73`); creative players may.
- **Effects** can have no end (-1), and keep a weaker one hidden below a stronger one; both are saved with the player.
- **Weld's screens** (`menus.rs`): slots over a container of the menu's own (given back on close) or a block's.
  The client's slots know only what they accept, not "one each" or "can't be taken".
- **Weld's data per player** (`saved.rs`): `players/data/<uuid>.weld`, per (domain, player). **A file that can't be read counts as empty,
  and is then deleted at the next save.** With SteelMC's RAM storage for players it's forgotten when they leave. The removal tool skips it.
- **Values on mobs** (`mob_data`): only on mods' own, as `weld_values` in the mob's own data (`mobs.rs:72`). **None on items**, or on
  vanilla's creatures, though both have a place the game keeps: `minecraft:custom_data` and `custom_data_nbt`.
- **Hooks see items as copies** (`Held`), and `main_hand()` of an entity is only a name.
- **Keys** (`keys.rs`): their hooks can't open a screen. The client sends only a key's held state.

### Options

**Whose slots are they?**

| | How | For | Against |
|---|---|---|---|
| S1 | Each mod its own slots, on its own screen | nothing shared | three mods, three ring slots, three keys: what Curios was made to end |
| S2 | **Agreed names every mod shares, and a mod's own beside them** | any mod's ring fits any ring slot, one screen | the agreed list is Weld's to keep |

**Chosen: S2.** The agreed names: `head`, `necklace`, `back`, `belt`, `hands`, `ring`, `feet`, `charm`, with a picture each.

**Where are the items kept?**

| | For | Against |
|---|---|---|
| P1: in SteelMC's player file, as slots 100 and up | one file, the removal tool reads it already | an `i8` number that must mean the same next year; SteelMC may refuse them any day |
| P2: **Weld's file per player**, by slot name | ours, by name | two files: a crash between the two writes can double or lose an item that just moved |

**Chosen: P2.** Neither order of writing is safe alone: putting on and taking off go opposite ways. So Weld's file, written first, holds what's worn **twice: as of the last save and as of
this one, each with a hash of the player file it goes with**; a load takes the one whose hash fits the file SteelMC read. If Weld's write fails, SteelMC's isn't done either.

**How does an effect last while a thing is worn?**

| | For | Against |
|---|---|---|
| E1: without end, ended when taken off | simple | swallows a potion of the same level, stays for good after a crash or a removed mod, gone after milk |
| E2: **15 seconds, renewed before 11 are left**, as a beacon does | nothing endless is ever saved; milk only pauses it | the client is told every four seconds |

**Chosen: E2.**

### 1. Values on items

```rust
let mined = reg.item_data::<u32>("mined");
reg.on_block_broken(move |ev| {
    if ev.tool().is("example_gems:ruby_pickaxe") {
        mined.update(ev.tool(), |n| *n.get_or_insert(0) += 1);
    }
});
```

- Kept in the item's `minecraft:custom_data`, under `weld_item` → `<mod>:<key>`, as text like every other value. It moves, saves and
  drops with the item, and stacks with different values don't stack, all by the game's rules.
- `get`, `set`, `remove`, `update`, as the other values have. `get` works on every `Held`. **Changing works on a `Held` that knows
  its place**: a player's hand (what they use, hold, mine and hit with), a slot of a menu or a block, a worn slot. Else
  nothing changes and the log says so once per mod.
- **In a hand, or worn**: one more kind of queued change (`writes::Change`), so a hook that fails or a use that's cancelled changes nothing, as with all other data, and `get`
  sees what this call, or another mod at the same event, just set. Applied when the hook returns, key by key, **if that place still has the same item**: same kind, same components but for
  `weld_item` and wear; the count doesn't matter. Order: values, then wear, then what the hook takes. So two keys, or two mods at one event, don't undo each other.
- **In a slot of a menu or a block: at once**, as every other call on those slots, which are locked for the hook (packages: in their copy). By the slot's own calls, `ctx.set_value("wand", &charge, 100)` and
  `remove_value`, as `ctx.item(..)` answers a copy. The player's hand is as in every other hook.
- **Which hooks give a place**: use of an item, block or entity, `on_used`, `on_block_broken`, a mob's use, menus and blocks that keep items, worn things. **Which only read**: `on_drops` (its tool is
  a copy from before the wear), loot, a command's argument, `on_block_break` (nothing has happened yet). A `Held` kept beyond its hook only reads.
- A stack of more than one gets it whole *(Claude's)*.
- A write that changes nothing is left out: each change to a held item starts its swing animation and the breaking of a block again.
- **Making an item that has one**: `Item::new("gems:wand").count(2).with(&charge, 100)`, taken wherever hooks take an item's name today
  (`give`, `insert`, drops, loot). `EntityView::held(Hand)` gives a `Held` with its place, so a sword
  can count kills. It's copied before the mod is entered, as names are today; `None` when it can't be known (a player found by id whose inventory is in use).
- `EntityView::wear_out(hand, n)`: takes durability, as use does (Unbreaking, and it breaks at 0).
- **At most 2 KB** each, 8 KB per item: more is refused with a line in the log, the old value stays.
- The client gets it with the item, and a creative player can change it: said in the docs.

### 2. Values on creatures

`reg.entity_data::<T>("mood")` works on every entity that's saved, with an `EntityView`. It takes the place of 9i's `mob_data`, which was never released.

- Kept in `custom_data_nbt` under `weld_entity` → `<mod>:<key>` (its own name: an item that becomes an entity hands over its custom data).
- On a player it's kept in their Weld file, beside `player_data`. **A key declared both so and as `player_data` is an error at start**: they would meet.

| Kept over | death | a change of dimension | a change of domain | becoming another kind (zombie to drowned) |
|---|---|---|---|---|
| a creature's | gone with it | yes | yes | yes, as SteelMC copies it |
| a player's | yes | yes | no: each domain its own, as `player_data` | |

### 3. Slots

```rust
reg.extra_slot("ring").count(2).register();                              // an agreed name
reg.extra_slot("socket").name("Socket").icon("example_gems:gui/socket").register();   // a mod's own: "example_gems:socket"
reg.item("ruby_ring").copy_of("minecraft:gold_nugget").stack_size(1)
    .extra_slot("ring", |w| w
        .modifier("minecraft:max_health", Change::Add, 4.0)
        .effect("minecraft:night_vision", 1)
        .on_tick(20, |ctx| ..))
    .register();
```

- **Names**: a bare name is one of the eight, or one this mod made; anything else is an error at start that says the nearest. Another mod's is
  `gems:socket`. An item that goes in an agreed slot makes it, so `reg.extra_slot("ring")` is only for more than one.
- **How many**: the largest number asked for; over 8 is an error. The server's owner can change it per slot in Weld's settings, 0 takes it away
  (at a restart). At most 27 slots in all, the largest screen.
- **Other items** go in by the tag `weld:worn/<slot>` (`<mod>:worn/<slot>` for a mod's own), a data file.
- **One item in a slot**, whatever its stack size.
- **Rules**: `.only_one()` (not two of this item), `.can_wear(|ctx| bool)`, asked on the server on every way in; the screen corrects itself
  if it says no.
- **While worn**: `.modifier(..)`, `.effect(name, level)` without sparks, `.on_tick(every, ..)`, `.on_put_on`, `.on_taken_off`,
  with a `WornContext`: the player, the slot, the item as a `Held` with its place, and what other hooks have.
  `.keeps_on_death()` keeps it. `reg.on_worn_changed(..)` hears of everyone's.
- **Two of the same**: modifiers count twice, an effect once, at the highest level worn.
- **Asking**, on an `EntityView`: `wears("example_gems:ruby_ring")`, `worn("ring") -> Vec<Worn>` (slot, number, `Held`), `worn_all()`.
- **Changing**, when the hook returns: `wear_held(hand, slot)` moves one from the hand; `wear_new(slot, item)` makes one (no room: into the
  inventory, or at their feet); `take_off(slot, n)` into the inventory, or at their feet; `remove_worn(slot, n)` destroys it.

**When hooks run**

| | `on_put_on` | `on_taken_off` | modifiers and effects |
|---|---|---|---|
| put on, taken off, swapped, by hand, screen or a mod | yes | yes | at that tick |
| joining, a change of domain or dimension, a respawn with it kept | no | no | put on afresh, before health is |
| death, dropped | | yes, with the player still there | go |
| leaving | | no | |
| its value, count or wear changed | no | no | stay |

`on_entity_death` still sees what was worn. Spectators: nothing runs and nothing can be moved. Adventure is as survival.

### 4. Getting it on

- **Right-click**: a `tail` hook on `use_item`, only when nothing else did anything (`Pass`: no hook, food, armour), and only for
  items with `.extra_slot(..)`; one by tag alone wants the screen. One goes into the first free slot; all full: it swaps with the first that isn't bound, whose
  item goes to the hand if that's empty, else the inventory, else the ground. Weld Client answers "done" for these items, so the off hand isn't used too.
- **The screen**: one menu of Weld's, `weld:worn`: the slots with their pictures, nine a row, the player's inventory below. A new kind of backing in `menus.rs`
  (own, a block's, **a player's**): nothing is given back on close, and it's valid while the store is that player's. Its slots take one each and hold what's bound:
  a flag in the bundle (format 18), so the client agrees.
- **Opened** by a small button in the inventory (Weld Client; not in the creative one *(Claude's)*) and by a key, which has no
  default *(Claude's)*. The button first closes the inventory properly, so what's on the cursor comes back, then sends `weld:worn`, answered at the player's tick.
  Mods get the same: `ctx.open_menu(..)` in a key's hook.
- **Tooltip**: "Worn as a ring:" and what it does, drawn by Weld Client under the item's own, so nothing is stored and it works on tagged items. "+4 Max Health" is the game's own
  text; the slot's name is Weld's, English unless a pack translates it.
- **Binding**: stays on, except in creative. **Vanishing**: gone at death.
- **Commands**: `/weld worn` for everyone; `/weld worn of <player>` and `/weld worn of <player> clear [slot]` with a permission (built with `of`: SteelMC's permissions go by a command's fixed words).

### 5. How it's kept and run

- **`WornStore`**, one per (domain, player): a container with every slot, in the start's order, and **leftovers** beside it: unknown items as bytes, by slot.
  With RAM storage for players it isn't forgotten when they leave.
- **Effects** are renewed when the player has none of that kind, or has one of our level or lower with 0 to 220 ticks left; never over an endless or a stronger one. Ending one
  (our level, 300 ticks or less) puts back the weaker one the game keeps hidden below it. A potion's sparks stay as they are.
- **What's applied** (which modifiers, which effects) is on the entity itself (a field in `LivingEntityBase`, as `weld_told`), so a new `Player` starts with nothing.
- **At the player's tick**: if nobody has marked the store as changed and no `on_tick` or renewal is due, nothing. Else: copy the items under the lock, let go, compare with
  what's applied, change modifiers and effects, then call hooks. No hook runs under a lock.
- **Store and inventory are always locked together**, sorted (`ContainerLockGuard::lock_all`), wherever an item moves between them.
- **Modifiers** are named `weld:<mod>/worn/<item>/<slot>/<n>` *(not saved)*. They go on before health is set: at a load in 9g-3's hook, and at the return from the End
  **before the call to `restore_all_respawn_state_from`** in `restore_respawn_state_from`, where 9g-3's lasting changes go too (a bug there today: extra health is refilled for free). Not in that function's
  head: SteelMC then adds permanent modifiers and stops the server on one that's there already.
- **Saved** as `weld:worn` in the player's Weld file: `Vec<(slot, number, item)>`.
- **A file that can't be read refuses the join**, as SteelMC does with its own, and stays where it is, so the next join is refused too until an admin moves it; only a missing one is empty. Comes first.
- **A slot that's gone** (dropped by a mod, fewer than before, taken away in the settings): given back at the first tick in that domain, into the inventory or at their feet,
  with a line in chat. Not in the load: that fills the inventory afterwards.
- *(Built, Claude's)* Where neither version's hash fits SteelMC's file (someone changed it by hand), the newest counts. The owner's setting is one per slot:
  `extra_slots.<name>` in Weld's own settings.
- *(Built, Claude's)* **Effects**: a stronger one is given over a weaker one whatever its time, as the game keeps the weaker below. The rest is as above.
- *(Built, Claude's)* **Names and numbers**: a bare name in `worn("socket")` and the like also finds a mod's own slot; numbers count from 0. `ctx.wear_out(n)` wears
  the worn item. A mod that's off, or whose `can_wear` failed, says no. A mod's `take_off` takes off what's bound too. In creative a right-click takes the item from the hand as well.
- *(Built, Claude's)* **`can_wear` on the screen** is asked at the player's next tick, before the item is worn, as no mod's code may run while the slots are locked; a no gives it
  back into the inventory. The bundle's part is `worn` (slots; items with what they do), and the screen's slots are those in order, rather than a flag on each slot of a menu.
- *(Built, Claude's)* **Tooltip**: "When worn (Ring):", or "Can be worn (Ring)" for one that does nothing by itself; no "a" or "an" to get wrong for a mod's names.

### 6. For packages

In the WIT, all in `0.1.19`: a record `extra-slot-parts` (name, count, icon), `item-builder.extra-slot(name, worn-parts)` with the modifiers, effects, rules and
numbers of the hooks; a resource `worn-context`; exports `call-worn-tick`, `call-worn-changed`, `call-can-wear`; `held-item.data`,
`set-data`; `declare-item-data`; items as a record `new-item` (name, count, values). A `Held`'s place and pending changes are on the server's side, so both forms do the same.

### 7. Bugs to prevent

| | What | Then | Prevented by |
|---|---|---|---|
| K1 | an item doubled or lost by death, respawn or a change of domain | cheating | one store per (domain, player), emptied under its lock; a test of each |
| K2 | the inventory left through the button with an item on the cursor | it's lost at a disconnect | closed properly first; test in the game |
| K3 | a modifier stays after the item is gone | stronger forever | not saved; compared over all that's worn |
| K4 | health cut, or refilled, at a join or the return from the End | hearts lost or won | modifiers before health; a test at 21 of 24 for each |
| K5 | the effect ends a potion's, or stays | a potion gone; night vision for good | E2 and its rules in §5; tests: a weaker long potion under it, a stronger one over it, an endless one, milk |
| K6 | a slot that's gone with an item in it | lost item | given back at the first tick; tests: dropped, 2 to 1, 0 in the settings |
| K7 | an unknown item (its mod left out for a while) | lost item | kept as bytes beside the slots, back when it's known and there's room, else given |
| K8 | the client's screen and the server's differ | flicker | one each and bound are in the bundle; test in the game with a stack and a cursed ring |
| K9 | a value set on an item that moved meanwhile | the wrong item changed, or doubled | the same place and item, under the lock |
| K10 | two values set in one hook, or by two mods | one is lost | applied key by key; tests |
| K11 | big values | large packets, slow saves | limits, refused with a line |
| K12 | a `.weld` file that can't be read | all worn items deleted | the join is refused, twice in a row too |
| K14 | a crash between the two files | an item lost or doubled | two versions with hashes; a test stops between the writes, both ways |
| K15 | a value set on a block's slot, whose item the hook then moves | the value lost | applied at once there |
| K13 | `on_put_on` takes off and `on_taken_off` puts on | endless | a change made by a hook is seen at the next tick |

### 8. Budgets

| What | At most |
|---|---|
| A player who wears nothing | 100 ns a tick |
| A player who wears 8 things, nothing changing or due | 200 ns a tick |
| Working out 8 things anew | 10 µs |

### 9. Data lifecycle

| What's stored | In | A mod removed | A slot dropped | Renamed (`migrate_rename`) | An older Weld |
|---|---|---|---|---|---|
| Worn items | the player's Weld file, `weld:worn` | its items go, as in a chest | given back | an item's as everywhere; a slot isn't renamed: its items are given back | keeps the entry, writes it back |
| Item values | the item's custom data | go | | the key isn't renamed | stay in the item |
| Creature values | the entity's custom data | go | | the same | stay, not found |

**The removal tool** needs three things: a kind of file more (`FileKind::WeldPlayer`: scan, convert, verify); the **ids of mods that keep
values** in the content list (only those, or every mod left out would ask what to do), used when the whole mod is gone; and one rule in the walker that takes `weld_item`/`weld_entity` → `<mod>:…` out of stacks and entities everywhere (ender chests, shulker boxes, vehicles, pearls), and
the emptied compounds and component with them, so items stack again. For entities that's a field the walker doesn't read today (`custom_data_nbt`), and `weld_values` in chunks not loaded since.

### 10. Not in 9k

- Seeing a worn thing on the body: a step of its own in Weld Client (question 3). Elytra in a `back` slot (`later.md`).
- Slots for creatures; slots gained while playing (a belt with more); vanilla's totem and the like working from a slot.
- Curios' and Trinkets' own tags: they name items of mods that aren't there.

### 11. Steps

1. **9k-1 Values on items**, `Item::new`, `held`, `wear_out`, and removal by mod id.
2. **9k-2 Values on creatures**.
3. **9k-3 Slots, only kept**: unreadable files, the store, saving, death, giving back, removal, the commands. No item lost or doubled, tested alone.
4. **9k-4 What worn things do**: modifiers, effects, hooks, rules, right-click.
5. **9k-5 The screen**: menu, button, key, tooltip. Example Gems: a ruby ring (two hearts), and the ruby pickaxe counts what it mined.

### Open questions *(answered by Claude for now)*

1. Eight agreed slot names, others per mod? *Yes.*
2. The screen's key has no default, as the button is always there? *Yes.*
3. Drawing worn things on the body: later? *After 9l, if Sjims wants it.*
4. A right-click swaps when all slots are full, as armour does? *Yes.*
5. What a player wears drops at death with the rest, unless the mod says otherwise? *Yes.*

### Review rounds

*Built 2026-12-24, all five steps; not yet seen by Sjims.* Measured: 87 ns with nothing worn, 84 ns with two rings (the slots Example Gems has), 4.1 µs worked out anew.

**Round 1** (two fresh reviewers: facts, and the API): 30 findings, all but a few folded in. The largest: worn things stopped working after a respawn; endless effects swallowed potions; a file
unreadable for a moment would have deleted what's worn; two values set in one hook lost one; `mob_data`'s old values were forgotten; removal was much smaller on paper than in the code.

**Round 2** (one fresh reviewer): ten findings, all folded in. The largest: writing Weld's file first still loses what's taken off; a value on a block's slot was lost when the hook moved the item; values were
refused after ordinary wear; the planned hook for the End would have stopped the server.
