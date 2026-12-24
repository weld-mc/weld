//! Searches for a biome or a structure (step9l.md §5), which take a moment: the answer comes as an event, declared once with
//! `let found = reg.on_found(|ev| ..)`. Biomes are asked of the world's generator on a thread of their own; for structures the land is made as
//! far as knowing what will stand there, a ring at a time, as `/locate` does (SteelMC's own search belongs to its command).

use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use steel_registry::{REGISTRY, RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::{BlockPos, Identifier};
use tokio::sync::oneshot::{self, error::TryRecvError};
use uuid::Uuid;

use crate::chunk::chunk_request::{ChunkRequest, ChunkRequestHandle, ChunkRequestState, ChunkTicketKind};
use crate::chunk::status::ChunkStatus;
use crate::player::Player;
use crate::world::World as SteelWorld;
use crate::worldgen::generator::ChunkGenerator as _;
use crate::worldgen::structure::{StructureLocateCandidate, StructureLocatePlan, squared_distance};

use super::biome_command::{self, Found};
use super::events_ii::EntityView;
use super::features::full;
use super::hooks::{Hook, Limits, ModRef, Pos, World};
use super::lock;
use super::messages::MessageContext;
use super::sounds::did_you_mean;

/// The rings of `/locate structure`, each as wide as the structure's own spacing.
const RINGS: i32 = 100;
/// The most searches of one mod at a time; a player has one.
const OF_A_MOD: usize = 8;

pub(crate) type FoundHook = Arc<dyn Fn(&FoundEvent<'_>) + Send + Sync>;

/// A mod's handler of what its searches find (`Registrar::on_found`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModSearch(pub(crate) usize);

pub struct FoundDef {
    owner: ModRef,
    hook: Hook<FoundHook>,
}

impl std::fmt::Debug for FoundDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FoundDef").field("owner", &self.owner.id()).finish_non_exhaustive()
    }
}

/// `Registrar::on_found`, both forms.
pub(crate) fn register(reg: &mut super::Registrar<'_>, hook: Hook<FoundHook>) -> ModSearch {
    let owner = ModRef::of(reg.owner());
    reg.out.found.push(Arc::new(FoundDef { owner, hook }));
    ModSearch(reg.out.found.len() - 1)
}

fn defs() -> &'static [Arc<FoundDef>] {
    super::registered().map_or(&[], |r| r.found.as_slice())
}

/// The number of a package's handler.
pub(crate) fn wasm_number(owner: &str, hook: u32) -> Option<ModSearch> {
    defs().iter().position(|d| d.owner.id() == owner && matches!(d.hook, Hook::Wasm(n) if n == hook)).map(ModSearch)
}

/// What `on_found` hooks get: the player searched for, as other events of a player have it, and the answer.
pub struct FoundEvent<'a> {
    pub(crate) ctx: MessageContext<'a>,
    pub(crate) what: &'a str,
    pub(crate) found: Option<&'a (Pos, String)>,
}

impl<'a> Deref for FoundEvent<'a> {
    type Target = MessageContext<'a>;
    fn deref(&self) -> &MessageContext<'a> {
        &self.ctx
    }
}

impl FoundEvent<'_> {
    /// What was searched for, as it was asked: `"#minecraft:is_ocean"`.
    #[must_use]
    pub fn what(&self) -> &str {
        self.what
    }
    /// Where the nearest is; `None` when there's none within reach. A structure's height isn't known.
    #[must_use]
    pub fn found_at(&self) -> Option<Pos> {
        self.found.map(|(pos, _)| *pos)
    }
    /// Which of a tag it is, `"minecraft:deep_ocean"`.
    #[must_use]
    pub fn found(&self) -> Option<&str> {
        self.found.map(|(_, name)| name.as_str())
    }
}

/// One search going on.
struct Search {
    def: usize,
    player: Uuid,
    what: String,
    how: How,
    /// Tests run beside each other: another one's tick, which doesn't know the player, leaves it be.
    #[cfg(test)]
    test: std::thread::ThreadId,
}

enum How {
    Biome { found: oneshot::Receiver<Found>, stop: Arc<AtomicBool> },
    Structure(Box<Structures>),
}

static SEARCHES: Mutex<Vec<Search>> = Mutex::new(Vec::new());

