# 9m. What the list still lacks: bags, things seen on the body, signs, vanilla blocks that keep

**Draft 2** (after a review by a fresh reader, who found two ways to double items in draft 1). The mod list went through again after 9l (`step9l.md`, "The list again"); what's left that isn't blocked by SteelMC, the most wanted first. Decided by
Claude while Sjims is on holiday, marked *(Claude's)*; nothing here is released, so all of it can still change. Files are in `mods/steel/weld_api/src`.

| | What | Which mods |
|---|---|---|
| **I** | an item that holds an inventory | Traveler's Backpack, Sophisticated Core, Tom's Storage's terminals, every "pouch" |
| **L** | worn and carried things drawn on the body | Artifacts, Elytra Slot, Curios' and Trinkets' users, Carry On, backpacks |
| **G** | signs of a wood | Biomes O' Plenty, BetterEnd, every wood mod |
| **V** | a vanilla block that keeps a mod's screen | Visual Workbench, Easy Anvils |
| | player animations | Better Combat, playerAnimator: a step of its own, after these |

Boats are **blocked**: SteelMC has no boats at all.

## 1. I: an item that holds an inventory

```rust
let pouch = reg.menu("ruby_pouch").slots("items", 8, 18, 9, 1).player_inventory(8, 50).shift_click("items", "player", Fill::Forward)
    .shift_click("player", "items", Fill::Forward).register();

reg.item("ruby_pouch").copy_of("minecraft:bundle").keeps(pouch).register();   // a right-click opens it
```

- `.keeps(menu)` is the word blocks have (9f), and means the same: the screen's slots and bars belong to the item. Its stack size becomes 1.
- **A block that keeps its items when broken** (the Ruby Crate) gets `.opens_in_hand()`: its item opens with a right-click in the air, and is placed on a block as
  before. What's in it is the same either way: a backpack that can be put down.
- `player.open_held(hand)`, and `player.open_worn("back")` for one worn in an extra slot: from a key, a command, anything. Both when the hook returns.
- One that's also worn (`extra_slot`) opens with a right-click and is put on by a **sneaking** right-click.
- `on_button` and `ctx.data(..)` work as in a block's screen. There's no `on_tick`: a refusal that says so. An item in a bag does nothing by itself.
- `held.kept()`: what's in it, slot by slot, to read: `Vec<(String, Held)>`. `player.stow(item)`: gives an item to the first bag they carry or wear that takes it, else to
  the player: a magnet, a miner's pouch.
- Bags don't go into bags, shulker boxes or crates, and those not into bags (`fits_inside_container_items`), so nothing nests.

**Where it's kept**: on the stack, as a crate's item keeps it (`kept.rs` `contents`): `minecraft:container`, which vanilla's tooltip lists, with the slots' names and the
numbers under `weld:kept` in the custom data. So the removal tool, `migrate` and saves know it already, and the two forms of a crate are one.

**While it's open** the stack is what counts, and the screen only a view of it (`kept/bag.rs`). The screen's slots are a container of its own that always says the same as the
stack in the bag's place:

1. The screen remembers *where* the bag is (an inventory slot, an extra slot) and the stack as it last read or wrote it.
2. Before a click (`still_valid`), a hook and every tick the stack is looked at. Someone changed it since (a magnet mod, a command, another bag of that kind put there): it's
   read again. No such bag there: the click is refused and the screen closes.
3. After a click (`slots_changed`) **and after a hook** the slots and numbers are written to it, under the very locks that saw the change, before anything else the hook asked for
   is done.
4. No click both changes the slots and moves the bag: a bag isn't accepted by a bag's slots, for clicks and hooks alike (`may_nest`). If it ever happens it's an error in the log.
5. Closing takes nothing out and gives nothing back.
6. The bag is found and read once the screen before it has closed: a button press waiting there may still take something out.
7. Only `minecraft:container`, `weld:kept` and the stack size are written; the item's name and values stay. Emptied, those three go, so empty crates stack again.

So it needs no mark on the stack: of two bags that are the same, either is what the screen shows. A bag that's thrown, dropped at death, taken by a command or put in a chest
while its screen is open closes it, with everything in it.

**In Creative** a player's game may send any stack for a slot (vanilla's), a copy of a bag with what's in it too, as for shulker boxes.

**Players' games** get the changed stack after each click, as for any slot. The hand doesn't bob for it while a screen is open.

## 2. L: seen on the body

