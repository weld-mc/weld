//! `/weld go <dimension>` and `/weld locate biome <name or #tag>` (step9j.md): SteelMC's `/locate` knows structures only. The search asks the world's generator, so
//! no land is made for it, on a thread of its own.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use glam::DVec3;
use steel_registry::biome::BiomeRef;
use steel_registry::{REGISTRY, RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::Identifier;
use tokio::sync::oneshot::{self, error::TryRecvError};

use crate::command::brigadier::{ArgumentType, CommandNodeBuilder, CommandSyntaxError, SuggestionsBuilder};
use crate::command::execution::{
    CommandResultSuspension, CommandResultSuspensionPoll, CommandSource, SteelCommandContext, SteelCommandRuntime, SteelSuggestionContext, argument,
    literal, suggest_list,
};
use crate::world::World;
use crate::worldgen::generator::ChunkGenerator as _;

use super::commands::red;
use super::dimensions;
use super::features::full;
use super::settings_command::say;
use super::sounds::did_you_mean;

/// Blocks between two places asked, and how many of those steps it goes: 6,400 blocks each way, as vanilla.
const STEP: i32 = 32;
const STEPS: i32 = 200;

pub(super) fn locate() -> CommandNodeBuilder<CommandSource, SteelCommandRuntime> {
    let name = argument("biome", ArgumentType::greedy_string())
        .suggests(|_: &SteelSuggestionContext<'_, CommandSource>, builder: &mut SuggestionsBuilder<'_>| {
            suggest_list(builder, REGISTRY.biomes.iter().map(|(_, b)| b.key.to_string()).collect::<Vec<_>>());
        })
        .executes_suspended(|ctx: &SteelCommandContext<CommandSource>| start(ctx.string("biome")?.trim(), ctx.source()));
    literal("locate").then(literal("biome").then(name))
}

/// `/weld go <dimension>`: to that world's spawn, or the ground nearest to it.
pub(super) fn go() -> CommandNodeBuilder<CommandSource, SteelCommandRuntime> {
    let name = argument("dimension", ArgumentType::greedy_string())
        .suggests(|ctx: &SteelSuggestionContext<'_, CommandSource>, builder: &mut SuggestionsBuilder<'_>| {
            let source = ctx.source();
            suggest_list(builder, dimensions::names(source.server(), source.world().domain()).iter().map(ToString::to_string).collect::<Vec<_>>());
        })
        .executes(|ctx: &SteelCommandContext<CommandSource>| {
            let (source, name) = (ctx.source(), ctx.string("dimension")?.trim());
            let player = source.player().ok_or_else(|| red("Only a player can go somewhere".to_owned()))?;
            let domain = source.world().domain();
            let world = dimensions::find(source.server(), name, Some(domain)).ok_or_else(|| red(dimensions::no_world(source.server(), name, domain)))?;
            let spawn = world.level_data.read().data().spawn_pos();
            let entity = Arc::clone(player) as crate::entity::SharedEntity;
            dimensions::send(source.server(), &entity, name, dimensions::To::Ground(spawn.x(), spawn.z())).map_err(red)?;
            say(source, &format!("To {}", dimensions::name_of(&world)));
            Ok(1)
        });
    literal("go").then(name)
}

/// The biomes of a name or a `#tag`, by number.
pub(super) fn wanted(name: &str) -> Result<Vec<usize>, String> {
    let biomes = &REGISTRY.biomes;
    if let Some(tag) = name.strip_prefix('#') {
        let all = full("minecraft", tag).and_then(|t| biomes.get_tag(&t)).ok_or_else(|| format!("There's no biome tag \"{name}\""))?;
        return Ok(all.iter().filter_map(|b| b.try_id()).collect());
    }
    let id = full("minecraft", name).and_then(|k| biomes.id_from_key(&k));
    id.map(|id| vec![id]).ok_or_else(|| format!("There's no biome \"{name}\"{}", did_you_mean(name, biomes.iter().map(|(_, b)| &b.key))))
}

fn start(name: &str, source: &CommandSource) -> Result<Searching, CommandSyntaxError> {
    let wanted = wanted(name).map_err(red)?;
    let (world, from) = (Arc::clone(source.world()), source.position());
    let (send, found) = oneshot::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let until = Arc::clone(&stop);
    let search = move || {
        let _ = send.send(nearest(&world, from, &|b| b.try_id().is_some_and(|id| wanted.contains(&id)), &until));
    };
    std::thread::Builder::new().name("weld-locate".into()).spawn(search).map_err(|e| red(format!("Can't search: {e}")))?;
    Ok(Searching { source: source.clone(), name: name.to_owned(), from, found, stop })
}

/// A place it is, and the biome there.
pub(super) type Found = Option<((i32, i32, i32), Identifier)>;

/// The nearest place with such a biome, ring by ring: at the asker's height first, then on the ground and in the caves.
pub(super) fn nearest(world: &World, from: DVec3, wanted: &dyn Fn(BiomeRef) -> bool, stop: &AtomicBool) -> Found {
    let generator = &world.chunk_map.world_gen_context.generator;
    let (low, high) = (generator.min_y(), generator.min_y() + generator.gen_depth() - 1);
    let (x0, y0, z0) = (from.x.floor() as i32, (from.y.floor() as i32).clamp(low, high), from.z.floor() as i32);
    let mut heights = vec![y0];
    for y in [64, 100, 160, 0, -40] {
        if (low..=high).contains(&y) && !heights.contains(&y) {
            heights.push(y);
        }
    }
    for ring in 0..=STEPS {
        let mut best: Option<(i64, (i32, i32, i32), Identifier)> = None;
        for dx in -ring..=ring {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let edge = dx.abs() == ring;
            let across = if edge { 1 } else { (2 * ring).max(1) };
            for dz in (-ring..=ring).step_by(across as usize) {
                let (x, z) = (x0.saturating_add(dx * STEP), z0.saturating_add(dz * STEP));
                let far = i64::from(dx).pow(2) + i64::from(dz).pow(2);
                if best.as_ref().is_some_and(|(b, ..)| *b <= far) {
                    continue;
                }
                for y in &heights {
                    let biome = generator.noise_biome(x >> 2, y >> 2, z >> 2);
                    if wanted(biome) {
                        best = Some((far, (x, *y, z), biome.key.clone()));
                        break;
                    }
                }
            }
        }
        if let Some((_, at, biome)) = best {
            return Some((at, biome));
        }
    }
    None
}

struct Searching {
    source: CommandSource,
    name: String,
    from: DVec3,
    found: oneshot::Receiver<Found>,
    stop: Arc<AtomicBool>,
}

impl CommandResultSuspension for Searching {
    fn poll(&mut self) -> CommandResultSuspensionPoll {
        let found = match self.found.try_recv() {
            Ok(found) => found,
            Err(TryRecvError::Empty) => return CommandResultSuspensionPoll::Pending,
            Err(TryRecvError::Closed) => return CommandResultSuspensionPoll::Ready(Err(red("The search was lost (see the server log)"))),
        };
        let Some(((x, y, z), biome)) = found else {
            return CommandResultSuspensionPoll::Ready(Err(red(format!("There's no {} within {} blocks", self.name, STEP * STEPS))));
        };
        let away = f64::from(x) - self.from.x;
        let aside = f64::from(z) - self.from.z;
        let far = away.hypot(aside).round() as i32;
        say(&self.source, &format!("The nearest {biome} is at {x} {y} {z} ({far} blocks away)"));
        CommandResultSuspensionPoll::Ready(Ok(far))
    }

    fn cancel(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}