impl World<'_> {
    /// Searches for the nearest biome, `"minecraft:desert"` or `"#minecraft:is_ocean"`, within 6400 blocks, for a player; the answer comes to
    /// `on_found` a moment later. `false` when it isn't started: a player has one search at a time, a mod eight; or there's no such biome.
    pub fn find_biome(&self, search: &ModSearch, biome: &str, from: Pos, player: &EntityView<'_>) -> bool {
        self.search(search.0, biome, from, player, false)
    }
    /// The same for a structure, `"minecraft:village_plains"`, `"#minecraft:village"`, or a mod's own, as far as `/locate` goes.
    pub fn find_structure(&self, search: &ModSearch, structure: &str, from: Pos, player: &EntityView<'_>) -> bool {
        self.search(search.0, structure, from, player, true)
    }
    fn search(&self, def: usize, what: &str, from: Pos, player: &EntityView<'_>, structure: bool) -> bool {
        let player = player.entity().uuid();
        let mut searches = lock(&SEARCHES);
        let Some(owner) = defs().get(def).map(|d| d.owner.id()) else { return false };
        let mods = searches.iter().filter(|s| defs().get(s.def).is_some_and(|d| d.owner.id() == owner)).count();
        if mods >= OF_A_MOD || searches.iter().any(|s| s.player == player) {
            return false;
        }
        let how = if structure { structures(self.world, what, from.into()).map(|s| How::Structure(Box::new(s))) } else { biomes(self.world, what, from) };
        match how {
            Ok(how) => {
                searches.push(Search { def, player, what: what.to_owned(), how, #[cfg(test)] test: std::thread::current().id() });
                true
            }
            Err(why) => {
                super::saved::warn_once(&format!("{owner}: {why}"), || format!("[Weld API] `{owner}`: nothing is searched: {why}"));
                false
            }
        }
    }
}

fn biomes(world: &Arc<SteelWorld>, what: &str, from: Pos) -> Result<How, String> {
    let wanted = biome_command::wanted(what)?;
    let (send, found) = oneshot::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let (world, until) = (Arc::clone(world), Arc::clone(&stop));
    let search = move || {
        let _ = send.send(biome_command::nearest(&world, BlockPos::from(from).get_center(), &|b| b.try_id().is_some_and(|id| wanted.contains(&id)), &until));
    };
    std::thread::Builder::new().name("weld-search".into()).spawn(search).map_err(|e| e.to_string())?;
    Ok(How::Biome { found, stop })
}

/// The structures of a name or a `#tag`.
fn named(what: &str) -> Result<Vec<Identifier>, String> {
    let all = &REGISTRY.structures;
    if let Some(tag) = what.strip_prefix('#') {
        let tagged = full("minecraft", tag).and_then(|t| all.get_tag(&t)).ok_or_else(|| format!("there's no structure tag \"{what}\""))?;
        return Ok(tagged.iter().map(|s| s.key.clone()).collect());
    }
    let one = full("minecraft", what).filter(|key| all.by_key(key).is_some());
    one.map(|key| vec![key]).ok_or_else(|| format!("there's no structure \"{what}\"{}", did_you_mean(what, all.iter().map(|(_, s)| &s.key))))
}

/// A search for structures: a ring's candidates wait for their chunks, then the nearest that has one wins.
struct Structures {
    world: Arc<SteelWorld>,
    /// `None` where this world makes none of them.
    plan: Option<StructureLocatePlan>,
    from: BlockPos,
    /// The next ring; `-1` for strongholds, which have places of their own.
    ring: i32,
    waiting: Option<(ChunkRequestHandle, Vec<StructureLocateCandidate>)>,
    best: Option<(BlockPos, Identifier)>,
}

fn structures(world: &Arc<SteelWorld>, what: &str, from: BlockPos) -> Result<Structures, String> {
    let names = named(what)?;
    let generator = &world.chunk_map.world_gen_context.generator;
    let plan = generator.structure_generator().and_then(|g| g.locate_plan_for_structures(&names)).filter(|p| !p.is_empty());
    Ok(Structures { world: Arc::clone(world), plan, from, ring: -1, waiting: None, best: None })
}

impl Structures {
    /// One tick of it: `Some` when it's done.
    fn tick(&mut self) -> Option<Found> {
        let Some(plan) = &self.plan else { return Some(None) };
        if let Some((request, candidates)) = &self.waiting {
            match request.poll() {
                ChunkRequestState::Pending { .. } => return None,
                ChunkRequestState::Cancelled => return Some(None),
                ChunkRequestState::Ready => {}
            }
            let there = |c: &StructureLocateCandidate| Self::at(&self.world, plan, *c).map(|name| (c.locate_pos, name));
            // Strongholds are asked nearest first; in a ring the nearest of all that are there.
            let found = candidates.iter().filter_map(there).min_by_key(|(pos, _)| squared_distance(*pos, self.from));
            let ringed = self.ring > 0;
            let nearer = |new: &(BlockPos, Identifier), old: &(BlockPos, Identifier)| squared_distance(new.0, self.from) < squared_distance(old.0, self.from);
            let any = found.is_some();
            if let Some(found) = found
                && self.best.as_ref().is_none_or(|best| nearer(&found, best))
            {
                self.best = Some(found);
            }
            self.waiting = None;
            if any && (ringed || !plan.has_random_spread()) {
                return Some(self.answer());
            }
        }
        loop {
            let candidates = match self.ring {
                -1 => plan.ring_candidates(self.from),
                ring if ring > RINGS => return Some(self.answer()),
                ring => plan.random_spread_candidates_at_radius(self.from, ring),
            };
            self.ring += 1;
            if !candidates.is_empty() {
                let positions = candidates.iter().map(|c| c.chunk_pos).collect();
                let request = ChunkRequest { status: ChunkStatus::StructureStarts, positions, ticket_kind: ChunkTicketKind::StructureLocate };
                self.waiting = Some((self.world.chunk_map.request_chunks(request), candidates));
                return None;
            }
        }
    }

    fn answer(&self) -> Found {
        self.best.as_ref().map(|(pos, name)| ((pos.x(), pos.y(), pos.z()), name.clone()))
    }

    /// What of the plan stands at a candidate's place.
    fn at(world: &SteelWorld, plan: &StructureLocatePlan, candidate: StructureLocateCandidate) -> Option<Identifier> {
        let holder = world.chunk_map.chunks.read_sync(&candidate.chunk_pos, |_, holder| Arc::clone(holder))?;
        let chunk = holder.try_chunk(ChunkStatus::StructureStarts)?;
        let starts = chunk.structure_starts();
        plan.structures_for_candidate(candidate)?.iter().find(|s| starts.get(s).is_some_and(|start| !start.pieces.is_empty())).cloned()
    }

    fn cancel(&mut self) {
        if let Some((request, _)) = &mut self.waiting {
            request.cancel();
        }
    }
}

/// The server's tick: goes on with the searches, and tells of those that are done. One whose player left is given up.
pub(crate) fn tick() {
    let all = std::mem::take(&mut *lock(&SEARCHES));
    if all.is_empty() {
        return;
    }
    let mut going = Vec::new();
    let mut done = Vec::new();
    for mut search in all {
        #[cfg(test)]
        if search.test != std::thread::current().id() {
            going.push(search);
            continue;
        }
        let Some(player) = super::saved::find_player(&search.player) else {
            match &mut search.how {
                How::Biome { stop, .. } => stop.store(true, Ordering::Relaxed),
                How::Structure(s) => s.cancel(),
            }
            continue;
        };
        let found = match &mut search.how {
            How::Biome { found, .. } => match found.try_recv() {
                Ok(found) => Some(found),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Closed) => Some(None),
            },
            How::Structure(s) => s.tick(),
        };
        match found {
            Some(found) => done.push((search, player, found)),
            None => going.push(search),
        }
    }
    // Back before the hooks run: they may search on, and the limits count these.
    lock(&SEARCHES).extend(going);
    for (search, player, found) in done {
        if let Some(def) = defs().get(search.def) {
            run(def, &player, &search.what, found);
        }
    }
}

fn run(def: &FoundDef, player: &Player, what: &str, found: Found) {
    if def.owner.is_off() {
        return;
    }
    let world = player.get_world();
    let found = found.map(|((x, y, z), name)| (Pos { x, y, z }, name.to_string()));
    let ctx = MessageContext { player, world: &world, owner: def.owner.id(), asked: super::events::Asked::default() };
    let event = FoundEvent { ctx, what, found: found.as_ref() };
    let done = def.owner.enter_writing("on_found", Limits::from_settings(), |live| match &def.hook {
        Hook::Native(f) => {
            f(&event);
            Ok(())
        }
        Hook::Wasm(n) => super::package::call_found(live, *n, &event),
    });
    if let Some(((), writes)) = done {
        writes.apply(def.owner);
        event.ctx.asked.deliver(player, def.owner.id());
    }
}

#[cfg(test)]
pub(super) mod tests;