What a player wears in an extra slot, or carries (9l-5), is only known to their own game today. Everyone around has to know: `weld:worn_by`, a player and what they wear, sent
to those who track them, and when it changes; only of items that are drawn, by slot place and item, without their values (nobody can read what's in a backpack).

```rust
reg.item("ruby_wings")..extra_slot("back", |w| w.glides().drawn_as_wings("ruby_wings"))   // textures/entity/equipment/wings/ruby_wings.png, as an elytra
reg.item("ruby_pouch")..extra_slot("back", |w| w.drawn_on(BodyPart::Torso, 0.0, -0.35, -0.2)) // the item's own model, there
```

- `.drawn_on(part, right, up, forward)` with `.drawn_scale(0.6)` and `.drawn_turned(x, y, z)` for the last one: the item's model fixed to the head, torso, an arm or a leg, in
  blocks from its joint, half its size unless said. Rings and charms need nothing: without a word an item isn't drawn.
- `.drawn_as_wings(picture)`: vanilla's elytra with that picture, folded and spread as it does; a cape makes way for them.
- What's **carried** is drawn in front of the chest with both arms forward, by itself: a block as its item, a creature as one of its kind, shrunk to fit.
- Sent (`seen.rs`) when what's drawn changes, and when someone starts to see the player, also if they have nothing on: that game may remember them as they were.
- Not drawn: a carried block's state (a lit furnace is a furnace), a carried creature's colour, and nothing on your own arm in first person.
- An armour stand, a mob: not made; only players have extra slots.

## 3. G: signs

`reg.wood(..)` adds `<wood>_sign`, `<wood>_wall_sign`, `<wood>_hanging_sign` and `<wood>_wall_hanging_sign` with their two items, and any set has them with `.sign()` and
`.hanging_sign()` (*Claude's*: instead of a `reg.sign("ruby")` of its own, as a set makes the recipes, drops and models too). A sign can't be copied by `reg.block(..)`: its name, item and
wall half go together.

- **Text** is vanilla's block entity. Its types have a fixed list of blocks and SteelMC panics on any other, so its check is woven (`steel_registry::weld::is_sign`), for `sign` and
  `hanging_sign`, and the same in Weld Client (`Signs`). SteelMC looks at the names (`_wall_hanging_sign`), so they aren't the mod's to choose.
- **Looks**: since 26.3 signs are ordinary block models, not `textures/entity/signs/`: `textures/block/<wood>_sign.png` and `<wood>_hanging_sign.png` as vanilla's (32 by 32). The editing
  screen has a picture by wood, for which each wood has its own type in Weld Client; without one of the mod's it's the copied wood's.
- **Two in one**: the one on a wall drops the other's item, and is that item to who picks it. `.without(Piece::Sign)` leaves both out.
- With the mod gone they're unknown blocks as any other; the text goes with the block when the removal is answered.

## 4. V: a vanilla block that keeps

`reg.keep_in("minecraft:bookshelf", menu)` (*Claude's* name: `vanilla_block` already looks one up): every bookshelf keeps that screen's slots and bars, and using it opens the screen.
Everything else stays vanilla's: its drops (with what's in it), its sounds, what else it does. A crafting table given one no longer opens its own screen.

- **Refused**, each with its reason: a block with a block entity of its own (so not the enchanting table), one in two parts (doors, tall flowers), one without an item, and one another mod keeps something in.
- **Made when it's used**, or placed: blocks that stood there before cost nothing until then, and loading a chunk doesn't look for them. Blocks the land is made of can be asked for, but each one the world
  generates then has a block entity; the call's documentation says so.
- **Pistons** leave it, as SteelMC does any block with a block entity. Weld Client is told (`vanilla_kept`, format 20), and that a click on it is the server's.
- **With its mod gone** SteelMC would throw what's in it away at the chunk's next save, as it knows both the block and `weld:block`. So the content list names such blocks by mod (`kept_in`), and the start
  stops and asks as for a block that stopped keeping things: after a yes the items go and the bookshelf stays. A chunk that still holds some counts as unknown content, so it stays on disk. When another
  mod keeps something in the same block by then, that mod's screen takes over the slots with the same names.
- Not in this step: `on_block_tick`, slots without a screen and shown items for a vanilla block. A screen's buttons work.

## 5. Bugs to expect

| # | Bug | Guard |
|---|---|---|
| N1 | Two bags from one, or its items twice | the rules of §1; a test that does thousands of random clicks, moves, presses and magnets with two bags alike and counts after each |
| N2 | A bag opened twice (two screens of one stack) | one menu per player, and each is a view of the stack |
| N3 | A click between the bag's move and the next tick | `still_valid` is asked before each click, not only each tick |
| N4 | A bag inside itself, or in another through a hook (`put_held`) | bags' layouts are ones that `hold`, and their items say they don't fit inside |
| N5 | Stacks of two crates, one opened | only one at a time opens; the player is told to take one |
| N6 | A menu without the player's inventory: a number key still swaps with it | the inventory and the bag's place are always among the menu's locks |
| N7 | A slot dropped by a mod's update | kept on the stack under its name, given back to the player at the next opening; `stow` leaves such a bag alone |
| N8 | Others can read a backpack's contents | §2 sends an item without its values |
| N9 | A press waiting in the screen before it changes the bag after it was read | rule 6 |
| N10 | A worn bag "comes off and goes on" at every change | `values::same` leaves out what a bag holds |

## 6. Steps

1. **9m-1 Bags**. 2. **9m-2 Seen on the body.** 3. **9m-3 Signs.** 4. **9m-4 Vanilla blocks that keep.**

Each: both forms, tests, an example in Example Gems, docs, commit.
