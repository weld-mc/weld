<p align="center"><img src="assets/logo/weld-wordmark.svg" alt="Weld" height="72"></p>

<p align="center"><b>Mods for fast Rust Minecraft servers.</b></p>

<p align="center">
  <b>🎮 I play</b> (you're here) &nbsp;·&nbsp; <a href="MODDING.md"><b>🔧 I make mods →</b></a>
</p>

Weld brings mods to Minecraft servers written in Rust, starting with [SteelMC](https://github.com/Steel-Foundation/SteelMC).
Rust servers are built for speed, but until now they couldn't run mods. With Weld they can: new blocks, items,
screens, recipes and gameplay, on a server built to run fast. You join from your normal Minecraft (Java Edition)
with one small mod, Weld Client, which fetches each server's content (its blocks, items and textures) when you join.

> **Status: early and not released yet.** Weld is in active development on SteelMC, which is itself still early.
> It's ready to try, not yet to run your survival world on.

## Why Weld?

Modded Minecraft servers run on Java, and they slow down as players and mods pile up: ticks stretch, mobs stutter,
blocks take a moment to break. Most of the game itself runs on one CPU core, however many the machine has.

A new generation of servers is written in Rust instead, built from the start to spread the work over every core
and use less memory. The catch: they couldn't run mods, so they were only an option for vanilla play.

Weld is the missing piece. It lets mods change anything in those servers, the way Fabric does for Java, while the
mods stay as fast as the server's own code. The goal: the modpacks you like, on a server that keeps up.

## What mods can do today

- ✅ New blocks and items, with their own textures, models and names
- ✅ Recipes, tags and loot tables (blocks, chests, mobs, fishing) in the same files Fabric mods use
- ✅ Ores, trees and other things the world generates, without moving what vanilla puts there
- ✅ Buildings of their own, and new houses in vanilla's villages
- ✅ Advancements of their own, earned by playing or given in code
- ✅ Their own screens, HUD elements and key bindings (with Weld Client)
- ✅ Gameplay: reacting to breaking, placing, using, damage, death, chat, respawning and more
- ✅ Saving their own data per player, world, chunk and block
- ✅ Commands and permissions of their own
- ✅ Settings in one tidy file per mod, changed while the server runs with `/weld config` or `/reload`
- ✅ Safe removal: take a mod out, and Weld offers to clean its blocks and items out of your world, with a backup
- ✅ Sandboxed mods: a mod that breaks can't corrupt the server; it saves and stops cleanly, or only that mod is
  switched off, as the owner chooses
- ⬜ Next: block entities (machines and storage), sounds and particles, world generation, new mobs, biomes

The full roadmap is the step list in [`docs/design/api.md`](docs/design/api.md).

## See it in action: Example Gems

Example Gems is the mod Weld is tested with, and a tour of what a Weld mod can do:

- **Ruby ore, rubies and a ruby block.** New blocks and items with their own textures; the ore drops rubies
  (fortune and silk touch work), and rubies craft and smelt like any vanilla gem.
- **The ruby lamp**, which lights up when powered, like a redstone lamp.
- **The Ruby Polisher**, a block with its own screen: put a ruby in, press Polish, and watch the arrow fill. Each
  polisher remembers how many rubies it has polished, even after a restart.
- **Ruby sense**: hold a key and a bar on your screen shows how close the nearest ruby ore is.
- **The ruby pickaxe**, which mines a whole vein of ruby ore in one swing.
- **A ruby in your off hand** halves fall damage, and dungeon chests sometimes hold a few rubies.
- **It remembers you**: when you join, it tells you how much ruby ore you've mined, and the whole server's total.

*Screenshots coming once the look is final.*

## Performance

Speed is the reason Weld exists, so it gets measured properly before any number goes here: the same worlds and
players on a Fabric server and on a Weld server, with the method published so anyone can check it.

| | Fabric (Java) | Weld on SteelMC |
|---|---|---|
| Tick time, 20 players exploring | *coming* | *coming* |
| Memory use | *coming* | *coming* |
| Chunk generation | *coming* | *coming* |
| Startup time | *coming* | *coming* |

What's measured today is what Weld itself costs: the server's own benchmarks run on every change, with and without
Weld, to make sure mods add as little as possible.

## Joining a Weld server

1. Install [Fabric](https://fabricmc.net/use/) for Minecraft 26.3.
2. Put [Weld Client](https://github.com/weld-mc/weld-client) in your `mods` folder.
3. Join the server. The first time, Weld Client downloads the server's content and asks you to restart the game
   (new blocks can only be added while Minecraft starts); after that you join straight in.

## Questions

**Do I have to install each server's mods?** No. Weld Client is the only mod you install; each server sends you
its own content when you join.

**Can I use my Fabric mods?** Not yet. Weld mods are written for Weld today. Running Fabric mods on a Weld server is
a planned later stage.

**Is it safe?** Mods on the server run sandboxed, and a broken one can't corrupt the world. A mod's code for
*your* game (special effects, its own HUD) only runs after you agree to it, per server.

**Which Minecraft version?** Java Edition 26.3, the version SteelMC runs.

**Can I join without Weld Client?** No. A modded server is played with its mods, and Weld Client is what brings
them to your game: one small mod that works for every Weld server.

**Can I host my own Weld server?** For testers, yes: it's built from source (see [MODDING.md](MODDING.md)). A
one-click Weld app for players and hosts is planned.

## Where it's going

1. **Now: the full mod API**, so every kind of mod is possible: machines, storage, world generation, new mobs,
   biomes.
2. **Then: performance**, measured against Fabric servers and published with the method.
3. **Later: Fabric mods on Weld**, running the mods you already know on a Rust server.
4. **The Weld app**: one place to find servers and mods, install them and host your own.
5. **And one day, Weld's own Minecraft client**, built for speed like the servers.

Weld runs on SteelMC first; support for [Pumpkin](https://github.com/Pumpkin-MC/Pumpkin), another Rust server,
follows.

## Licence

Weld's own code is under MIT or Apache-2.0, at your option. Mods run as part of the server, so the server's licence
decides what's allowed: the details are in [MODDING.md](MODDING.md#licence).
