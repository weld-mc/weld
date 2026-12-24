# For Sjims: what to test after the holiday

In order; each is a few minutes on the test server. Weld is on the branch `holiday`; nothing is merged or released.
Weld Client: `weld-client/build/libs/weld-client-0.1.15.jar` (branch `holiday` there too).

| # | Step | Try | Should happen |
|---|---|---|---|
| 1 | 9f-2 | Put rubies in the Ruby Polisher, press Polish, close the screen, wait 5 seconds, open it | One polished ruby; it worked while closed |
| 2 | 9f-2 | Press Polish and take the ruby out halfway | The bar goes back to empty, no polished ruby |
| 3 | 9f-2 | Two players look at the same polisher | Same items and bar for both, normal speed |
| 4 | 9f-2 | A comparator beside a polisher with items | It gives a signal, stronger with more in it |
| 5 | 9f-3 | Tests 1 to 4 with Example Gems as a package (`WELD_PACKAGE_INSTEAD`) | The same |
| 6 | 9f-4 | Craft a Ruby Crate (a ruby in the middle of eight planks), place it, shift-click things in and out | Works as a chest; no items flicker back |
| 7 | 9f-4 | Break a full crate, look at the item's tooltip, place it again | One item that lists what's in it; everything is back, also after breaking it in creative |
| 8 | 9f-4 | Put a crate or a shulker box in a crate, and a crate in a shulker box | Refused, both by clicking and by shift-click |
| 9 | 9f-4 | Put rubies in a crate right beside a Ruby Polisher | The polisher takes one a second, up to 16; it still polishes one per press |
| 10 | 9f-4 | Keep the polisher's screen open while a ruby finishes | The sparkle over the output is back |
| 11 | 9f-5 | Name a Ruby Polisher on an anvil, place it, break it | It drops with its name (a loot file with `copy_components`) |
| 12 | 9f-6 | Put rubies in the polisher and close it, watch it finish; look from the side and from far away | The ruby lies on top at the left, the polished one at the right, lit as the air above; both go when you take them out |
| 13 | 9f-6 | Break the polisher, place a new one, rejoin | No ruby left floating; after rejoining the shown ones are there |
| 14 | 9g-1 | Polish a ruby and listen, then walk away | A soft hum while it works, from the polisher, quieter further off; with subtitles on: "Polisher hums" |
| 15 | 9g-1 | Walk on Ruby Blocks, then break and place one | Each step chimes (two sounds in turn, at random); breaking and placing sound like amethyst |
| 16 | 9g-2 | Watch the polisher while it works | Small red sparkles rise from its top and fade, bright also at night |
| 17 | 9g-2 | Set Particles to Minimal in the video settings | Fewer or no sparkles; nothing else changes |
| 18 | 9g-3 | Hold a Ruby Charm in the off hand, and look at its tooltip; type `/gems luck`; put it away | Two more hearts and luck 2 with it, both gone without it; the tooltip names both |
| 19 | 9g-3 | `/gems hearts 1500`, rejoin, die, then `/gems hearts 0` | Very many hearts that stay after rejoining and after dying; back to ten at the end |
| 20 | 9g-3 | Mine ruby ore with and without the charm | More rubies with it |
| 21 | 9g-4 | Use a Polished Ruby near ruby ore and walk around; open the inventory | For 30 seconds a line above the hotbar with the distance to the nearest ore, sparkles, and Ruby Sight in the inventory with its picture (an eye with a ruby); `/gems luck` is 1 more |
| 22 | 9g-4 | Use one, then drink milk; use one and let it run out; use one and rejoin | Each end says "Your ruby sight fades" once; after rejoining it just goes on |
| 23 | 9g-4 | Take the four Ruby Sight items from the creative inventory (search "ruby sight") and drink, throw and shoot them | "Potion of Ruby Sight", "Splash ..", "Lingering ..", "Arrow of ..", ruby red; the tooltip shows the time and +1 Gem Luck; each gives the effect |
| 24 | 9g-5 | Enchant a few pickaxes at an enchanting table, or `/enchant @s example_gems:gem_finder 3` with one in hand; mine ruby ore | "Gem Finder" with its level in the tooltip; one more ruby per level. It doesn't go on a sword, nor together with Silk Touch |
| 25 | 9g-5 | In survival, stand on a Ruby Polisher until you die | It hurts through armour, about twice a second; the death message is "<you> was polished to nothing" |
| 26 | 9g-6 | Craft an iron helmet, chestplate, leggings or boots with a ruby (anywhere in the grid), look at the tooltip, wear it | Tooltip: "Bolt Armor Trim" and "Ruby Material"; on you the trim is ruby red (the item's icon stays plain) |
| 27 | 9g-6 | Take the Ruby Disc from the creative inventory, play it in a jukebox, let it end; look at its tooltip | A slow tune of about 24 seconds; "Now Playing: Ruby Tune"; the tooltip says "Ruby Tune" |
| 28 | 9g-6 | Craft a white banner with a ruby, place it | A red gem on it; the tooltip says "Red Gem" |
| 29 | 9h-1 | Fly to land nobody has been to (or `/tp` 5000 blocks away) and look for ruby ore between y -48 and 32, in spectator | About six small veins in each chunk, most around y -8; in deepslate too. None in chunks made before |
| 30 | 9h-2 | `/gems treasure` a few times | Rubies, gold, bread and now and then an enchanted book, an enchanted worn pickaxe or a polished ruby at your feet |
| 31 | 9h-2 | `/summon minecraft:blaze` and kill some, best with a Looting sword (SteelMC has no zombies yet); open a new village weaponsmith's chest | A ruby from about one blaze in twenty (one in five with Looting 3); one to three rubies in every second chest, with vanilla's own loot |
| 32 | 9h-3 | `/locate structure example_gems:ruby_shrine`, go there (on the test world it's at -1088 -1024) | A stone brick floor level with the ground, four pillars with lanterns, a ruby block on a pedestal, and a chest with rubies and other loot |
| 33 | 9h-3 | `/locate structure minecraft:village_plains`, look round a few new villages | More than half of them have an open stall with a red roof, a ruby polisher that works, a ruby block and a barrel with loot, its step at the street |
| 34 | 9h-4 | Pick up or take a ruby, then open the advancements (L) | The message "First Ruby" at the top right and in chat, a line about the off hand from the mod, and a new tab with the mod's advancements |
| 35 | 9h-4 | Go into the ruby shrine of row 32 (inside, between the pillars) and wait a second | "Shrine Finder", 30 experience and three ruby candies |
| 36 | 9h-4 | Mine ten ruby ore (placed ones count too) | "Ruby Miner" at the tenth. If you had ten already, at the next one |
| 37 | 9h-5 | Eat a ruby candy; craft a ruby pickaxe (also with shift) | "Sweet Tooth"; "Sharper Than Iron" |
| 38 | 9i-1 | With Weld Client 0.1.15: take the Ruby Golem's egg from the Example Gems tab and use it on the ground; also `/summon example_gems:ruby_golem` | A ruby golem that strolls about and looks at you, named "Ruby Golem" when it kills you |
| 39 | 9i-1 | `/summon minecraft:blaze` near it (SteelMC has no zombies yet); then hit it in survival | It goes for the blaze, then you: about four hearts a hit without armor |
| 40 | 9i-1 | Kill one | 1 to 3 rubies and a little experience, with an iron golem's sounds |
| 41 | 9i-1 | Leave, have the server restarted, come back | The golems are where they were, hurt ones still hurt |
| 42 | 9i-2 | Look at a golem from all sides, and walk round it | Dark stone with red crystals, a tilted diamond on its chest; its head follows you. |
| 43 | 9i-3 | Watch the golem walk; let it fight a blaze or you | Legs and arms swing in step, no sliding; it lifts both arms and slams them down with each hit |
| 44 | 9i-3 | Hit the golem, then kill it | It shivers at each hit, a moment only; it falls over on its face and is gone after a second |
| 45 | 9i-4 | Hit a golem (in survival), then right-click it holding rubies | One ruby gone, a repair sound, it looks at you, and it takes more hits again. A whole golem takes no ruby |
| 46 | 9i-4 | Hit a golem and run about 20 blocks, out of its sight, until it gives up | It walks back to where it was made |
| 47 | 9i-6 | Fly over mountains nobody has been to | A ruby golem stands about here and there (about two in 100 chunks) |
| 48 | 9i-7 | Two ruby beetles from the egg, hold a ruby near them, then feed both | They follow you; hearts, then a small beetle beside them |
| 49 | 9i-7 | Feed the small one with apples, and use an apple on a grown one twice | It grows sooner; the second apple isn't eaten by the beetle |
| 50 | 9j-1 | `/weld locate biome example_gems:ruby_grove`, `/tp` there (land nobody has been to) | A forest with dark pink grass and leaves, a pink sky and pink fog; F3 says `example_gems:ruby_grove`; many cows |
| 51 | 9j-1 | Walk out of the grove on all sides | The colours change softly; an uneven border, no straight lines or cliffs |
| 52 | 9j-3 | Dig in the grove; look at the bottom of a pond there | Packed mud under the grass, red sand under water |
| 53 | 9j-2 | `/weld locate biome example_gems:ruby_caves`, go there in spectator | Dripstone caves with red water and dark red fog, tuff where stone was, and ruby ore everywhere |
| 54 | 9j-4 | `/weld go example_gems:ruby_depths` | A short "loading", then a land of groves and dark forests under a dark red sky, always night, monsters about, granite where stone was |
| 55 | 9j-4 | There: dig down or go to its caves in spectator | Ruby caves in more than half of them |
| 56 | 9j-4 | There: put a block down, `/weld go minecraft:overworld`, restart the server, go back | The block is still there; the overworld is as it was |
| 57 | 9j-4 | Disconnect in Ruby Depths and join again | You're where you left, in Ruby Depths |
| 58 | 9j-6 | Build a Nether portal's frame of ruby blocks, right-click its inside with a ruby | A chime, and a red swirl fills it; the ruby stays |
| 59 | 9j-6 | Break one block of the frame, mend it, light it again | The swirl goes at once, and comes back |
| 60 | 9j-6 | Stand in it (4 seconds; at once in Creative) | You're in Ruby Depths, in a portal of ruby blocks, with "It is always night in the Ruby Depths." in the chat |
| 61 | 9j-6 | Step out, and in again | You're back at the portal you built, not at a new one |
| 62 | 9j-6 | Light an obsidian frame with flint and steel | The Nether's portal, as ever |
| 63 | 9k-1 | Mine a few blocks with a Ruby Pickaxe, right-click the air with it, drop it and pick it up, do it again | "This pickaxe has mined 5 blocks."; the count goes on, and another pickaxe has its own |
| 64 | 9k-3 | Type `/weld worn` | Two ring slots and a charm slot, with what's in them |
| 65 | 9k-4 | Craft a Ruby Ring (a ruby over three gold nuggets) and look at its tooltip; right-click with it in the hand; then with a second and a third | "When worn (Ring): +4 Max Health"; two hearts more each time; the third swaps with the first, which is back in the hand |
| 66 | 9k-5 | Open the inventory in survival and click the small ring button at your picture, also with an item on the cursor | A screen "Extra slots" with pictures in the empty slots; what was on the cursor is in the inventory |
| 67 | 9k-5 | Click and shift-click rings in and out, put a stack of something else in, and a Ruby Charm in the charm slot | Only rings and charms go in, one each, without items flickering back; hearts come and go at once |
| 68 | 9k-5 | Options, Controls, Inventory: give "Extra slots" a key and press it in the game; restart Minecraft | The same screen opens; the key is still set after the restart |
| 69 | 9k-4 | With full hearts and two rings on: leave and join; go to the End and back; die, with and without `keepInventory` | Hearts are as they were (no less, and not filled up); at death the rings drop with the rest, or stay on with `keepInventory` |
| 70 | 9k-4 | `/give` yourself a ring with Curse of Binding, put it on, try to take it off | It stays, except in Creative |
| 71 | 9l-1 | Make a ruby door from six rubies and put it down; open it, press a button beside it, break the top half | It opens and shuts by hand and by redstone, with amethyst sounds, and drops one door |
| 72 | 9l-1 | Put a ruby bloom on grass, then try it on stone | It stands on grass, not on stone; breaking the grass drops it |
| 73 | 9l-2 | Put down a ruby chair (planks and a ruby) and click it with white, red and blue wool; put a few beside each other from different sides | It faces you, a cushion of that colour lies on it; you can stand on the seat |
| 74 | 9l-2 | Put down a ruby lamp post, also under water and under a low ceiling; break its top, then one by the block under it | Two blocks high, lit at the top, nothing where it doesn't fit; it goes as a whole and drops once |
| 75 | 9l-2 | Put ruby rails in a line and round a corner, beside an oak fence; break one | They join each other and the fence as fences do, and let go again |
| 76 | 9l-3 | Right-click a ruby chair with an empty hand; look around; sneak. Sit again and have the chair broken, or leave and come back while sitting | You sit facing out of it; sneaking puts you beside it; so does breaking it; back in the game you still sit |
| 77 | 9l-3 | Right-click a ruby bedroll by day, then at night, then at night with a zombie near | "You can sleep only at night"; you lie on it and the night passes; "monsters nearby". Your spawn point stays where it was |
| 78 | 9l-4 | In the creative tab: build with ruby bricks, their stairs (round a corner), slab (two on each other) and wall | Each looks and fits as stone bricks' do |
| 79 | 9l-4 | Put a gemwood log, lying; right-click it with an axe. Craft planks from it, then stairs, a door and a fence from the planks | Stripped, still lying, with the sound; 4 planks; the recipes are as oak's |
| 80 | 9l-4 | Gemwood door, trapdoor, gate, button, pressure plate; a gemwood fence beside an oak one | They open, press and join as oak's |
| 81 | 9l-4 | Plant a gemwood sapling on grass, bone meal it till it grows; chop a leaf, shear one | A red tree with gem-dotted bark; sometimes a sapling or sticks; the leaf itself with shears. Leaves far from a log go by themselves |
| 82 | 9l-5 | Ruby staff (a ruby on a blaze rod): look at a mob up to 24 blocks away and use it; at a block; sneaking | The mob flies off burning; a blast that breaks nothing; it tells biome, day, light and creatures. It takes a ruby, not in Creative |
| 83 | 9l-5 | Ruby compass: use it; right away again; sneaking | "The compass turns...", then where the nearest village is (`/locate structure #minecraft:village` says the same); "still turning"; the nearest ocean |
| 84 | 9l-5 | Ruby gloves: on a chest with things in it, then on a block; on a cow | The chest is gone, nothing drops; it stands there with all in it, facing you. The cow too |
| 85 | 9l-5 | Carry a chest, leave, join again, put it down; carry one and die | It comes along; it stands near where you died |
| 86 | 9l-6 | Build a stone wall with one ruby block in it, set off TNT beside it | The ruby block and the blocks touching it stand; the rest goes as always |
| 87 | 9l-6 | Push a ruby block with a piston; pull one with a sticky piston; then a stone block | The ruby block stays where it is (the piston doesn't come out; a sticky one's arm comes back alone); the stone moves |
| 88 | 9l-6 | Craft a ruby block, one, then several with shift | A little experience for each |
| 89 | 9l-7 | Put quartz blocks and rubies in the Ruby Polisher, then dirt; also with a hopper on top | Rubies and quartz blocks go in and come out polished (quartz as smooth quartz); dirt stays out, by hand, shift-click and hopper |
| 90 | 9l-7 | Craft Ruby Seeds (ruby + wheat seeds), plant them on farmland and on grass, use bone meal | They only go on farmland; the sprouts grow in four pictures; ripe ones give a ruby and one or two seeds, younger ones one seed |
| 91 | 9l-7 | Middle-click a sprout; take the farmland away under it | You get Ruby Seeds; the sprout breaks |
| 92 | 9l-8 | Craft ruby tools and armour as you would diamond ones; look at the tooltips | The sword says 8 attack damage; armour has toughness 3; the shovel also digs hay and leaves fast |
| 93 | 9l-8 | Put the ruby armour on, look at yourself (F5); enchant a piece; repair one with a ruby in an anvil | It is seen on you, red; the enchantments are those vanilla's would get; rubies repair it, diamonds don't |
| 94 | 9l-8 | Craft a Ruby Pie (pumpkin pie, ruby, bowl) and eat it with a full stomach | It goes down in a second, heals for five seconds and leaves a bowl |
| 95 | 9l-9 | Craft Ruby Darts (ruby, stick, feather, corner to corner) and throw some at a pig and at the ground | They look like darts in the air, take two hearts, make who is hit glow, and sparkle where they land |
| 96 | 9l-9 | Craft Ruby Wings, right-click to put them on (back slot), jump off something high and jump again in the air | You glide as with an elytra; their durability goes down by one a second |
| 97 | 9l-9 | Click a ruby golem with an empty hand, walk about with it, up a hill, then sneak | You sit on its shoulders and steer it; it climbs whole blocks; you get off beside it |
| 98 | 9l-9 | Click a grown ruby beetle, look up and walk, hold the jump key, then land from high up | It flies where you look and up with jump; the landing hurts neither of you |
| 99 | 9l-9 | Hit a ruby golem and keep more than five blocks away from it | Now and then it throws a ruby dart at you |
| 100 | 9m-1 | craft a Ruby Pouch (leather, string, a ruby), hold it and right-click; put things in, close, throw it, pick it up, open it | everything is still in it; its tooltip lists it |
| 101 | 9m-1 | with the pouch open: pick up the pouch itself, press number keys over its slots, press F, throw it (Q) | it never goes into itself; once it left its place the screen closes, nothing doubled or lost |
| 102 | 9m-1 | sneak and right-click with the pouch, then press O | it's on your back; O opens it there |
| 103 | 9m-1 | right-click in the air with a Ruby Crate, put things in, then place it | the same things are in the placed crate |
| 104 | 9m-2 | Put the Ruby Wings in the back slot, press F5 twice, then jump off something and jump again in the air | Red wings, folded; they spread while you glide |
| 105 | 9m-2 | Wear the Ruby Pouch instead (sneak and right-click) and look at your back; take it off | The pouch is on your back, then it's gone |
| 106 | 9m-2 | Carry a chest, then a pig, with F5 on (as in the carrying tests above) | It's before your chest with both arms around it, until you put it down |
| 107 | 9m-2 | With a second player, if there is one: 104 to 106 again, also walking far away and back | They see the same |
| 108 | 9m-3 | Craft gemwood signs (gemwood planks, a stick) and hanging signs (stripped gemwood logs, chains); put them on the ground, on a wall, under a block, and beside a block | Red signs in the way of the oak ones; the editing screen shows a red sign too |
| 109 | 9m-3 | Write on one, dye it, use glow ink and then wax on it; leave and come back | The text stays as you made it; a waxed one can't be changed |
| 110 | 9m-3 | Break each, also by taking the block it's on away | It drops the sign it was put up with |
| 111 | 9m-4 | Use a bookshelf, one you place and one in a village or stronghold; put books in it, and try a stone; put a hopper under it; break it | A screen with nine slots that only takes books; the hopper empties it; broken, it drops what vanilla's does and the books in it |
| 112 | 9m-4 | Push a bookshelf with a piston | It doesn't move, and isn't drawn anywhere else |
| 113 | 10-1 | Start the server twice with a package in `mods/`; then delete the `weld-cache/` folder beside it and start again | The second start is quicker; without the folder it takes as long as the first time, and works |
| 114 | 10-2 | Play with packages as before: rubies grow, the polisher works, `/ruby` commands | Nothing is different |

## Decided by Claude meanwhile (easy to change)

- A mod's biome has all of the copied biome's tags. Two mods wanting the same place: the biome first in the alphabet has it. In caves,
  `in_caves` goes before `instead_of`.
- A dimension's sky and fog colours win over its biomes' own. It can't be always day or night on the Nether's land. A mod's world is only in the
  default domain unless `worlds.toml` lists it.
- A biome has no caves of its own (it would make every chunk of the world slower to make).

- Example Gems' polisher polishes one ruby per press, as the design has it.
- A crate whose mod dropped some of its slots lets the items of those slots fall out loose when it's broken; it doesn't
  hide them in the item.
- The hooks' calls take a whole grid by its name as well as one slot, and `ctx.send_to_viewers(..)` was added (neither
  was in the design).
- A loot file can't copy the items of a block that drops them beside it anyway (that would double them); only its name.
- Items are shown where they rest on a point the mod gives; with `require_companion = false` nothing is shown (it would
  disconnect players without Weld Client).
- When a mod goes, an item that used its sound in `consumable`, `equippable` and the like goes back to vanilla's sound for
  that; the rest of the item's setting stays.
- A mod's trim, song or banner pattern can't replace vanilla's (it would only half work), and a song Weld makes gives a
  comparator signal of 15.
- `set_components` in loot tables was added, as `set_enchantments`, `set_potion` and the others can all be written with it.
- An enchantment's code runs from the events a mod already has, for players only, and hits by hand only (step9g.md, "As
  built: 9g-5").
- An ore is in all overworld biomes unless the mod says otherwise. A mod without code can't add its ore to biomes yet
  (step9h.md, question 1).
- `change_loot` takes a `Loot` to give, with `Loot::current()` for what the table gives now, not a function; and there's only
  `drop_loot`, no way to roll a table without dropping it.
- Vanilla's chests that SteelMC leaves empty stay empty for now (step9h.md, question 4: I'd have Weld fill them).
- A building without `.in_biomes(..)` is in all of the overworld; `.every(24)` has at least 6 chunks between two. If a mod
  takes out every structure of a set, the set is gone.
- Only jigsaw structures can be written as files; vanilla's buildings made in code (a mansion, a monument) can't be copied or changed,
  only taken out or used in another set.
- A loot file that uses a treasure map, a frog's, slime's or raider's kind, an item modifier file, or the time or weather is
  refused at start, naming the part.
- Advancements: only mods' files are earned by playing, vanilla's own stay as SteelMC has them (a mod can replace one by a file of
  its own). A trigger SteelMC has nothing for is refused at start; the mod gives such an advancement in code.
- A removed mod's advancement progress stays in the players' files, in case it comes back.
- A block's own `move_items` doesn't wake it, so `sleep_for(20)` really is "once a second".
- Mobs: a click on a mob with `on_use` never also uses what's in the hand, even when the mod did nothing with it. `look_at` lasts two seconds, a
  `walk_to` half a minute at most.
- When a removed mod's mob was what a player rode, and somebody else rode it too, the player sits on that one afterwards (it had
  nowhere else to be saved).
- A mob with `.in_new_chunks(..)` alone comes with new land only; without both numbers, up to 4 near a player. Two mods' mobs don't share a
  limit: each has its own.
- A young animal is the grown one's model at half its size; a model of its own for the young can come later.
